use crate::archive::Result;
use grammers_client::{Client, peer::Peer, tl};
use grammers_session::types::{PeerId, PeerRef};
use std::{
    collections::{HashMap, VecDeque},
    future::Future,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DialogKind {
    #[default]
    User,
    Bot,
    Group,
    Channel,
    Community,
}

#[derive(Clone, Debug, Default)]
pub struct Dialog {
    pub id: i64,
    pub name: String,
    pub preview: String,
    pub date: i64,
    pub unread: u32,
    pub unread_mark: bool,
    pub mentions: u32,
    pub muted: bool,
    pub pinned: bool,
    pub pin_order: usize,
    pub archived: bool,
    pub kind: DialogKind,
    pub contact: bool,
    pub photo_id: Option<i64>,
    pub saved_messages: bool,
    pub status: String,
    pub read_outbox_max: i32,
    pub read_inbox_max: i32,
    pub top_message: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Scope {
    #[default]
    All,
    Archive,
    Custom(i32),
}

#[derive(Clone, Debug, Default)]
pub struct ChatFolder {
    pub id: i32,
    pub title: String,
    pub emoticon: Option<String>,
    pub pinned: Vec<i64>,
    pub include: Vec<i64>,
    pub exclude: Vec<i64>,
    pub contacts: bool,
    pub non_contacts: bool,
    pub groups: bool,
    pub broadcasts: bool,
    pub bots: bool,
    pub exclude_muted: bool,
    pub exclude_read: bool,
    pub exclude_archived: bool,
    pub source: Option<tl::enums::DialogFilter>,
    pub self_id: i64,
}

impl ChatFolder {
    pub fn contains(&self, dialog: &Dialog) -> bool {
        if self.exclude.contains(&dialog.id) {
            return false;
        }
        if self.include.contains(&dialog.id) || self.pinned.contains(&dialog.id) {
            return true;
        }
        let category = match dialog.kind {
            DialogKind::User => {
                if dialog.contact {
                    self.contacts
                } else {
                    self.non_contacts
                }
            }
            DialogKind::Bot => self.bots,
            DialogKind::Group => self.groups,
            DialogKind::Channel => self.broadcasts,
            DialogKind::Community => false,
        };
        category
            && (!self.exclude_archived || !dialog.archived)
            && (!self.exclude_muted || !dialog.muted || (dialog.mentions > 0 && !dialog.archived))
            && (!self.exclude_read
                || dialog.unread > 0
                || dialog.unread_mark
                || dialog.mentions > 0)
    }

    pub fn from_raw(source: tl::enums::DialogFilter, self_id: i64) -> Option<Self> {
        let folder = match &source {
            tl::enums::DialogFilter::Default => return None,
            tl::enums::DialogFilter::Filter(f) => Self {
                id: f.id,
                title: title_text(&f.title).to_owned(),
                emoticon: f.emoticon.clone(),
                pinned: input_ids(&f.pinned_peers, self_id),
                include: input_ids(&f.include_peers, self_id),
                exclude: input_ids(&f.exclude_peers, self_id),
                contacts: f.contacts,
                non_contacts: f.non_contacts,
                groups: f.groups,
                broadcasts: f.broadcasts,
                bots: f.bots,
                exclude_muted: f.exclude_muted,
                exclude_read: f.exclude_read,
                exclude_archived: f.exclude_archived,
                ..Default::default()
            },
            tl::enums::DialogFilter::Chatlist(f) => Self {
                id: f.id,
                title: title_text(&f.title).to_owned(),
                emoticon: f.emoticon.clone(),
                pinned: input_ids(&f.pinned_peers, self_id),
                include: input_ids(&f.include_peers, self_id),
                ..Default::default()
            },
        };
        Some(Self {
            source: Some(source),
            self_id,
            ..folder
        })
    }

    pub fn editable(&self) -> bool {
        !matches!(self.source, Some(tl::enums::DialogFilter::Chatlist(_)))
    }

    fn to_raw(&self, peers: &HashMap<i64, PeerRef>) -> Result<tl::enums::DialogFilter> {
        if !self.editable() {
            return Err("Редактирование общей папки пока не поддерживается".into());
        }
        if self.id < 2 || self.title.trim().is_empty() || self.title.chars().count() > 12 {
            return Err("Название папки должно содержать от 1 до 12 символов".into());
        }
        if self.pinned.is_empty()
            && self.include.is_empty()
            && !(self.contacts || self.non_contacts || self.groups || self.broadcasts || self.bots)
        {
            return Err("Добавьте в папку хотя бы один чат или тип чатов".into());
        }
        let title = tl::types::TextWithEntities {
            text: self.title.clone(),
            entities: vec![],
        }
        .into();
        let mut raw = match &self.source {
            Some(tl::enums::DialogFilter::Filter(f)) => f.clone(),
            _ => tl::types::DialogFilter {
                contacts: false,
                non_contacts: false,
                groups: false,
                broadcasts: false,
                bots: false,
                exclude_muted: false,
                exclude_read: false,
                exclude_archived: false,
                title_noanimate: false,
                id: self.id,
                title,
                emoticon: self.emoticon.clone(),
                color: None,
                pinned_peers: vec![],
                include_peers: vec![],
                exclude_peers: vec![],
            },
        };
        let existing = [&raw.pinned_peers, &raw.include_peers, &raw.exclude_peers]
            .into_iter()
            .flatten()
            .filter_map(|peer| input_id(peer, self.self_id).map(|id| (id, peer.clone())))
            .collect::<HashMap<_, _>>();
        let resolve = |ids: &[i64]| -> Result<Vec<tl::enums::InputPeer>> {
            ids.iter()
                .map(|id| {
                    peers
                        .get(id)
                        .copied()
                        .map(Into::into)
                        .or_else(|| existing.get(id).cloned())
                        .ok_or_else(|| {
                            format!("Чат {id} ещё не загружен. Обновите список чатов").into()
                        })
                })
                .collect()
        };
        raw.id = self.id;
        if title_text(&raw.title) != self.title {
            raw.title = tl::types::TextWithEntities {
                text: self.title.clone(),
                entities: vec![],
            }
            .into();
        }
        raw.emoticon = self.emoticon.clone();
        raw.contacts = self.contacts;
        raw.non_contacts = self.non_contacts;
        raw.groups = self.groups;
        raw.broadcasts = self.broadcasts;
        raw.bots = self.bots;
        raw.exclude_muted = self.exclude_muted;
        raw.exclude_read = self.exclude_read;
        raw.exclude_archived = self.exclude_archived;
        raw.pinned_peers = resolve(&self.pinned)?;
        raw.include_peers = resolve(&self.include)?;
        raw.exclude_peers = resolve(&self.exclude)?;
        Ok(raw.into())
    }
}

pub fn sorted_dialogs<'a>(
    dialogs: &'a [Dialog],
    scope: Scope,
    folders: &[ChatFolder],
) -> Vec<&'a Dialog> {
    let folder = match scope {
        Scope::Custom(id) => folders.iter().find(|f| f.id == id),
        _ => None,
    };
    let mut result = dialogs
        .iter()
        .filter(|dialog| match scope {
            Scope::All => !dialog.archived,
            Scope::Archive => dialog.archived,
            Scope::Custom(_) => folder.is_some_and(|f| f.contains(dialog)),
        })
        .collect::<Vec<_>>();
    let pin = |dialog: &Dialog| match folder {
        Some(f) => f.pinned.iter().position(|id| *id == dialog.id),
        None => dialog.pinned.then_some(dialog.pin_order),
    };
    result.sort_by_key(|d| {
        (
            pin(d).is_none(),
            pin(d).unwrap_or(usize::MAX),
            std::cmp::Reverse(d.date),
            d.id,
        )
    });
    result
}

fn input_id(peer: &tl::enums::InputPeer, self_id: i64) -> Option<i64> {
    Some(
        match peer {
            tl::enums::InputPeer::Empty => return None,
            tl::enums::InputPeer::PeerSelf => return (self_id > 0).then_some(self_id),
            tl::enums::InputPeer::User(p) => PeerId::user_unchecked(p.user_id),
            tl::enums::InputPeer::Chat(p) => PeerId::chat_unchecked(p.chat_id),
            tl::enums::InputPeer::Channel(p) => PeerId::channel_unchecked(p.channel_id),
            tl::enums::InputPeer::UserFromMessage(p) => PeerId::user_unchecked(p.user_id),
            tl::enums::InputPeer::ChannelFromMessage(p) => PeerId::channel_unchecked(p.channel_id),
        }
        .bot_api_dialog_id_unchecked(),
    )
}

fn title_text(title: &tl::enums::TextWithEntities) -> &str {
    let tl::enums::TextWithEntities::Entities(title) = title;
    &title.text
}

fn input_ids(peers: &[tl::enums::InputPeer], self_id: i64) -> Vec<i64> {
    peers
        .iter()
        .filter_map(|peer| input_id(peer, self_id))
        .collect()
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NotifyDefaults {
    pub users: i32,
    pub groups: i32,
    pub channels: i32,
}

impl NotifyDefaults {
    fn mute_until(self, kind: DialogKind) -> i32 {
        match kind {
            DialogKind::User | DialogKind::Bot => self.users,
            DialogKind::Channel => self.channels,
            DialogKind::Group | DialogKind::Community => self.groups,
        }
    }
}

impl Dialog {
    pub fn read_ack(&mut self, max_id: i32) {
        self.read_inbox_max = self.read_inbox_max.max(max_id);
        if self.top_message > 0 && max_id >= self.top_message {
            self.unread = 0;
        }
        self.unread_mark = false;
    }
    pub fn apply_list_folder(
        &mut self,
        raw: &tl::enums::Dialog,
        archived: bool,
        pin_order: Option<usize>,
    ) -> bool {
        // GetDialogs can prepend global pins; only GetPinnedDialogs establishes their scope.
        if pin_order.is_none() && matches!(raw, tl::enums::Dialog::Dialog(d) if d.pinned) {
            return false;
        }
        self.archived = match raw {
            tl::enums::Dialog::Dialog(d) => d.folder_id.map_or(archived, |id| id == 1),
            _ => archived,
        };
        if let Some(order) = pin_order {
            self.pinned = true;
            self.pin_order = order;
        }
        true
    }

    pub fn from_telegram(
        dialog: &grammers_client::peer::Dialog,
        now: i64,
        pin_order: usize,
        defaults: &NotifyDefaults,
    ) -> Option<Self> {
        let mut item = Self {
            id: dialog.peer_id().bot_api_dialog_id_unchecked(),
            name: dialog
                .peer()
                .name()
                .unwrap_or("Удалённый аккаунт")
                .to_owned(),
            pin_order,
            ..Default::default()
        };
        item.update_peer(dialog.peer());
        if !item.apply_raw(&dialog.raw, now, defaults) {
            return None;
        }
        if let Some(message) = &dialog.last_message {
            item.preview = message_preview(&message.raw);
            item.date = message.date().as_second();
        }
        Some(item)
    }

    fn update_peer(&mut self, peer: &Peer) {
        self.name = peer.name().unwrap_or("Удалённый аккаунт").to_owned();
        self.photo_id = match peer {
            Peer::User(u) => u.photo().map(|p| p.photo_id),
            Peer::Group(g) => g.photo().map(|p| p.photo_id),
            Peer::Channel(c) => c.photo().map(|p| p.photo_id),
            Peer::Community(c) => c.photo().map(|p| p.photo_id),
        };
        self.saved_messages = matches!(peer,Peer::User(u) if u.is_self());
        self.status = match peer {
            Peer::User(u) if u.is_self() => "Сообщения для себя".into(),
            Peer::User(u) if u.is_bot() => "бот".into(),
            Peer::User(u) => match u.status() {
                tl::enums::UserStatus::Online(_) => "в сети",
                tl::enums::UserStatus::Recently(_) => "был(а) недавно",
                tl::enums::UserStatus::LastWeek(_) => "был(а) на этой неделе",
                tl::enums::UserStatus::LastMonth(_) => "был(а) в этом месяце",
                tl::enums::UserStatus::Offline(_) => "не в сети",
                _ => "был(а) давно",
            }
            .into(),
            Peer::Group(_) => "группа".into(),
            Peer::Channel(_) => "канал".into(),
            Peer::Community(_) => "сообщество".into(),
        };
        if self.saved_messages {
            self.name = "Избранное".into();
        }
        self.kind = match peer {
            Peer::User(user) => {
                self.contact = user.contact();
                if user.is_bot() {
                    DialogKind::Bot
                } else {
                    DialogKind::User
                }
            }
            Peer::Group(_) => DialogKind::Group,
            Peer::Channel(_) => DialogKind::Channel,
            Peer::Community(_) => DialogKind::Community,
        };
    }

    fn apply_raw(&mut self, raw: &tl::enums::Dialog, now: i64, defaults: &NotifyDefaults) -> bool {
        let d = match raw {
            tl::enums::Dialog::Dialog(d) => d,
            tl::enums::Dialog::Community(d) => {
                self.pinned = d.pinned;
                let tl::enums::PeerNotifySettings::Settings(settings) = &d.notify_settings;
                self.muted = i64::from(settings.mute_until.unwrap_or(defaults.groups)) > now;
                return true;
            }
            tl::enums::Dialog::Folder(_) => return false,
        };
        self.unread = d.unread_count.max(0) as u32;
        self.read_outbox_max = d.read_outbox_max_id;
        self.read_inbox_max = d.read_inbox_max_id;
        self.top_message = d.top_message;
        self.unread_mark = d.unread_mark;
        self.mentions = d.unread_mentions_count.max(0) as u32;
        self.pinned = d.pinned;
        // Partial dialog responses can omit the folder; only an explicit value moves a chat.
        if let Some(folder) = d.folder_id {
            self.archived = folder == 1;
        }
        let tl::enums::PeerNotifySettings::Settings(settings) = &d.notify_settings;
        self.muted = i64::from(
            settings
                .mute_until
                .unwrap_or(defaults.mute_until(self.kind)),
        ) > now;
        true
    }
}

fn message_preview(message: &tl::enums::Message) -> String {
    match message {
        tl::enums::Message::Message(m) if !m.message.is_empty() => m.message.clone(),
        tl::enums::Message::Message(m) if m.media.is_some() => "Медиафайл".into(),
        tl::enums::Message::Service(_) => "Служебное сообщение".into(),
        _ => String::new(),
    }
}

pub async fn fetch_folders(client: &Client, self_id: i64) -> Result<Vec<ChatFolder>> {
    let tl::enums::messages::DialogFilters::Filters(filters) = client
        .invoke(&tl::functions::messages::GetDialogFilters {})
        .await?;
    Ok(filters
        .filters
        .into_iter()
        .filter_map(|f| ChatFolder::from_raw(f, self_id))
        .collect())
}

pub async fn fetch_notify_defaults(client: &Client) -> Result<NotifyDefaults> {
    let mut values = [0; 3];
    for (index, peer) in [
        tl::enums::InputNotifyPeer::InputNotifyUsers,
        tl::enums::InputNotifyPeer::InputNotifyChats,
        tl::enums::InputNotifyPeer::InputNotifyBroadcasts,
    ]
    .into_iter()
    .enumerate()
    {
        let tl::enums::PeerNotifySettings::Settings(settings) = client
            .invoke(&tl::functions::account::GetNotifySettings { peer })
            .await?;
        values[index] = settings.mute_until.unwrap_or(0);
    }
    Ok(NotifyDefaults {
        users: values[0],
        groups: values[1],
        channels: values[2],
    })
}

pub async fn set_archived(client: &Client, peer: PeerRef, archived: bool) -> Result<()> {
    client
        .invoke(&tl::functions::folders::EditPeerFolders {
            folder_peers: vec![
                tl::types::InputFolderPeer {
                    peer: peer.into(),
                    folder_id: i32::from(archived),
                }
                .into(),
            ],
        })
        .await?;
    Ok(())
}

pub async fn save_folder(
    client: &Client,
    folder: &ChatFolder,
    peers: &HashMap<i64, PeerRef>,
) -> Result<()> {
    let filter = folder.to_raw(peers)?;
    if !client
        .invoke(&tl::functions::messages::UpdateDialogFilter {
            id: folder.id,
            filter: Some(filter),
        })
        .await?
    {
        return Err("Telegram не подтвердил сохранение папки".into());
    }
    Ok(())
}

pub async fn delete_folder(client: &Client, id: i32) -> Result<()> {
    if id < 2 {
        return Err("Нельзя удалить системную папку".into());
    }
    if !client
        .invoke(&tl::functions::messages::UpdateDialogFilter { id, filter: None })
        .await?
    {
        return Err("Telegram не подтвердил удаление папки".into());
    }
    Ok(())
}

pub struct DialogRefresh {
    pub dialogs: Vec<Dialog>,
    pub completed: Vec<i64>,
}

fn peer_unavailable(error: &grammers_client::InvocationError) -> bool {
    [
        "CHANNEL_INVALID",
        "CHANNEL_PRIVATE",
        "PEER_ID_INVALID",
        "USER_ID_INVALID",
        "CHAT_ID_INVALID",
    ]
    .iter()
    .any(|name| error.is(name))
}

async fn dialog_batches<F, Fut>(
    peers: Vec<(i64, tl::enums::InputDialogPeer)>,
    mut request: F,
) -> Result<(Vec<tl::types::messages::PeerDialogs>, Vec<i64>)>
where
    F: FnMut(Vec<tl::enums::InputDialogPeer>) -> Fut,
    Fut: Future<
        Output = std::result::Result<
            tl::enums::messages::PeerDialogs,
            grammers_client::InvocationError,
        >,
    >,
{
    let mut pending = VecDeque::from([peers]);
    let mut responses = Vec::new();
    let mut completed = Vec::new();
    // Bound a bad-peer recovery burst; unprocessed peers stay queued for the next tick.
    for _ in 0..8 {
        let Some(mut batch) = pending.pop_front() else {
            break;
        };
        match request(batch.iter().map(|(_, peer)| peer.clone()).collect()).await {
            Ok(tl::enums::messages::PeerDialogs::Dialogs(data)) => {
                completed.extend(batch.iter().map(|(id, _)| *id));
                responses.push(data);
            }
            Err(error) if peer_unavailable(&error) => {
                if batch.len() == 1 {
                    // Keep the last known state of inaccessible peers, without poisoning other chats.
                    completed.push(batch[0].0);
                } else {
                    let right = batch.split_off(batch.len() / 2);
                    pending.push_front(right);
                    pending.push_front(batch);
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok((responses, completed))
}

pub async fn refresh_dialogs(
    client: &Client,
    items: &[(PeerRef, Dialog)],
    now: i64,
    defaults: &NotifyDefaults,
) -> Result<DialogRefresh> {
    if items.is_empty() {
        return Ok(DialogRefresh {
            dialogs: vec![],
            completed: vec![],
        });
    }
    if items.len() > 100 {
        return Err("За один запрос можно обновить не более 100 чатов".into());
    }
    let peers = items
        .iter()
        .map(|(peer, dialog)| {
            (
                dialog.id,
                tl::types::InputDialogPeer {
                    peer: if dialog.saved_messages {
                        tl::enums::InputPeer::PeerSelf
                    } else {
                        (*peer).into()
                    },
                }
                .into(),
            )
        })
        .collect();
    let (responses, completed) = dialog_batches(peers, |peers| async move {
        client
            .invoke(&tl::functions::messages::GetPeerDialogs { peers })
            .await
    })
    .await?;
    let mut result = Vec::new();
    for data in responses {
        for raw in data.dialogs {
            let tl::enums::Dialog::Dialog(d) = &raw else {
                continue;
            };
            let id = PeerId::from(&d.peer).bot_api_dialog_id_unchecked();
            let Some((_, old)) = items.iter().find(|(_, item)| item.id == id) else {
                continue;
            };
            let mut item = old.clone();
            if let tl::enums::Peer::User(peer) = &d.peer
                && let Some(user) = data.users.iter().find(|u| u.id() == peer.user_id)
            {
                item.update_peer(&Peer::User(grammers_client::peer::User::from_raw(
                    client,
                    user.clone(),
                )));
            }
            if let Some(chat) = data.chats.iter().find(|c| {
                match c {
                    tl::enums::Chat::Empty(c) => PeerId::chat_unchecked(c.id),
                    tl::enums::Chat::Chat(c) => PeerId::chat_unchecked(c.id),
                    tl::enums::Chat::Forbidden(c) => PeerId::chat_unchecked(c.id),
                    tl::enums::Chat::Channel(c) => PeerId::channel_unchecked(c.id),
                    tl::enums::Chat::ChannelForbidden(c) => PeerId::channel_unchecked(c.id),
                    tl::enums::Chat::Community(c) => PeerId::channel_unchecked(c.id),
                    tl::enums::Chat::CommunityForbidden(c) => PeerId::channel_unchecked(c.id),
                }
                .bot_api_dialog_id_unchecked()
                    == id
            }) {
                item.update_peer(&Peer::from_raw(client, chat.clone()));
            }
            item.apply_raw(&raw, now, defaults);
            if let Some(message) = data.messages.iter().find(|m| match m {
                tl::enums::Message::Message(m) => {
                    m.id == d.top_message
                        && PeerId::from(&m.peer_id).bot_api_dialog_id_unchecked() == id
                }
                tl::enums::Message::Service(m) => {
                    m.id == d.top_message
                        && PeerId::from(&m.peer_id).bot_api_dialog_id_unchecked() == id
                }
                _ => false,
            }) {
                item.preview = message_preview(message);
                item.date = i64::from(match message {
                    tl::enums::Message::Message(m) => m.date,
                    tl::enums::Message::Service(m) => m.date,
                    _ => 0,
                });
            } else if d.top_message == 0 {
                item.preview.clear();
                item.date = 0;
            }
            result.push(item);
        }
    }
    Ok(DialogRefresh {
        dialogs: result,
        completed,
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum MetadataChange {
    None,
    Folders,
    Notifications,
    Peers(Vec<i64>),
    Archive(Vec<(i64, bool)>),
    All,
}

pub fn metadata_change(update: &tl::enums::Update) -> MetadataChange {
    use tl::enums::Update as U;
    let peer = |peer: &tl::enums::Peer| vec![PeerId::from(peer).bot_api_dialog_id_unchecked()];
    let dialog_peer = |dialog: &tl::enums::DialogPeer| match dialog {
        tl::enums::DialogPeer::Peer(p) => MetadataChange::Peers(peer(&p.peer)),
        _ => MetadataChange::All,
    };
    match update {
        U::DialogFilter(_) | U::DialogFilterOrder(_) | U::DialogFilters => MetadataChange::Folders,
        U::NotifySettings(_) => MetadataChange::Notifications,
        U::FolderPeers(u) => MetadataChange::Archive(
            u.folder_peers
                .iter()
                .map(|p| {
                    let tl::enums::FolderPeer::Peer(p) = p;
                    (
                        PeerId::from(&p.peer).bot_api_dialog_id_unchecked(),
                        p.folder_id == 1,
                    )
                })
                .collect(),
        ),
        U::ReadHistoryInbox(u) => MetadataChange::Peers(peer(&u.peer)),
        U::ReadHistoryOutbox(u) => MetadataChange::Peers(peer(&u.peer)),
        U::ReadChannelInbox(u) => MetadataChange::Peers(vec![
            PeerId::channel_unchecked(u.channel_id).bot_api_dialog_id_unchecked(),
        ]),
        U::ReadChannelOutbox(u) => MetadataChange::Peers(vec![
            PeerId::channel_unchecked(u.channel_id).bot_api_dialog_id_unchecked(),
        ]),
        U::ReadMessagesContents(_) | U::DeleteMessages(_) => MetadataChange::All,
        U::ChannelReadMessagesContents(u) => MetadataChange::Peers(vec![
            PeerId::channel_unchecked(u.channel_id).bot_api_dialog_id_unchecked(),
        ]),
        U::DeleteChannelMessages(u) => MetadataChange::Peers(vec![
            PeerId::channel_unchecked(u.channel_id).bot_api_dialog_id_unchecked(),
        ]),
        U::DialogUnreadMark(u) => dialog_peer(&u.peer),
        U::DialogPinned(_) | U::PinnedDialogs(_) => MetadataChange::All,
        U::UserName(u) => MetadataChange::Peers(vec![u.user_id]),
        U::UserStatus(u) => MetadataChange::Peers(vec![u.user_id]),
        U::User(_) | U::Channel(_) | U::ContactsReset => MetadataChange::All,
        _ => MetadataChange::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn one_inaccessible_peer_cannot_block_other_dialogs_and_recovery_is_bounded() {
        use grammers_client::{InvocationError, sender::RpcError};
        let peers = (1..=4)
            .map(|id| {
                (
                    id,
                    tl::types::InputDialogPeer {
                        peer: tl::types::InputPeerUser {
                            user_id: id,
                            access_hash: 0,
                        }
                        .into(),
                    }
                    .into(),
                )
            })
            .collect();
        let mut calls = 0;
        let (_,completed)=dialog_batches(peers,|peers| {
            calls+=1;
            let bad=peers.iter().any(|peer|matches!(peer,tl::enums::InputDialogPeer::Peer(p) if matches!(&p.peer,tl::enums::InputPeer::User(u) if u.user_id==2)));
            std::future::ready(if bad {Err(InvocationError::Rpc(RpcError {code:400,name:"PEER_ID_INVALID".into(),value:None,caused_by:None}))} else {Ok(tl::types::messages::PeerDialogs {dialogs:vec![],messages:vec![],chats:vec![],users:vec![],state:tl::types::updates::State {pts:0,qts:0,date:0,seq:0,unread_count:0}.into()}.into())})
        }).await.unwrap();
        assert!(calls <= 8);
        for id in 1..=4 {
            assert!(completed.contains(&id));
        }
        let error = dialog_batches(
            vec![(
                1,
                tl::types::InputDialogPeer {
                    peer: tl::enums::InputPeer::PeerSelf,
                }
                .into(),
            )],
            |_| {
                std::future::ready(Err(InvocationError::Rpc(RpcError {
                    code: 420,
                    name: "FLOOD_WAIT".into(),
                    value: Some(40),
                    caused_by: None,
                })))
            },
        )
        .await;
        assert!(
            error.is_err(),
            "transport and rate errors must propagate to backoff, not be discarded"
        );
    }

    #[test]
    fn recipient_read_updates_refresh_outbox_checkmarks_in_users_and_channels() {
        for (update, expected) in [
            (
                tl::enums::Update::ReadHistoryOutbox(tl::types::UpdateReadHistoryOutbox {
                    peer: tl::types::PeerUser { user_id: 42 }.into(),
                    max_id: 99,
                    pts: 5,
                    pts_count: 1,
                }),
                42,
            ),
            (
                tl::enums::Update::ReadChannelOutbox(tl::types::UpdateReadChannelOutbox {
                    channel_id: 42,
                    max_id: 99,
                }),
                -1_000_000_000_042,
            ),
        ] {
            assert_eq!(
                metadata_change(&update),
                MetadataChange::Peers(vec![expected])
            );
        }
    }

    #[test]
    fn explicit_peers_override_flags_but_exclusion_wins() {
        let dialog = Dialog {
            id: 8,
            muted: true,
            archived: true,
            ..Default::default()
        };
        let mut folder = ChatFolder {
            include: vec![8],
            exclude_muted: true,
            exclude_read: true,
            exclude_archived: true,
            ..Default::default()
        };
        assert!(folder.contains(&dialog));
        folder.include.clear();
        folder.pinned.push(8);
        assert!(folder.contains(&dialog));
        folder.exclude.push(8);
        assert!(!folder.contains(&dialog));
    }

    #[test]
    fn unread_mentions_and_muted_archived_exception_follow_telegram() {
        let mut dialog = Dialog {
            kind: DialogKind::Group,
            muted: true,
            mentions: 1,
            ..Default::default()
        };
        let folder = ChatFolder {
            groups: true,
            exclude_read: true,
            exclude_muted: true,
            ..Default::default()
        };
        assert!(folder.contains(&dialog));
        dialog.archived = true;
        assert!(!folder.contains(&dialog));
        dialog.muted = false;
        assert!(folder.contains(&dialog));
        dialog.mentions = 0;
        dialog.unread_mark = true;
        assert!(folder.contains(&dialog));
        dialog.unread_mark = false;
        assert!(!folder.contains(&dialog));
    }

    #[test]
    fn categories_keep_bots_separate_and_communities_explicit() {
        let folder = ChatFolder {
            contacts: true,
            non_contacts: true,
            groups: true,
            broadcasts: true,
            ..Default::default()
        };
        for kind in [DialogKind::User, DialogKind::Group, DialogKind::Channel] {
            assert!(folder.contains(&Dialog {
                kind,
                ..Default::default()
            }));
        }
        for kind in [DialogKind::Bot, DialogKind::Community] {
            assert!(!folder.contains(&Dialog {
                kind,
                ..Default::default()
            }));
        }
    }

    #[test]
    fn archive_is_separate_and_custom_folder_pin_order_is_independent() {
        let dialogs = vec![
            Dialog {
                id: 1,
                date: 50,
                pinned: true,
                pin_order: 0,
                ..Default::default()
            },
            Dialog {
                id: 2,
                date: 100,
                ..Default::default()
            },
            Dialog {
                id: 3,
                date: 200,
                archived: true,
                ..Default::default()
            },
        ];
        let folders = [ChatFolder {
            id: 7,
            title: "Folder".into(),
            include: vec![1, 2, 3],
            pinned: vec![3, 2],
            ..Default::default()
        }];
        let ids = |scope| {
            sorted_dialogs(&dialogs, scope, &folders)
                .into_iter()
                .map(|d| d.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(Scope::All), vec![1, 2]);
        assert_eq!(ids(Scope::Archive), vec![3]);
        assert_eq!(ids(Scope::Custom(7)), vec![3, 2, 1]);
        assert!(ids(Scope::Custom(999)).is_empty());
    }

    #[test]
    fn peer_identifiers_keep_user_chat_channel_and_self_distinct() {
        let inputs = vec![
            tl::types::InputPeerUser {
                user_id: 42,
                access_hash: 1,
            }
            .into(),
            tl::types::InputPeerChat { chat_id: 42 }.into(),
            tl::types::InputPeerChannel {
                channel_id: 42,
                access_hash: 2,
            }
            .into(),
            tl::enums::InputPeer::PeerSelf,
            tl::enums::InputPeer::Empty,
        ];
        assert_eq!(input_ids(&inputs, 99), [42, -42, -1_000_000_000_042, 99]);
        assert_eq!(input_id(&tl::enums::InputPeer::PeerSelf, 0), None);
    }

    #[test]
    fn folder_edits_preserve_unloaded_peers_and_title_entities() {
        let initial = ChatFolder {
            id: 2,
            title: "Папка".into(),
            groups: true,
            ..Default::default()
        };
        let tl::enums::DialogFilter::Filter(mut raw) = initial.to_raw(&HashMap::new()).unwrap()
        else {
            panic!()
        };
        raw.color = Some(6);
        raw.title_noanimate = true;
        raw.title = tl::types::TextWithEntities {
            text: "Папка".into(),
            entities: vec![
                tl::types::MessageEntityBold {
                    offset: 0,
                    length: 5,
                }
                .into(),
            ],
        }
        .into();
        raw.include_peers = vec![
            tl::types::InputPeerUser {
                user_id: 123,
                access_hash: 456,
            }
            .into(),
        ];
        let mut folder = ChatFolder::from_raw(raw.clone().into(), 99).unwrap();
        folder.exclude_read = true;
        let tl::enums::DialogFilter::Filter(saved) = folder.to_raw(&HashMap::new()).unwrap() else {
            panic!()
        };
        assert_eq!(saved.color, raw.color);
        assert_eq!(saved.title, raw.title);
        assert_eq!(saved.title_noanimate, raw.title_noanimate);
        assert_eq!(saved.include_peers, raw.include_peers);
        assert!(saved.exclude_read);
        folder.title = "Другая".into();
        let tl::enums::DialogFilter::Filter(renamed) = folder.to_raw(&HashMap::new()).unwrap()
        else {
            panic!()
        };
        let tl::enums::TextWithEntities::Entities(title) = renamed.title;
        assert_eq!(title.text, "Другая");
        assert!(title.entities.is_empty());
        folder.include.push(1000);
        assert!(folder.to_raw(&HashMap::new()).is_err());
    }

    #[test]
    fn shared_folders_are_readable_but_edits_and_invalid_folders_rejected() {
        let shared = tl::types::DialogFilterChatlist {
            has_my_invites: true,
            title_noanimate: false,
            id: 3,
            title: tl::types::TextWithEntities {
                text: "Общая".into(),
                entities: vec![],
            }
            .into(),
            emoticon: None,
            color: Some(1),
            pinned_peers: vec![],
            include_peers: vec![tl::types::InputPeerChat { chat_id: 42 }.into()],
        };
        let folder = ChatFolder::from_raw(shared.into(), 99).unwrap();
        assert!(!folder.editable());
        assert!(folder.contains(&Dialog {
            id: -42,
            archived: true,
            ..Default::default()
        }));
        assert!(folder.to_raw(&HashMap::new()).is_err());
        for folder in [
            ChatFolder {
                id: 2,
                title: "Пустая".into(),
                ..Default::default()
            },
            ChatFolder {
                id: 2,
                title: "Слишком длинная папка".into(),
                groups: true,
                ..Default::default()
            },
            ChatFolder {
                id: 0,
                title: "Все".into(),
                groups: true,
                ..Default::default()
            },
        ] {
            assert!(folder.to_raw(&HashMap::new()).is_err());
        }
    }

    #[test]
    fn metadata_refresh_uses_scoped_ids_for_archive_and_unread() {
        let update = tl::enums::Update::FolderPeers(tl::types::UpdateFolderPeers {
            folder_peers: vec![
                tl::types::FolderPeer {
                    peer: tl::types::PeerUser { user_id: 42 }.into(),
                    folder_id: 1,
                }
                .into(),
                tl::types::FolderPeer {
                    peer: tl::types::PeerChannel { channel_id: 42 }.into(),
                    folder_id: 0,
                }
                .into(),
            ],
            pts: 1,
            pts_count: 1,
        });
        assert_eq!(
            metadata_change(&update),
            MetadataChange::Archive(vec![(42, true), (-1_000_000_000_042, false)])
        );
        assert_eq!(
            metadata_change(&tl::enums::Update::DialogFilters),
            MetadataChange::Folders
        );
        let update = tl::enums::Update::ReadChannelInbox(tl::types::UpdateReadChannelInbox {
            folder_id: Some(1),
            channel_id: 42,
            max_id: 99,
            still_unread_count: 0,
            pts: 2,
        });
        assert_eq!(
            metadata_change(&update),
            MetadataChange::Peers(vec![-1_000_000_000_042])
        );
    }

    fn raw_dialog() -> tl::types::Dialog {
        tl::types::Dialog {
            pinned: true,
            unread_mark: true,
            view_forum_as_messages: false,
            peer: tl::types::PeerUser { user_id: 42 }.into(),
            top_message: 3,
            read_inbox_max_id: 1,
            read_outbox_max_id: 0,
            unread_count: -1,
            unread_mentions_count: 2,
            unread_reactions_count: 0,
            unread_poll_votes_count: 0,
            notify_settings: tl::types::PeerNotifySettings {
                show_previews: None,
                silent: None,
                mute_until: None,
                ios_sound: None,
                android_sound: None,
                other_sound: None,
                stories_muted: None,
                stories_hide_sender: None,
                stories_ios_sound: None,
                stories_android_sound: None,
                stories_other_sound: None,
            }
            .into(),
            pts: None,
            draft: None,
            folder_id: Some(1),
            ttl_period: None,
        }
    }

    #[test]
    fn pinned_main_chats_in_archive_response_keep_their_server_folder() {
        let mut raw = raw_dialog();
        raw.folder_id = Some(0);
        let mut dialog = Dialog {
            id: 42,
            pinned: true,
            ..Default::default()
        };
        dialog.apply_list_folder(&raw.clone().into(), true, Some(0));
        assert!(
            !dialog.archived,
            "an archive page cannot override an explicit main folder"
        );
        assert_eq!(sorted_dialogs(&[dialog.clone()], Scope::All, &[]).len(), 1);
        assert!(sorted_dialogs(&[dialog.clone()], Scope::Archive, &[]).is_empty());
        raw.folder_id = Some(1);
        dialog.apply_list_folder(&raw.clone().into(), false, Some(0));
        assert!(
            dialog.archived,
            "explicit archive membership wins over a main page"
        );
        raw.folder_id = None;
        dialog.apply_list_folder(&raw.clone().into(), true, Some(0));
        assert!(dialog.archived);
        dialog.apply_list_folder(&raw.into(), false, Some(0));
        assert!(!dialog.archived);
    }

    #[test]
    fn unscoped_pinned_rows_cannot_move_a_main_chat_to_archive() {
        let mut raw = raw_dialog();
        raw.folder_id = None; // Telegram normally omits folder_id for the main list.
        let mut dialog = Dialog::default();
        assert!(!dialog.apply_list_folder(&raw.clone().into(), true, None));
        assert!(!dialog.archived);
        assert!(dialog.apply_list_folder(&raw.clone().into(), false, Some(2)));
        assert!(!dialog.archived && dialog.pinned);
        assert_eq!(dialog.pin_order, 2);
        assert!(dialog.apply_list_folder(&raw.clone().into(), true, Some(0)));
        assert!(dialog.archived);
        raw.pinned = false;
        assert!(dialog.apply_list_folder(&raw.into(), false, None));
        assert!(!dialog.archived);
    }

    #[test]
    fn read_ack_clears_only_the_acknowledged_top_and_never_a_newer_unread() {
        let mut dialog = Dialog {
            top_message: 10,
            unread: 3,
            unread_mark: true,
            ..Default::default()
        };
        dialog.read_ack(9);
        assert_eq!(dialog.unread, 3);
        assert_eq!(dialog.read_inbox_max, 9);
        assert!(!dialog.unread_mark);
        dialog.read_ack(10);
        assert_eq!(dialog.unread, 0);
        dialog.top_message = 12;
        dialog.unread = 2;
        dialog.read_ack(10);
        assert_eq!(dialog.unread, 2);
        dialog.read_ack(12);
        assert_eq!(dialog.unread, 0);
    }

    #[test]
    fn mute_inheritance_expiry_and_archive_are_authoritative() {
        let mut raw = raw_dialog();
        let defaults = NotifyDefaults {
            users: 200,
            ..Default::default()
        };
        let mut dialog = Dialog::default();
        assert!(dialog.apply_raw(&raw.clone().into(), 100, &defaults));
        assert!(dialog.archived && dialog.muted && dialog.pinned && dialog.unread_mark);
        assert_eq!((dialog.unread, dialog.mentions), (0, 2));
        let tl::enums::PeerNotifySettings::Settings(settings) = &mut raw.notify_settings;
        settings.mute_until = Some(100);
        raw.folder_id = None;
        dialog.apply_raw(&raw.clone().into(), 100, &defaults);
        assert!(!dialog.muted && dialog.archived);
        raw.folder_id = Some(0);
        dialog.apply_raw(&raw.into(), 100, &defaults);
        assert!(!dialog.archived);
    }
}
