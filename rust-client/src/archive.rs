use crate::{
    model::{MESSAGE_WINDOW, Message},
    protect,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{path::Path, time::Duration};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub struct Archive(Connection);

impl Archive {
    pub fn register_channel_baseline(&mut self, id: i64, pts: i32) -> Result<()> {
        let mut state = self.checkpoint()?.unwrap_or_default();
        if state.channels.iter().any(|c| c.id == id) {
            return Ok(());
        }
        state
            .channels
            .push(grammers_session::types::ChannelState { id, pts });
        self.begin_batch()?;
        self.commit_batch(&state)
    }
    pub fn needs_snapshot(&self, message: &Message) -> Result<bool> {
        let current: Option<(i64, i32, Vec<u8>)> = self
            .0
            .query_row(
                "SELECT revision,event_pts,body FROM messages WHERE chat_id=?1 AND message_id=?2",
                params![message.chat_id, message.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((revision, sequence, body)) = current {
            return Ok(revision == message.revision
                && (sequence == 0 || sequence == message.sequence)
                && protect::open(&body)? != message.text.as_bytes());
        }
        Ok(false)
    }
    pub fn observe_old_version(&mut self, message: &Message) -> Result<()> {
        if message.text.len() > 64 * 1024 {
            return Err(std::io::Error::other("Message text is too large").into());
        }
        remember_edit(
            &self.0,
            message.chat_id,
            message.id,
            message.revision,
            message.sequence,
            message.text.as_bytes(),
            protect::seal(message.text.as_bytes())?,
        )
    }
    pub fn begin_batch(&mut self) -> Result<()> {
        self.0.execute_batch("BEGIN IMMEDIATE")?;
        Ok(())
    }
    pub fn commit_batch(&mut self, state: &grammers_session::types::UpdatesState) -> Result<()> {
        if self.0.is_autocommit() {
            return Err(std::io::Error::other("No update transaction").into());
        }
        let mut state = state.clone();
        let mut ids: std::collections::HashSet<i64> = state.channels.iter().map(|c| c.id).collect();
        if let Some(previous) = self.checkpoint()? {
            for channel in previous.channels {
                if ids.insert(channel.id) {
                    state.channels.push(channel);
                }
            }
        }
        let plain = zeroize::Zeroizing::new(serde_json::to_vec(&state)?);
        let cipher = protect::seal(&plain)?;
        self.0.execute("INSERT INTO checkpoint(id,body) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET body=excluded.body",[cipher])?;
        self.0.execute_batch("COMMIT")?;
        Ok(())
    }
    pub fn rollback_batch(&mut self) -> Result<()> {
        if !self.0.is_autocommit() {
            self.0.execute_batch("ROLLBACK")?;
        }
        Ok(())
    }
    pub fn checkpoint(&self) -> Result<Option<grammers_session::types::UpdatesState>> {
        let cipher: Option<Vec<u8>> = self
            .0
            .query_row("SELECT body FROM checkpoint WHERE id=1", [], |r| r.get(0))
            .optional()?;
        cipher
            .map(|cipher| {
                let plain = zeroize::Zeroizing::new(protect::open(&cipher)?);
                Ok(serde_json::from_slice(&plain)?)
            })
            .transpose()
    }
    pub fn memory() -> rusqlite::Result<Self> {
        Self::initialize(Connection::open_in_memory()?)
    }

    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        Self::initialize(Connection::open(path)?)
    }

    fn initialize(connection: Connection) -> rusqlite::Result<Self> {
        connection.busy_timeout(Duration::from_secs(2))?;
        connection.execute_batch(
            "
            PRAGMA foreign_keys = ON;
            PRAGMA journal_mode = WAL;
            PRAGMA cache_size = -2048;
            CREATE TABLE IF NOT EXISTS messages (
                chat_id INTEGER NOT NULL, message_id INTEGER NOT NULL,
                channel_id INTEGER, timestamp INTEGER NOT NULL,
                outgoing INTEGER NOT NULL, deleted INTEGER NOT NULL,
                body BLOB NOT NULL CHECK(length(body) <= 1048576),
                PRIMARY KEY(chat_id, message_id));
            CREATE INDEX IF NOT EXISTS deletion_ids ON messages(channel_id, message_id);
            CREATE TABLE IF NOT EXISTS edits (
                version INTEGER PRIMARY KEY, chat_id INTEGER NOT NULL,
                message_id INTEGER NOT NULL, body BLOB NOT NULL,
                FOREIGN KEY(chat_id, message_id) REFERENCES messages ON DELETE CASCADE);
            CREATE INDEX IF NOT EXISTS edit_messages ON edits(chat_id, message_id);
            CREATE TABLE IF NOT EXISTS deletions (
                scope INTEGER NOT NULL, message_id INTEGER NOT NULL,
                keep_body INTEGER NOT NULL, PRIMARY KEY(scope,message_id));
            CREATE TABLE IF NOT EXISTS checkpoint (id INTEGER PRIMARY KEY CHECK(id=1),body BLOB NOT NULL);
        ",
        )?;
        // Upgrade the initial local prototype schema without replacing its archive.
        for table in ["messages", "edits"] {
            let mut info = connection.prepare(&format!("PRAGMA table_info({table})"))?;
            let columns: Vec<String> = info
                .query_map([], |r| r.get(1))?
                .collect::<rusqlite::Result<_>>()?;
            for column in ["revision", "event_pts"] {
                if !columns.iter().any(|c| c == column) {
                    connection.execute_batch(&format!(
                        "ALTER TABLE {table} ADD COLUMN {column} INTEGER NOT NULL DEFAULT 0"
                    ))?;
                }
            }
            if table == "messages" && !columns.iter().any(|c| c == "presentation") {
                connection.execute_batch("ALTER TABLE messages ADD COLUMN presentation BLOB")?;
            }
        }
        Ok(Self(connection))
    }

    pub fn record(&mut self, message: &Message, keep_edits: bool) -> Result<()> {
        self.record_inner(message, keep_edits, false)
    }

    pub fn record_snapshot(&mut self, message: &Message, keep_edits: bool) -> Result<()> {
        self.record_inner(message, keep_edits, true)
    }

    fn record_inner(
        &mut self,
        message: &Message,
        keep_edits: bool,
        fresh_snapshot: bool,
    ) -> Result<()> {
        if message.text.len() > 64 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Message text is too large",
            )
            .into());
        }
        let tx = self.0.savepoint()?;
        let tombstone: Option<bool> = tx
            .query_row(
                "SELECT keep_body FROM deletions WHERE scope=?1 AND message_id=?2",
                params![message.channel_id.unwrap_or(0), message.id],
                |r| r.get(0),
            )
            .optional()?;
        if tombstone == Some(false) {
            tx.commit()?;
            return Ok(());
        }
        let previous: Option<(Vec<u8>, bool, i64, i32)> = tx
            .query_row(
                "SELECT body, deleted, revision, event_pts FROM messages WHERE chat_id=?1 AND message_id=?2",
                params![message.chat_id, message.id],
                |row| Ok((row.get(0)?, row.get(1)?,row.get(2)?,row.get(3)?)),
            )
            .optional()?;
        let mut deleted = message.deleted || tombstone == Some(true);
        let body = if let Some((cipher, was_deleted, revision, sequence)) = previous {
            deleted |= was_deleted;
            let previous_text = protect::open(&cipher)?;
            let stale = message.revision < revision
                || (message.revision == revision
                    && sequence > 0
                    && ((message.sequence > 0 && message.sequence < sequence)
                        || (message.sequence == 0
                            && !fresh_snapshot
                            && previous_text != message.text.as_bytes())));
            if stale {
                if keep_edits && previous_text != message.text.as_bytes() {
                    remember_edit(
                        &tx,
                        message.chat_id,
                        message.id,
                        message.revision,
                        message.sequence,
                        message.text.as_bytes(),
                        protect::seal(message.text.as_bytes())?,
                    )?;
                }
                tx.commit()?;
                return Ok(());
            }
            if previous_text == message.text.as_bytes() {
                cipher
            } else {
                if keep_edits {
                    remember_edit(
                        &tx,
                        message.chat_id,
                        message.id,
                        revision,
                        sequence,
                        &previous_text,
                        cipher,
                    )?;
                }
                protect::seal(message.text.as_bytes())?
            }
        } else {
            protect::seal(message.text.as_bytes())?
        };
        let presentation = if message.presentation == Default::default() {
            None
        } else {
            let plain = zeroize::Zeroizing::new(serde_json::to_vec(&message.presentation)?);
            if plain.len() > 64 * 1024 {
                return Err("Message presentation is too large".into());
            }
            Some(protect::seal(&plain)?)
        };
        tx.execute(
            "INSERT INTO messages(chat_id,message_id,channel_id,timestamp,outgoing,deleted,body,revision,event_pts,presentation)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) ON CONFLICT(chat_id,message_id) DO UPDATE SET
            body=excluded.body, deleted=excluded.deleted, outgoing=excluded.outgoing,revision=excluded.revision,
            presentation=coalesce(excluded.presentation,messages.presentation),
            event_pts=CASE WHEN excluded.event_pts=0 AND excluded.revision=messages.revision AND excluded.body=messages.body THEN messages.event_pts ELSE excluded.event_pts END",
            params![
                message.chat_id,
                message.id,
                message.channel_id,
                message.timestamp,
                message.outgoing,
                deleted,
                body,
                message.revision,
                message.sequence,
                presentation
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn delete(
        &mut self,
        channel: Option<i64>,
        ids: &[i32],
        keep_deleted: bool,
    ) -> rusqlite::Result<()> {
        let tx = self.0.savepoint()?;
        let sql = if keep_deleted {
            "UPDATE messages SET deleted=1 WHERE message_id=?1 AND channel_id IS ?2"
        } else {
            "DELETE FROM messages WHERE message_id=?1 AND channel_id IS ?2"
        };
        {
            let mut statement = tx.prepare_cached(sql)?;
            for id in ids {
                tx.execute("INSERT INTO deletions(scope,message_id,keep_body) VALUES(?1,?2,?3) ON CONFLICT(scope,message_id) DO UPDATE SET keep_body=MIN(keep_body,excluded.keep_body)",params![channel.unwrap_or(0),id,keep_deleted])?;
                statement.execute(params![id, channel])?;
            }
        }
        tx.commit()
    }

    pub fn messages(&self, chat: i64, limit: usize) -> Result<Vec<Message>> {
        self.messages_before(chat, limit, None)
    }

    pub fn is_deleted(&self, channel: Option<i64>, id: i32) -> rusqlite::Result<bool> {
        self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM deletions WHERE scope=?1 AND message_id=?2)",
            params![channel.unwrap_or(0), id],
            |row| row.get(0),
        )
    }

    pub fn has_any(&self, chat: i64, ids: &[i32]) -> rusqlite::Result<bool> {
        let mut statement = self.0.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE chat_id=?1 AND message_id=?2)",
        )?;
        for id in ids {
            if statement.query_row(params![chat, id], |r| r.get::<_, bool>(0))? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn messages_before(
        &self,
        chat: i64,
        limit: usize,
        before: Option<i32>,
    ) -> Result<Vec<Message>> {
        let mut statement = self.0.prepare_cached(
            "SELECT chat_id,channel_id,message_id,timestamp,
            outgoing,deleted,body,(SELECT COUNT(*) FROM edits e WHERE e.chat_id=m.chat_id
                AND e.message_id=m.message_id),revision,event_pts,presentation FROM messages m
            WHERE chat_id=?1 AND (?3 IS NULL OR message_id < ?3)
            ORDER BY message_id DESC LIMIT ?2",
        )?;
        let mut rows = statement.query(params![chat, limit.min(MESSAGE_WINDOW) as i64, before])?;
        let mut messages = Vec::new();
        while let Some(row) = rows.next()? {
            let body: Vec<u8> = row.get(6)?;
            messages.push(Message {
                chat_id: row.get(0)?,
                channel_id: row.get(1)?,
                id: row.get(2)?,
                timestamp: row.get(3)?,
                revision: row.get(8)?,
                sequence: row.get(9)?,
                outgoing: row.get(4)?,
                deleted: row.get(5)?,
                text: String::from_utf8(protect::open(&body)?)?,
                edits: usize::try_from(row.get::<_, i64>(7)?)?,
                presentation: row
                    .get::<_, Option<Vec<u8>>>(10)?
                    .map(|cipher| -> Result<_> {
                        let plain = zeroize::Zeroizing::new(protect::open(&cipher)?);
                        Ok(serde_json::from_slice(&plain)?)
                    })
                    .transpose()?
                    .unwrap_or_default(),
            });
        }
        messages.reverse();
        Ok(messages)
    }

    pub fn edits(&self, chat: i64, id: i32) -> Result<Vec<String>> {
        let mut statement = self.0.prepare_cached(
            "SELECT body FROM edits WHERE chat_id=?1 AND message_id=?2 ORDER BY revision,event_pts,version LIMIT 100",
        )?;
        let mut rows = statement.query(params![chat, id])?;
        let mut edits = Vec::new();
        while let Some(row) = rows.next()? {
            let body: Vec<u8> = row.get(0)?;
            edits.push(String::from_utf8(protect::open(&body)?)?);
        }
        Ok(edits)
    }
}

fn remember_edit(
    connection: &Connection,
    chat: i64,
    id: i32,
    revision: i64,
    sequence: i32,
    plain: &[u8],
    cipher: Vec<u8>,
) -> Result<()> {
    let mut statement = connection.prepare_cached(
        "SELECT body FROM edits WHERE chat_id=?1 AND message_id=?2 AND revision=?3",
    )?;
    let mut rows = statement.query(params![chat, id, revision])?;
    while let Some(row) = rows.next()? {
        let saved: Vec<u8> = row.get(0)?;
        if protect::open(&saved)? == plain {
            return Ok(());
        }
    }
    connection.execute(
        "INSERT INTO edits(chat_id,message_id,revision,event_pts,body) VALUES(?1,?2,?3,?4,?5)",
        params![chat, id, revision, sequence, cipher],
    )?;
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::model::fixture;

    #[test]
    fn edit_updates_are_idempotent_and_previous_text_is_preserved() {
        let mut db = Archive::memory().unwrap();
        db.record(&fixture(1, None, 10, "before"), true).unwrap();
        db.record(&fixture(1, None, 10, "after"), true).unwrap();
        db.record(&fixture(1, None, 10, "after"), true).unwrap();
        assert_eq!(db.edits(1, 10).unwrap(), vec!["before"]);
        assert_eq!(db.messages(1, 100).unwrap()[0].text, "after");
    }

    #[test]
    fn deletion_scope_preserves_other_channels_and_private_chats() {
        let mut db = Archive::memory().unwrap();
        for (chat, channel) in [(1, None), (2, Some(20)), (3, Some(30))] {
            db.record(&fixture(chat, channel, 10, "received"), true)
                .unwrap();
        }
        db.delete(Some(20), &[10], true).unwrap();
        assert!(!db.messages(1, 10).unwrap()[0].deleted);
        assert!(db.messages(2, 10).unwrap()[0].deleted);
        assert!(!db.messages(3, 10).unwrap()[0].deleted);
        db.delete(None, &[10], true).unwrap();
        assert!(db.messages(1, 10).unwrap()[0].deleted);
        assert!(!db.messages(3, 10).unwrap()[0].deleted);
    }

    #[test]
    fn late_history_does_not_resurrect_deleted_messages_and_optout_removes_them() {
        let mut db = Archive::memory().unwrap();
        let msg = fixture(1, None, 10, "received");
        db.record(&msg, true).unwrap();
        db.delete(None, &[10], true).unwrap();
        db.record(&msg, true).unwrap();
        assert!(db.messages(1, 10).unwrap()[0].deleted);
        db.delete(None, &[10], false).unwrap();
        assert!(db.messages(1, 10).unwrap().is_empty());
    }

    #[test]
    fn archived_text_is_not_stored_in_plaintext() {
        let mut db = Archive::memory().unwrap();
        db.record(&fixture(1, None, 10, "private fixture text"), true)
            .unwrap();
        let cipher: Vec<u8> =
            db.0.query_row("SELECT body FROM messages", [], |r| r.get(0))
                .unwrap();
        assert!(!cipher.windows(20).any(|w| w == b"private fixture text"));
        assert_eq!(db.messages(1, 10).unwrap()[0].text, "private fixture text");
    }

    #[test]
    fn tombstones_cover_unknown_deletes_and_optout_even_after_late_history() {
        let mut db = Archive::memory().unwrap();
        db.delete(Some(20), &[10], true).unwrap();
        db.record(&fixture(2, Some(20), 10, "late"), true).unwrap();
        assert!(db.messages(2, 10).unwrap()[0].deleted);
        db.delete(None, &[11], false).unwrap();
        db.record(&fixture(1, None, 11, "late"), true).unwrap();
        assert!(db.messages(1, 10).unwrap().is_empty());
        db.delete(Some(20), &[10], false).unwrap();
        db.record(&fixture(2, Some(20), 10, "late again"), true)
            .unwrap();
        assert!(db.messages(2, 10).unwrap().is_empty());
        db.record(&fixture(3, Some(30), 10, "other channel"), true)
            .unwrap();
        assert!(!db.messages(3, 10).unwrap()[0].deleted);
    }

    #[test]
    fn older_edits_never_replace_a_newer_snapshot_or_duplicate_history() {
        let mut db = Archive::memory().unwrap();
        let mut current = fixture(1, None, 10, "C");
        current.revision = 30;
        db.record(&current, true).unwrap();
        let mut older = current.clone();
        older.text = "B".into();
        older.revision = 20;
        db.record(&older, true).unwrap();
        db.record(&older, true).unwrap();
        db.record(&current, true).unwrap();
        assert_eq!(db.messages(1, 10).unwrap()[0].text, "C");
        assert_eq!(db.edits(1, 10).unwrap(), vec!["B"]);
    }

    #[test]
    fn equal_second_edits_require_a_fresh_snapshot_without_reverting_current_text() {
        let mut db = Archive::memory().unwrap();
        let mut latest = fixture(1, None, 10, "C");
        latest.revision = 30;
        db.record(&latest, true).unwrap();
        let mut queued = latest.clone();
        queued.text = "B".into();
        queued.sequence = 12;
        assert!(db.needs_snapshot(&queued).unwrap());
        db.observe_old_version(&queued).unwrap();
        db.observe_old_version(&queued).unwrap();
        db.record(&latest, true).unwrap();
        assert_eq!(db.messages(1, 10).unwrap()[0].text, "C");
        assert_eq!(db.edits(1, 10).unwrap(), vec!["B"]);
        latest.text = "D".into();
        latest.sequence = 0;
        db.record(&latest, true).unwrap();
        assert!(db.needs_snapshot(&queued).unwrap());
        assert_eq!(db.messages(1, 10).unwrap()[0].text, "D");
    }

    #[test]
    fn buffered_snapshot_cannot_replace_a_live_edit_from_the_same_second() {
        let mut db = Archive::memory().unwrap();
        let mut live = fixture(1, None, 10, "D");
        live.revision = 30;
        live.sequence = 15;
        db.record(&live, true).unwrap();
        let mut buffered = live.clone();
        buffered.text = "C".into();
        buffered.sequence = 0;
        db.record(&buffered, true).unwrap();
        assert_eq!(db.messages(1, 10).unwrap()[0].text, "D");
    }

    #[test]
    fn new_channel_baselines_survive_batches_that_do_not_yet_know_them() {
        let mut db = Archive::memory().unwrap();
        let state = grammers_session::types::UpdatesState {
            pts: 42,
            ..Default::default()
        };
        db.begin_batch().unwrap();
        db.commit_batch(&state).unwrap();
        db.register_channel_baseline(10, 5).unwrap();
        db.register_channel_baseline(10, 999).unwrap();
        db.register_channel_baseline(20, 7).unwrap();
        db.begin_batch().unwrap();
        db.commit_batch(&state).unwrap();
        let saved = db.checkpoint().unwrap().unwrap();
        assert_eq!(saved.pts, 42);
        assert!(saved.channels.iter().any(|c| c.id == 10 && c.pts == 5));
        assert!(saved.channels.iter().any(|c| c.id == 20 && c.pts == 7));
    }

    #[test]
    fn archive_changes_and_catchup_cursor_commit_or_rollback_together() {
        let mut db = Archive::memory().unwrap();
        assert!(db.checkpoint().unwrap().is_none());
        db.record(&fixture(1, None, 10, "A"), true).unwrap();
        db.begin_batch().unwrap();
        db.delete(None, &[10], true).unwrap();
        db.record(&fixture(1, None, 11, "partial batch"), true)
            .unwrap();
        db.rollback_batch().unwrap();
        assert_eq!(db.messages(1, 10).unwrap().len(), 1);
        assert!(!db.messages(1, 10).unwrap()[0].deleted);
        assert!(db.checkpoint().unwrap().is_none());
        db.begin_batch().unwrap();
        db.delete(None, &[10], true).unwrap();
        let state = grammers_session::types::UpdatesState {
            pts: 42,
            ..Default::default()
        };
        db.commit_batch(&state).unwrap();
        assert!(db.messages(1, 10).unwrap()[0].deleted);
        assert_eq!(db.checkpoint().unwrap().unwrap().pts, 42);
    }
}

#[cfg(test)]
mod presentation_tests {
    use super::*;
    #[test]
    fn upgrading_an_old_schema_preserves_the_original_ciphertext_and_messages() {
        let mut archive = Archive::memory().unwrap();
        archive
            .record(
                &crate::model::fixture(1, None, 10, "legacy private text"),
                true,
            )
            .unwrap();
        let body: Vec<u8> = archive
            .0
            .query_row("SELECT body FROM messages", [], |r| r.get(0))
            .unwrap();
        archive
            .0
            .execute_batch("ALTER TABLE messages DROP COLUMN presentation")
            .unwrap();
        let upgraded = Archive::initialize(archive.0).unwrap();
        let unchanged: Vec<u8> = upgraded
            .0
            .query_row("SELECT body FROM messages", [], |r| r.get(0))
            .unwrap();
        assert_eq!(body, unchanged);
        let messages = upgraded.messages(1, 50).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].text, "legacy private text");
        assert_eq!(messages[0].presentation, Default::default());
    }
    #[test]
    fn authors_and_reply_context_roundtrip_encrypted_and_legacy_rows_remain_readable() {
        let mut archive = Archive::memory().unwrap();
        let mut message = crate::model::fixture(1, None, 2, "body");
        archive.record(&message, true).unwrap();
        assert_eq!(
            archive.messages(1, 50).unwrap()[0].presentation,
            Default::default()
        );
        message.presentation = crate::model::MessagePresentation {
            sender_id: Some(5),
            sender: "private-sender-marker".into(),
            reply_to: Some(1),
            ..Default::default()
        };
        archive.record(&message, true).unwrap();
        let cipher: Vec<u8> = archive
            .0
            .query_row("SELECT presentation FROM messages", [], |r| r.get(0))
            .unwrap();
        assert!(
            !cipher
                .windows(b"private-sender-marker".len())
                .any(|w| w == b"private-sender-marker")
        );
        assert_eq!(
            archive.messages(1, 50).unwrap()[0].presentation,
            message.presentation
        );
        let expected = message.presentation.clone();
        message.presentation = Default::default();
        archive.record(&message, true).unwrap();
        assert_eq!(archive.messages(1, 50).unwrap()[0].presentation, expected);
    }
}
