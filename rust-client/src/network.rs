use serde::{Deserialize, Serialize};
use std::io;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionMode {
    #[default]
    Automatic,
    Direct,
}

pub fn parse_windows_proxy(value: &str) -> io::Result<Option<String>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let invalid = || {
        io::Error::other("Нужен HTTP-прокси Windows в формате сервер:порт, без пароля и URL-пути")
    };
    let entries: Vec<_> = value.split(';').map(str::trim).collect();
    let value = entries
        .iter()
        .find_map(|s| s.strip_prefix("https="))
        .or_else(|| entries.iter().find_map(|s| s.strip_prefix("http=")))
        .or_else(|| entries.iter().copied().find(|s| !s.contains('=')))
        .ok_or_else(invalid)?;
    let value = value.strip_prefix("http://").unwrap_or(value);
    if value.chars().any(|c| c.is_whitespace() || c.is_control())
        || value.contains(['@', '/', '?', '#', '\\'])
    {
        return Err(invalid());
    }
    let (host, port) = value.rsplit_once(':').ok_or_else(invalid)?;
    let port: u16 = port.parse().map_err(|_| invalid())?;
    let valid_host = if let Some(ip) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        ip.parse::<std::net::Ipv6Addr>().is_ok()
    } else {
        !host.is_empty()
            && host.len() <= 253
            && host.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            })
    };
    if port == 0 || !valid_host {
        return Err(invalid());
    }
    Ok(Some(format!("{host}:{port}")))
}

pub fn system_http_proxy() -> io::Result<Option<String>> {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::{
            Foundation::{ERROR_FILE_NOT_FOUND, GlobalFree},
            Networking::WinHttp::{
                WINHTTP_CURRENT_USER_IE_PROXY_CONFIG, WinHttpGetIEProxyConfigForCurrentUser,
            },
        };
        let mut config = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
        if WinHttpGetIEProxyConfigForCurrentUser(&mut config) == 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) {
                Ok(None)
            } else {
                Err(error)
            };
        }
        let proxy = if config.lpszProxy.is_null() {
            if config.lpszAutoConfigUrl.is_null() {
                Ok(None)
            } else {
                Err(io::Error::other(
                    "PAC-прокси пока не поддерживается. Нужен статический HTTP-прокси Windows или VPN в режиме TUN",
                ))
            }
        } else {
            let mut length = 0;
            while length < 32768 && *config.lpszProxy.add(length) != 0 {
                length += 1;
            }
            if length == 32768 {
                Err(io::Error::other("Слишком длинный адрес прокси Windows"))
            } else {
                String::from_utf16(std::slice::from_raw_parts(config.lpszProxy, length))
                    .map_err(|_| io::Error::other("Некорректный адрес прокси Windows"))
                    .and_then(|s| parse_windows_proxy(&s))
            }
        };
        for pointer in [
            config.lpszProxy,
            config.lpszProxyBypass,
            config.lpszAutoConfigUrl,
        ] {
            if !pointer.is_null() {
                GlobalFree(pointer.cast());
            }
        }
        proxy
    }
    #[cfg(not(windows))]
    Ok(None)
}

pub fn connection_proxy(mode: ConnectionMode) -> io::Result<Option<String>> {
    match mode {
        ConnectionMode::Automatic => system_http_proxy(),
        ConnectionMode::Direct => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_proxy_selects_https_tunnel_and_rejects_unsafe_addresses() {
        assert_eq!(parse_windows_proxy("").unwrap(), None);
        assert_eq!(
            parse_windows_proxy("127.0.0.1:10809").unwrap().as_deref(),
            Some("127.0.0.1:10809")
        );
        assert_eq!(
            parse_windows_proxy("http=localhost:8080;https=127.0.0.1:10809;socks=127.0.0.1:10808")
                .unwrap()
                .as_deref(),
            Some("127.0.0.1:10809")
        );
        assert_eq!(
            parse_windows_proxy("http://[::1]:8080").unwrap().as_deref(),
            Some("[::1]:8080")
        );
        for value in [
            "user:password@host:80",
            "host:0",
            "host:65536",
            "host:80\r\nInjected: yes",
            "https://host:80",
            "host:80/path",
            "socks=127.0.0.1:10808",
        ] {
            assert!(parse_windows_proxy(value).is_err(), "accepted {value:?}");
        }
    }

    #[test]
    fn older_settings_default_to_the_system_route_without_changing_privacy() {
        let settings: crate::policy::Settings =
            serde_json::from_str(r#"{"ghost":false,"keep_deleted":true,"keep_edits":false}"#)
                .unwrap();
        assert_eq!(settings.connection, ConnectionMode::Automatic);
        assert!(!settings.ghost && settings.keep_deleted && !settings.keep_edits);
        let saved = serde_json::to_string(&settings).unwrap();
        let restored: crate::policy::Settings = serde_json::from_str(&saved).unwrap();
        assert!(restored == settings);
    }
}
