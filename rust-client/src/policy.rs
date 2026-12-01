use grammers_client::tl;
use grammers_session::types::{PeerKind, PeerRef};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub ghost: bool,
    pub keep_deleted: bool,
    pub keep_edits: bool,
    #[serde(default)]
    pub connection: crate::network::ConnectionMode,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ghost: true,
            keep_deleted: true,
            keep_edits: true,
            connection: crate::network::ConnectionMode::Automatic,
        }
    }
}

pub enum ReadRequest {
    Chat(tl::functions::messages::ReadHistory),
    Channel(tl::functions::channels::ReadHistory),
}

pub fn read_request(settings: Settings, peer: PeerRef, max_id: i32) -> Option<ReadRequest> {
    if settings.ghost || max_id <= 0 {
        return None;
    }
    Some(if peer.id.kind() == PeerKind::Channel {
        ReadRequest::Channel(tl::functions::channels::ReadHistory {
            channel: peer.into(),
            max_id,
        })
    } else {
        ReadRequest::Chat(tl::functions::messages::ReadHistory {
            peer: peer.into(),
            max_id,
        })
    })
}
pub fn presence_request(settings: Settings) -> tl::functions::account::UpdateStatus {
    tl::functions::account::UpdateStatus {
        offline: settings.ghost,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grammers_session::types::{PeerAuth, PeerId};

    #[test]
    fn ghost_never_builds_a_read_or_online_request() {
        let peer = PeerRef {
            id: PeerId::user(123).unwrap(),
            auth: PeerAuth::from_hash(456),
        };
        let settings = Settings::default();
        assert!(read_request(settings, peer, 100).is_none());
        assert!(presence_request(settings).offline);
    }

    #[test]
    fn reads_are_scoped_and_never_mark_unseen_newer_messages() {
        let settings = Settings {
            ghost: false,
            ..Settings::default()
        };
        let user = PeerRef {
            id: PeerId::user(123).unwrap(),
            auth: PeerAuth::from_hash(456),
        };
        let channel = PeerRef {
            id: PeerId::channel(789).unwrap(),
            ..user
        };
        assert!(
            matches!(read_request(settings, user, 50), Some(ReadRequest::Chat(r)) if r.max_id == 50)
        );
        assert!(
            matches!(read_request(settings, channel, 42), Some(ReadRequest::Channel(r)) if r.max_id == 42)
        );
        assert!(read_request(settings, user, 0).is_none());
        assert!(!presence_request(settings).offline);
    }
}
