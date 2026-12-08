use serde::{Deserialize, Serialize};

pub const MESSAGE_WINDOW: usize = 300;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessagePresentation {
    pub sender_id: Option<i64>,
    pub sender: String,
    pub reply_to: Option<i32>,
    pub reply_chat: Option<i64>,
    pub forwarded_from: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyDraft {
    pub id: i32,
    pub author: String,
    pub text: String,
}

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
    #[serde(default)]
    pub presentation: MessagePresentation,
}

#[derive(Default)]
pub struct MessageWindow(pub Vec<Message>);

impl MessageWindow {
    pub fn prepend(&mut self, messages: impl IntoIterator<Item = Message>) {
        for message in messages {
            match self.0.binary_search_by_key(&message.id, |m| m.id) {
                Ok(index) => self.0[index] = message,
                Err(index) => self.0.insert(index, message),
            }
        }
        self.0.truncate(MESSAGE_WINDOW);
    }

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
    pub reply: Option<ReplyDraft>,
    pending: Option<(u64, String, Option<i32>)>,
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
        self.pending = Some((nonce, self.text.clone(), self.reply.as_ref().map(|r| r.id)));
        Some(self.text.clone())
    }
    pub fn finish(&mut self, nonce: u64, success: bool) {
        if self.pending.as_ref().is_some_and(|(id, _, _)| *id == nonce) {
            let (_, sent, reply_id) = self.pending.take().expect("matching pending message");
            if success && self.text == sent {
                self.text.clear();
            }
            if success && self.reply.as_ref().map(|r| r.id) == reply_id {
                self.reply = None;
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
        presentation: Default::default(),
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
    fn older_pages_can_reach_the_start_without_loading_all_history_into_ram() {
        let mut window = MessageWindow::default();
        for id in 951..=1000 {
            window.upsert(fixture(1, None, id, "latest"));
        }
        for end in (1..=19).rev().map(|n| n * 50) {
            window.prepend((end - 49..=end).map(|id| fixture(1, None, id, "older")));
            assert!(window.0.len() <= MESSAGE_WINDOW);
            assert!(window.0.windows(2).all(|p| p[0].id < p[1].id));
            assert_eq!(window.0[0].id, end - 49);
        }
        assert_eq!(window.0.first().unwrap().id, 1);
        assert_eq!(window.0.last().unwrap().id, 300);
        window.prepend([fixture(1, None, 1, "updated")]);
        assert_eq!(window.0[0].text, "updated");
        assert_eq!(window.0.len(), 300);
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
    #[test]
    fn acknowledged_reply_clears_after_its_preview_changes_while_sending() {
        let mut draft = Draft {
            text: "answer".into(),
            reply: Some(ReplyDraft {
                id: 10,
                author: "Sender".into(),
                text: "Quoted".into(),
            }),
            ..Default::default()
        };
        draft.begin(1).unwrap();
        draft.reply.as_mut().unwrap().text = "Сообщение удалено".into();
        draft.text = "Next draft".into();
        draft.finish(1, true);
        assert!(draft.reply.is_none());
        assert_eq!(draft.text, "Next draft");
    }

    #[test]
    fn reply_context_survives_failure_and_a_late_ack_cannot_clear_a_new_reply() {
        let reply = |id| ReplyDraft {
            id,
            author: "Sender".into(),
            text: "Quoted".into(),
        };
        let mut draft = Draft {
            text: "answer".into(),
            reply: Some(reply(10)),
            ..Default::default()
        };
        draft.begin(1).unwrap();
        draft.finish(1, false);
        assert_eq!(draft.reply, Some(reply(10)));
        draft.begin(2).unwrap();
        draft.reply = Some(reply(20));
        draft.finish(2, true);
        assert_eq!(draft.reply, Some(reply(20)));
        assert!(draft.text.is_empty());
        draft.text = "new".into();
        draft.begin(3).unwrap();
        draft.finish(3, true);
        assert!(draft.reply.is_none());
    }
}
