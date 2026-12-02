use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

/// Ephemeral QR credentials, held only while the matching login screen is active.
pub struct LoginQr {
    pub generation: u64,
    pub expires: i32,
    uri: Zeroizing<String>,
    deadline: Instant,
}

impl LoginQr {
    pub fn new(generation: u64, expires: i32, token: &[u8]) -> Option<Self> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        Self::new_at(generation, expires, token, now, Instant::now())
    }

    fn new_at(
        generation: u64,
        expires: i32,
        token: &[u8],
        now: u64,
        monotonic: Instant,
    ) -> Option<Self> {
        let expires_at = u64::try_from(expires).ok()?;
        let remaining = expires_at.checked_sub(now)?.min(60);
        if remaining == 0 || token.is_empty() || token.len() > 512 {
            return None;
        }
        let mut uri = Zeroizing::new(String::with_capacity(17 + token.len().div_ceil(3) * 4));
        uri.push_str("tg://login?token=");
        URL_SAFE_NO_PAD.encode_string(token, &mut uri);
        Some(Self {
            generation,
            expires,
            uri,
            // A monotonic deadline also bounds display time when the local clock changes.
            deadline: monotonic + Duration::from_secs(remaining),
        })
    }

    pub fn uri(&self) -> &str {
        &self.uri
    }

    pub fn remaining(&self) -> Duration {
        self.remaining_at(Instant::now())
    }

    fn remaining_at(&self, now: Instant) -> Duration {
        self.deadline.saturating_duration_since(now)
    }

    pub fn expired(&self) -> bool {
        self.remaining().is_zero()
    }
}

#[derive(Default)]
pub struct QrFlow {
    generation: u64,
    active: bool,
}

impl QrFlow {
    pub fn start(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.active = true;
        self.generation
    }

    pub fn cancel(&mut self) {
        self.active = false;
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn accepts(&self, generation: u64) -> bool {
        self.active && self.generation == generation
    }

    pub fn generation(&self) -> Option<u64> {
        self.active.then_some(self.generation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_uri_uses_url_safe_base64_without_padding() {
        let token = LoginQr::new_at(7, 130, &[0xfb, 0xff], 100, Instant::now()).unwrap();
        assert_eq!(token.uri(), "tg://login?token=-_8");
        assert_eq!(token.generation, 7);
        assert_eq!(token.expires, 130);
    }

    #[test]
    fn expired_empty_and_oversized_tokens_are_rejected() {
        let now = Instant::now();
        assert!(LoginQr::new_at(1, 100, b"token", 100, now).is_none());
        assert!(LoginQr::new_at(1, 99, b"token", 100, now).is_none());
        assert!(LoginQr::new_at(1, 130, b"", 100, now).is_none());
        assert!(LoginQr::new_at(1, 130, &[1; 513], 100, now).is_none());
    }

    #[test]
    fn expiry_uses_a_monotonic_deadline_and_is_bounded() {
        let now = Instant::now();
        let token = LoginQr::new_at(1, 130, b"token", 100, now).unwrap();
        assert_eq!(token.remaining_at(now), Duration::from_secs(30));
        assert_eq!(
            token.remaining_at(now + Duration::from_secs(30)),
            Duration::ZERO
        );
        let token = LoginQr::new_at(1, i32::MAX, b"token", 0, now).unwrap();
        assert_eq!(token.remaining_at(now), Duration::from_secs(60));
    }

    #[test]
    fn cancelled_and_superseded_flows_reject_late_token_events() {
        let mut flow = QrFlow::default();
        assert!(!flow.accepts(0));
        let first = flow.start();
        assert!(flow.accepts(first));
        flow.cancel();
        assert!(!flow.accepts(first));
        let second = flow.start();
        assert_ne!(first, second);
        assert!(!flow.accepts(first));
        assert!(flow.accepts(second));
    }
}
