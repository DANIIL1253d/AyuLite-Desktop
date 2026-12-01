use serde::{Deserialize, Serialize};

pub const MESSAGE_WINDOW: usize = 300;

pub fn older_cursor(server_min: Option<i32>, cached: &[Message]) -> Option<i32> {
    server_min.or_else(|| {
        if cached.len() == MESSAGE_WINDOW {
            cached.first().map(|m| m.id)
        } else {
            None
        }
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub chat_id: i64,
    pub channel_id: Option<i64>,
    pub id: i32,
    pub timestamp: i64,
    pub revision: i64,
    pub sequence: i32,
    pub outgoing: bool,
    pub text: String,
    pub deleted: bool,
    pub edits: usize,
}

#[derive(Default)]
pub struct MessageWindow(pub Vec<Message>);

impl MessageWindow {
    pub fn upsert(&mut self, message: Message) {
        match self.0.binary_search_by_key(&message.id, |m| m.id) {
            Ok(index) => self.0[index] = message,
            Err(index) => self.0.insert(index, message),
        }
        if self.0.len() > MESSAGE_WINDOW {
            self.0.drain(..self.0.len() - MESSAGE_WINDOW);
        }
    }
}

#[derive(Default)]
pub struct Draft {
    pub text: String,
    pending: Option<(u64, String)>,
}
impl Draft {
    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }
    pub fn begin(&mut self, nonce: u64) -> Option<String> {
        if self.pending.is_some() || self.text.trim().is_empty() || self.text.chars().count() > 4096
        {
            return None;
        }
        self.pending = Some((nonce, self.text.clone()));
        Some(self.text.clone())
    }
    pub fn finish(&mut self, nonce: u64, success: bool) {
        if self.pending.as_ref().is_some_and(|(id, _)| *id == nonce) {
            let (_, sent) = self.pending.take().expect("matching pending message");
            if success && self.text == sent {
                self.text.clear();
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn fixture(chat_id: i64, channel_id: Option<i64>, id: i32, text: &str) -> Message {
    Message {
        chat_id,
        channel_id,
        id,
        timestamp: i64::from(id),
        revision: i64::from(id),
        sequence: 0,
        outgoing: false,
        text: text.into(),
        deleted: false,
        edits: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_window_deduplicates_and_bounds_history() {
        let mut window = MessageWindow::default();
        for id in (1..=1000).rev() {
            window.upsert(fixture(1, None, id, "hello"));
        }
        window.upsert(fixture(1, None, 1000, "edited"));
        assert_eq!(window.0.len(), MESSAGE_WINDOW);
        assert_eq!(window.0.first().unwrap().id, 701);
        assert_eq!(window.0.last().unwrap().text, "edited");
    }

    #[test]
    fn pagination_does_not_skip_a_gap_between_cached_and_server_messages() {
        let cached = vec![
            fixture(1, None, 100, "cached"),
            fixture(1, None, 951, "server"),
            fixture(1, None, 1000, "server"),
        ];
        assert_eq!(older_cursor(Some(951), &cached), Some(951));
        assert_eq!(older_cursor(None, &cached), None);
        let full: Vec<_> = (1..=MESSAGE_WINDOW as i32)
            .map(|id| fixture(1, None, id, "cached"))
            .collect();
        assert_eq!(older_cursor(None, &full), Some(1));
    }

    #[test]
    fn send_failure_and_late_ack_never_erase_a_new_draft() {
        let mut draft = Draft {
            text: "hello".into(),
            ..Draft::default()
        };
        assert_eq!(draft.begin(1).unwrap(), "hello");
        assert!(draft.begin(2).is_none());
        draft.finish(99, true);
        assert!(draft.pending());
        draft.finish(1, false);
        assert_eq!(draft.text, "hello");
        draft.begin(2).unwrap();
        draft.text = "next message".into();
        draft.finish(2, true);
        assert_eq!(draft.text, "next message");
        draft.begin(3).unwrap();
        draft.finish(3, true);
        assert!(draft.text.is_empty());
    }
}
