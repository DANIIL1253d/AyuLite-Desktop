use crate::protect;
use grammers_session::{
    BoxFuture, Session, SessionData,
    types::{ChannelState, DcOption, PeerId, PeerInfo, UpdateState, UpdatesState},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};
use zeroize::Zeroizing;

#[derive(Serialize, Deserialize)]
struct StoredSession {
    format: u32,
    home_dc: i32,
    dc_options: Vec<DcOption>,
    peers: Vec<PeerInfo>,
    updates: UpdatesState,
}

struct State {
    data: SessionData,
    dirty: bool,
}

pub struct ProtectedSession {
    path: PathBuf,
    state: Mutex<State>,
}

impl ProtectedSession {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut data = SessionData::default();
        match fs::File::open(path) {
            Ok(file) => {
                let mut cipher = Vec::new();
                file.take(protect::MAX_BLOB as u64 + 1)
                    .read_to_end(&mut cipher)?;
                let plain = Zeroizing::new(protect::open(&cipher)?);
                let saved: StoredSession = serde_json::from_slice(&plain).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "Invalid saved session")
                })?;
                if saved.format != 1 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Unsupported session format",
                    ));
                }
                data.home_dc = saved.home_dc;
                data.dc_options
                    .extend(saved.dc_options.into_iter().map(|dc| (dc.id, dc)));
                data.peer_infos = saved.peers.into_iter().map(|p| (p.id(), p)).collect();
                data.updates_state = saved.updates;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(Self {
            path: path.to_owned(),
            state: Mutex::new(State { data, dirty: false }),
        })
    }

    pub fn flush(&self) -> io::Result<()> {
        let mut state = self.lock()?;
        self.save(&mut state)
    }

    fn lock(&self) -> io::Result<MutexGuard<'_, State>> {
        self.state
            .lock()
            .map_err(|_| io::Error::other("Session lock failed"))
    }

    fn save(&self, state: &mut State) -> io::Result<()> {
        if !state.dirty {
            return Ok(());
        }
        let saved = StoredSession {
            format: 1,
            home_dc: state.data.home_dc,
            dc_options: state.data.dc_options.values().cloned().collect(),
            peers: state.data.peer_infos.values().cloned().collect(),
            updates: state.data.updates_state.clone(),
        };
        let plain = Zeroizing::new(serde_json::to_vec(&saved).map_err(io::Error::other)?);
        protect::store(&self.path, &plain)?;
        state.dirty = false;
        Ok(())
    }
}

impl Session for ProtectedSession {
    type Error = io::Error;

    fn home_dc_id(&self) -> io::Result<i32> {
        Ok(self.lock()?.data.home_dc)
    }
    fn set_home_dc_id(&self, id: i32) -> BoxFuture<'_, io::Result<()>> {
        Box::pin(async move {
            let mut state = self.lock()?;
            state.data.home_dc = id;
            state.dirty = true;
            self.save(&mut state)
        })
    }
    fn dc_option(&self, id: i32) -> io::Result<Option<DcOption>> {
        Ok(self.lock()?.data.dc_options.get(&id).cloned())
    }
    fn set_dc_option(&self, dc: &DcOption) -> BoxFuture<'_, io::Result<()>> {
        let dc = dc.clone();
        Box::pin(async move {
            let mut state = self.lock()?;
            state.data.dc_options.insert(dc.id, dc);
            state.dirty = true;
            self.save(&mut state)
        })
    }
    fn peer(&self, id: PeerId) -> BoxFuture<'_, io::Result<Option<PeerInfo>>> {
        Box::pin(async move {
            let state = self.lock()?;
            Ok(if id == PeerId::self_user() {
                state
                    .data
                    .peer_infos
                    .values()
                    .find(|p| {
                        matches!(
                            p,
                            PeerInfo::User {
                                is_self: Some(true),
                                ..
                            }
                        )
                    })
                    .cloned()
            } else {
                state.data.peer_infos.get(&id).cloned()
            })
        })
    }
    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, io::Result<()>> {
        Box::pin(async move {
            let is_self = matches!(
                peer,
                PeerInfo::User {
                    is_self: Some(true),
                    ..
                }
            );
            let mut state = self.lock()?;
            state
                .data
                .peer_infos
                .entry(peer.id())
                .or_insert_with(|| peer.clone())
                .extend_info(&peer);
            state.dirty = true;
            if is_self {
                self.save(&mut state)?;
            }
            Ok(())
        })
    }
    fn updates_state(&self) -> BoxFuture<'_, io::Result<UpdatesState>> {
        Box::pin(async move { Ok(self.lock()?.data.updates_state.clone()) })
    }
    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, io::Result<()>> {
        Box::pin(async move {
            let mut state = self.lock()?;
            match update {
                UpdateState::All(updates) => state.data.updates_state = updates,
                UpdateState::Primary { pts, date, seq } => {
                    state.data.updates_state.pts = pts;
                    state.data.updates_state.date = date;
                    state.data.updates_state.seq = seq;
                }
                UpdateState::Secondary { qts } => state.data.updates_state.qts = qts,
                UpdateState::Channel { id, pts } => {
                    state.data.updates_state.channels.retain(|c| c.id != id);
                    state
                        .data
                        .updates_state
                        .channels
                        .push(ChannelState { id, pts });
                }
            }
            state.dirty = true;
            Ok(())
        })
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use grammers_session::types::PeerAuth;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    fn path() -> std::path::PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let folder =
            std::env::temp_dir().join(format!("ayulite-fixture-{}-{suffix}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        folder.join("dummy.session")
    }

    #[tokio::test]
    async fn protected_session_survives_reopen_without_plaintext_keys() {
        let path = path();
        let session = ProtectedSession::open(&path).unwrap();
        let mut dc = session.dc_option(3).unwrap().unwrap();
        dc.auth_key = Some([42; 256]);
        session.set_dc_option(&dc).await.unwrap();
        session.set_home_dc_id(3).await.unwrap();
        session
            .cache_peer(PeerInfo::User {
                id: 123,
                auth: Some(PeerAuth::from_hash(456)),
                bot: Some(false),
                is_self: Some(true),
            })
            .await
            .unwrap();
        session
            .set_update_state(UpdateState::Primary {
                pts: 42,
                date: 100,
                seq: 2,
            })
            .await
            .unwrap();
        session.flush().unwrap();
        drop(session);
        let cipher = fs::read(&path).unwrap();
        assert!(!cipher.windows(32).any(|w| w == [42; 32]));
        let reopened = ProtectedSession::open(&path).unwrap();
        assert_eq!(reopened.home_dc_id().unwrap(), 3);
        assert_eq!(
            reopened.dc_option(3).unwrap().unwrap().auth_key,
            Some([42; 256])
        );
        assert!(
            reopened
                .peer(PeerId::user(123).unwrap())
                .await
                .unwrap()
                .is_some()
        );
        assert_eq!(reopened.updates_state().await.unwrap().pts, 42);
    }

    #[test]
    fn corrupt_session_is_rejected_and_kept_unchanged() {
        let path = path();
        let broken = b"public corrupt fixture, not an account session";
        fs::write(&path, broken).unwrap();
        assert!(ProtectedSession::open(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), broken);
    }
}
