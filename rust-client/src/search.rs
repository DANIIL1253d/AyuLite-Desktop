use crate::{archive::Result, model::Message};
use grammers_client::{Client, message::Message as TelegramMessage};
use grammers_session::types::PeerRef;

pub const PAGE_SIZE: usize = 50;
pub const RESULT_WINDOW: usize = 150;
pub const QUERY_LIMIT: usize = 256;

#[derive(Default)]
pub struct Page {
    pub items: Vec<Message>,
    pub next_before: Option<i32>,
}

impl Page {
    pub fn from_messages(chat: i64, before: Option<i32>, mut items: Vec<Message>) -> Self {
        items.retain(|m| m.chat_id == chat && m.id > 0 && before.is_none_or(|id| m.id < id));
        items.sort_by_key(|m| std::cmp::Reverse(m.id));
        items.dedup_by_key(|m| m.id);
        let more = items.len() > PAGE_SIZE;
        items.truncate(PAGE_SIZE);
        let next_before = more.then(|| items.last().map(|m| m.id)).flatten();
        Self { items, next_before }
    }
}

pub struct State {
    pub chat: i64,
    pub query: String,
    pub token: u64,
    pub items: Vec<Message>,
    pub next_before: Option<i32>,
    pub before: Option<i32>,
    pub loading: bool,
    pub searched: bool,
    pub error: Option<String>,
}

impl State {
    pub fn new(chat: i64) -> Self {
        Self {
            chat,
            query: String::new(),
            token: 0,
            items: Vec::new(),
            next_before: None,
            before: None,
            loading: false,
            searched: false,
            error: None,
        }
    }

    pub fn invalidate(&mut self, token: u64) {
        self.token = token;
        self.items.clear();
        self.next_before = None;
        self.before = None;
        self.loading = false;
        self.searched = false;
        self.error = None;
    }

    pub fn begin(
        &mut self,
        token: u64,
        before: Option<i32>,
    ) -> std::result::Result<String, String> {
        let query = checked_query(&self.query)?;
        if before.is_some_and(|id| id <= 0 || Some(id) != self.next_before) {
            return Err("Страница поиска устарела. Начни поиск заново".into());
        }
        if before.is_none() {
            self.items.clear();
            self.next_before = None;
        }
        self.token = token;
        self.before = before;
        self.loading = true;
        self.searched = true;
        self.error = None;
        Ok(query)
    }

    pub fn accept(
        &mut self,
        chat: i64,
        token: u64,
        result: std::result::Result<Page, String>,
    ) -> bool {
        if chat != self.chat || token != self.token || !self.loading {
            return false;
        }
        self.loading = false;
        match result {
            Ok(page) => {
                self.error = None;
                self.next_before = page.next_before;
                for message in page.items.into_iter().filter(|m| {
                    m.chat_id == chat && m.id > 0 && self.before.is_none_or(|id| m.id < id)
                }) {
                    if !self.items.iter().any(|m| m.id == message.id) {
                        self.items.push(message);
                    }
                }
                if self.items.len() > RESULT_WINDOW {
                    self.items.drain(..self.items.len() - RESULT_WINDOW);
                }
            }
            Err(error) => self.error = Some(error),
        }
        true
    }
}

pub fn checked_query(query: &str) -> std::result::Result<String, String> {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > QUERY_LIMIT {
        return Err(format!("Введи от 1 до {QUERY_LIMIT} символов для поиска"));
    }
    Ok(query.to_owned())
}

pub(crate) async fn fetch(
    client: &Client,
    peer: PeerRef,
    chat: i64,
    query: &str,
    before: Option<i32>,
) -> Result<Page> {
    let query = checked_query(query)?;
    if before.is_some_and(|id| id <= 0) {
        return Err("Некорректная страница поиска".into());
    }
    let mut iter = client
        .search_messages(peer)
        .query(&query)
        .offset_id(before.unwrap_or(0))
        .limit(PAGE_SIZE + 1);
    let mut items = Vec::new();
    while let Some(message) = iter.next().await? {
        if available(&message.raw) {
            items.push(crate::backend::message_record(&message)?);
        }
    }
    Ok(Page::from_messages(chat, before, items))
}

pub struct Location {
    pub items: Vec<(Message, Option<crate::media::MediaItem>)>,
    pub next_before: Option<i32>,
}

pub(crate) async fn locate(
    client: &Client,
    peer: PeerRef,
    id: i32,
) -> Result<Vec<TelegramMessage>> {
    if id <= 0 {
        return Err("Некорректное сообщение".into());
    }
    let anchor = client
        .get_messages_by_id(peer, &[id])
        .await?
        .into_iter()
        .flatten()
        .find(|m| m.id() == id && m.peer_id() == peer.id && available(&m.raw))
        .ok_or("Сообщение удалено или больше недоступно")?;
    let mut messages = vec![anchor];
    let mut older = client
        .iter_messages(peer)
        .offset_id(id)
        .limit(PAGE_SIZE / 2);
    while let Some(message) = older.next().await? {
        messages.push(message);
    }
    let mut newer = client
        .iter_messages(peer)
        .offset_id(id)
        .reverse(true)
        .limit(PAGE_SIZE / 2);
    while let Some(message) = newer.next().await? {
        messages.push(message);
    }
    messages.retain(|m| m.id() > 0 && m.peer_id() == peer.id && available(&m.raw));
    messages.sort_by_key(|m| m.id());
    messages.dedup_by_key(|m| m.id());
    Ok(messages)
}

fn available(raw: &grammers_client::tl::enums::Message) -> bool {
    !matches!(raw, grammers_client::tl::enums::Message::Empty(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::fixture;

    #[test]
    fn unavailable_message_ids_are_not_service_messages() {
        let empty =
            grammers_client::tl::enums::Message::Empty(grammers_client::tl::types::MessageEmpty {
                id: 123,
                peer_id: None,
            });
        assert!(!available(&empty));
    }

    #[test]
    fn deletion_tombstones_remain_scoped_even_without_a_saved_body() {
        let mut archive = crate::archive::Archive::memory().unwrap();
        archive
            .record(&fixture(1, None, 10, "old text"), true)
            .unwrap();
        archive.delete(None, &[10], false).unwrap();
        assert!(archive.messages(1, 10).unwrap().is_empty());
        assert!(archive.is_deleted(None, 10).unwrap());
        assert!(!archive.is_deleted(Some(99), 10).unwrap());
        assert!(!archive.is_deleted(None, 11).unwrap());
    }

    fn page(end: i32) -> Page {
        Page::from_messages(
            1,
            None,
            (end - PAGE_SIZE as i32..=end)
                .map(|id| fixture(1, None, id, "found"))
                .collect(),
        )
    }

    #[test]
    fn search_pages_have_a_strict_cursor_and_ignore_other_peers() {
        let mut messages: Vec<_> = (1..=90).map(|id| fixture(1, None, id, "match")).collect();
        messages.extend([
            fixture(2, None, 10, "wrong peer"),
            fixture(1, None, 2, "duplicate"),
            fixture(1, None, 0, "invalid"),
        ]);
        let page = Page::from_messages(1, Some(70), messages);
        assert_eq!(page.items.len(), PAGE_SIZE);
        assert_eq!(page.items.first().unwrap().id, 69);
        assert_eq!(page.items.last().unwrap().id, 20);
        assert_eq!(page.next_before, Some(20));
        assert!(page.items.iter().all(|m| m.chat_id == 1));
        assert!(page.items.windows(2).all(|p| p[0].id > p[1].id));
        assert_eq!(
            Page::from_messages(1, None, vec![fixture(1, None, 1, "last")]).next_before,
            None
        );
    }

    #[test]
    fn old_search_results_cannot_replace_a_new_query_or_chat() {
        let mut search = State::new(1);
        search.query = " first ".into();
        assert_eq!(search.begin(10, None).unwrap(), "first");
        search.query = "second".into();
        search.invalidate(11);
        assert!(!search.accept(1, 10, Ok(page(100))));
        search.begin(12, None).unwrap();
        assert!(!search.accept(2, 12, Ok(page(100))));
        assert!(!search.accept(1, 11, Ok(page(100))));
        assert!(search.loading);
        assert!(search.accept(1, 12, Ok(page(100))));
        assert_eq!(search.items.len(), PAGE_SIZE);
        assert!(!search.loading);
    }

    #[test]
    fn search_can_page_past_its_memory_window_and_retry_without_losing_results() {
        let mut search = State::new(1);
        search.query = "match".into();
        search.begin(1, None).unwrap();
        search.accept(1, 1, Ok(page(1000)));
        let before = search.next_before;
        search.begin(2, before).unwrap();
        search.accept(1, 2, Err("offline".into()));
        assert_eq!(search.items[0].id, 1000);
        assert_eq!(search.next_before, before);
        for token in 3..=12 {
            let before = search.next_before;
            let end = before.unwrap() - 1;
            search.begin(token, before).unwrap();
            search.accept(1, token, Ok(page(end)));
            assert!(search.items.len() <= RESULT_WINDOW);
        }
        assert_eq!(search.items.last().unwrap().id, 451);
        assert_eq!(search.next_before, Some(451));
        search.query = "new".into();
        search.invalidate(13);
        assert!(search.items.is_empty());
        assert!(search.next_before.is_none());
        assert!(search.error.is_none());
    }

    #[test]
    fn empty_or_oversized_queries_never_start_a_search() {
        let mut search = State::new(1);
        for query in [" \n ".to_owned(), "я".repeat(QUERY_LIMIT + 1)] {
            search.query = query;
            assert!(search.begin(1, None).is_err());
            assert!(!search.loading);
        }
        search.query = "я".repeat(QUERY_LIMIT);
        assert!(search.begin(2, None).is_ok());
    }
}
