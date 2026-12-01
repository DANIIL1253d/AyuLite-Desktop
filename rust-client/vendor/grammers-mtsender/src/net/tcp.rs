// Copyright 2020 - developers of the `grammers` project.
//
// Licensed under the Apache License, Version 2.0 <LICENSE-APACHE or
// https://www.apache.org/licenses/LICENSE-2.0> or the MIT license
// <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your
// option. This file may not be copied, modified, or distributed
// except according to those terms.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
pub use tokio::net::tcp::{ReadHalf, WriteHalf};
use tracing::info;

use super::ServerAddr;

pub enum NetStream {
    Tcp(TcpStream),
    #[cfg(feature = "proxy")]
    ProxySocks5(tokio_socks::tcp::Socks5Stream<TcpStream>),
}

impl NetStream {
    async fn connect_http_stream(
        addr: &std::net::SocketAddr,
        proxy: &str,
    ) -> Result<NetStream, std::io::Error> {
        use std::{
            io::{Error, ErrorKind},
            time::Duration,
        };
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut stream = TcpStream::connect(proxy).await?;
            stream
                .write_all(format!("CONNECT {addr} HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes())
                .await?;
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                if header.len() >= 8192 {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        "HTTP proxy response is too large",
                    ));
                }
                // Read only the header, leaving the first MTProto bytes in the socket.
                header.push(stream.read_u8().await?);
            }
            let mut status = header
                .split(|b| *b == b'\n')
                .next()
                .unwrap_or_default()
                .split(|b| *b == b' ');
            let version = status.next().unwrap_or_default();
            let code = status.next().unwrap_or_default();
            if !matches!(version, b"HTTP/1.0" | b"HTTP/1.1") || code != b"200" {
                return Err(Error::new(
                    ErrorKind::ConnectionRefused,
                    "HTTP proxy rejected CONNECT (authentication or tunnel access may be required)",
                ));
            }
            Ok(NetStream::Tcp(stream))
        })
        .await
        .map_err(|_| Error::new(ErrorKind::TimedOut, "HTTP proxy connection timed out"))?
    }

    pub(crate) fn split(&mut self) -> (ReadHalf<'_>, WriteHalf<'_>) {
        match self {
            Self::Tcp(stream) => stream.split(),
            #[cfg(feature = "proxy")]
            Self::ProxySocks5(stream) => stream.split(),
        }
    }

    pub(crate) async fn connect(addr: &ServerAddr) -> Result<Self, std::io::Error> {
        info!("connecting...");
        match addr {
            ServerAddr::Tcp { address } => Ok(NetStream::Tcp(TcpStream::connect(address).await?)),
            ServerAddr::HttpProxy { address, proxy } => {
                Self::connect_http_stream(address, proxy).await
            }
            #[cfg(feature = "proxy")]
            ServerAddr::Proxied { address, proxy } => {
                Self::connect_proxy_stream(address, proxy).await
            }
        }
    }

    #[cfg(feature = "proxy")]
    async fn connect_proxy_stream(
        addr: &std::net::SocketAddr,
        proxy_url: &str,
    ) -> Result<NetStream, std::io::Error> {
        use std::{
            io::{self, ErrorKind},
            net::{IpAddr, SocketAddr},
        };

        use hickory_resolver::Resolver;
        use url::Host;

        let proxy = url::Url::parse(proxy_url)
            .map_err(|err| io::Error::new(ErrorKind::InvalidData, err))?;
        let scheme = proxy.scheme();
        let host = proxy.host().ok_or(io::Error::new(
            ErrorKind::NotFound,
            format!("proxy host is missing from url: {}", proxy_url),
        ))?;
        let port = proxy.port().ok_or(io::Error::new(
            ErrorKind::NotFound,
            format!("proxy port is missing from url: {}", proxy_url),
        ))?;
        let username = proxy.username();
        let password = proxy.password().unwrap_or("");
        let socks_addr = match host {
            Host::Domain(domain) => {
                let resolver = Resolver::builder_tokio().unwrap().build().unwrap();
                let response = resolver
                    .lookup_ip(domain)
                    .await
                    .map_err(|err| io::Error::new(ErrorKind::Other, err))?;
                let socks_ip_addr = response.iter().next().ok_or(io::Error::new(
                    ErrorKind::NotFound,
                    format!("proxy host did not return any ip address: {}", domain),
                ))?;
                SocketAddr::new(socks_ip_addr, port)
            }
            Host::Ipv4(v4) => SocketAddr::new(IpAddr::from(v4), port),
            Host::Ipv6(v6) => SocketAddr::new(IpAddr::from(v6), port),
        };

        match scheme {
            "socks5" => {
                if username.is_empty() {
                    Ok(NetStream::ProxySocks5(
                        tokio_socks::tcp::Socks5Stream::connect(socks_addr, addr)
                            .await
                            .map_err(|err| io::Error::new(ErrorKind::ConnectionAborted, err))?,
                    ))
                } else {
                    Ok(NetStream::ProxySocks5(
                        tokio_socks::tcp::Socks5Stream::connect_with_password(
                            socks_addr, addr, username, password,
                        )
                        .await
                        .map_err(|err| io::Error::new(ErrorKind::ConnectionAborted, err))?,
                    ))
                }
            }
            scheme => Err(io::Error::new(
                ErrorKind::ConnectionAborted,
                format!("proxy scheme not supported: {}", scheme),
            )),
        }
    }

    pub(crate) async fn disconnect(&mut self) -> std::io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.shutdown().await,
            #[cfg(feature = "proxy")]
            Self::ProxySocks5(stream) => stream.shutdown().await,
        }
    }
}

#[cfg(test)]
mod http_proxy_tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    async fn proxy(response: Vec<u8>) -> (String, tokio::task::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
                assert!(request.len() < 1024);
            }
            let _ = stream.write_all(&response).await;
            request
        });
        (address, task)
    }

    #[tokio::test]
    async fn http_connect_preserves_tunneled_bytes_and_uses_the_target_authority() {
        let (proxy, task) = proxy(
            b"HTTP/1.1 200 Connection established\r\nProxy-Agent: fixture\r\n\r\nFRAME".to_vec(),
        )
        .await;
        let mut tunnel =
            NetStream::connect_http_stream(&"149.154.167.50:443".parse().unwrap(), &proxy)
                .await
                .unwrap();
        let stream = match &mut tunnel {
            NetStream::Tcp(stream) => stream,
            #[cfg(feature = "proxy")]
            _ => panic!("expected TCP tunnel"),
        };
        let mut frame = [0; 5];
        stream.read_exact(&mut frame).await.unwrap();
        assert_eq!(&frame, b"FRAME");
        assert_eq!(
            task.await.unwrap(),
            b"CONNECT 149.154.167.50:443 HTTP/1.1\r\nHost: 149.154.167.50:443\r\n\r\n"
        );
    }

    #[tokio::test]
    async fn http_connect_rejects_denied_malformed_oversized_and_truncated_replies() {
        for reply in [
            b"HTTP/1.1 407 Proxy authentication required\r\n\r\n".to_vec(),
            b"HTTP/1.1 2000 Invalid\r\n\r\n".to_vec(),
            vec![b'x'; 8193],
            b"HTTP/1.1 200 OK\r\n".to_vec(),
        ] {
            let (proxy, task) = proxy(reply).await;
            assert!(
                NetStream::connect_http_stream(&"149.154.167.50:443".parse().unwrap(), &proxy)
                    .await
                    .is_err()
            );
            task.await.unwrap();
        }
    }
}
