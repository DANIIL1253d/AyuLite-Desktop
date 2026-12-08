use crate::{
    archive::{Archive, Result},
    folders::{self, ChatFolder, NotifyDefaults},
    model::{MESSAGE_WINDOW, Message, MessagePresentation, older_cursor},
    network::connection_proxy,
    policy::{ReadRequest, Settings, presence_request, read_request},
    qr::LoginQr,
    session::ProtectedSession,
};
use eframe::egui;
use grammers_client::{
    Client, SenderPool, SignInError,
    client::{DialogIter, LoginToken, PasswordToken, QrLogin, UpdateStream},
    message::Message as TelegramMessage,
    sender::{ConnectionParams, UpdatesConfiguration},
    update::Update,
};
use grammers_session::types::{PeerKind, PeerRef};
use grammers_session::{
    Session,
    types::{UpdateState, UpdatesState},
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    thread,
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, watch};
use zeroize::Zeroizing;

// Public development credentials from the upstream build documentation.
// shortcut: private prototype identity; use a dedicated Telegram API ID before public releases.
const API_ID: i32 = 2040;
const API_HASH: &str = "b18441a1ff607e10a989891a5462e627";

#[derive(Clone, Copy)]
struct Control {
    settings: Settings,
    generation: u64,
}

enum ConnectionAttempt {
    Authorized(bool),
    Failed(grammers_client::InvocationError),
    TimedOut,
    Changed(Control),
    Stopped,
}

async fn connection_attempt<F>(
    attempt: F,
    control: &mut watch::Receiver<Control>,
    timeout: Duration,
) -> ConnectionAttempt
where
    F: std::future::Future<Output = std::result::Result<bool, grammers_client::InvocationError>>,
{
    tokio::select! {
        result = tokio::time::timeout(timeout, attempt) => match result {
            Ok(Ok(value)) => ConnectionAttempt::Authorized(value),
            Ok(Err(error)) => ConnectionAttempt::Failed(error),
            Err(_) => ConnectionAttempt::TimedOut,
        },
        changed = control.changed() => if changed.is_ok() {
            ConnectionAttempt::Changed(*control.borrow_and_update())
        } else { ConnectionAttempt::Stopped },
    }
}

async fn wait_for_reconnect(configuration: &mut watch::Receiver<Control>, original: Control) {
    while configuration.changed().await.is_ok() {
        let next = *configuration.borrow_and_update();
        if next.generation != original.generation
            || next.settings.connection != original.settings.connection
        {
            return;
        }
    }
}

fn retry_delay(error: &grammers_client::InvocationError) -> Option<Duration> {
    match error {
        grammers_client::InvocationError::Io(_) => Some(Duration::from_secs(3)),
        grammers_client::InvocationError::Rpc(e) if e.code >= 500 => Some(Duration::from_secs(3)),
        grammers_client::InvocationError::Rpc(e) if e.code == 420 => {
            Some(Duration::from_secs(u64::from(e.value.unwrap_or(3).max(1))))
        }
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Connecting,
    Phone,
    Code,
    Password,
    Ready,
}

pub use crate::folders::Dialog;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaOrigin {
    Message {
        chat: i64,
        id: i32,
    },
    Catalog {
        kind: crate::media::CatalogKind,
        id: i64,
    },
}

pub enum Command {
    Search {
        chat: i64,
        query: String,
        before: Option<i32>,
        token: u64,
    },
    CancelSearch,
    Locate {
        chat: i64,
        id: i32,
        request: u64,
        local: bool,
    },
    Profile {
        chat: i64,
        token: u64,
    },
    Shared {
        chat: i64,
        kind: crate::profile_info::SharedKind,
        before: Option<i32>,
        token: u64,
    },
    MediaImage {
        origin: MediaOrigin,
        token: u64,
        full: bool,
    },
    MediaCatalog(crate::media::CatalogKind),
    StickerSets,
    SendMedia {
        chat: i64,
        origin: MediaOrigin,
        reply_to: Option<i32>,
    },
    PlayMedia {
        origin: MediaOrigin,
        token: u64,
        path: PathBuf,
    },
    Avatar {
        chat: i64,
        photo: i64,
    },
    Phone(Zeroizing<String>),
    Code(Zeroizing<String>),
    Password(Zeroizing<String>),
    Qr {
        generation: u64,
    },
    Archive {
        chat: i64,
        archived: bool,
    },
    SaveFolder(Box<ChatFolder>),
    DeleteFolder(i32),
    RefreshFolders,
    Dialogs,
    Open {
        chat: i64,
        request: u64,
        before: Option<i32>,
    },
    Send {
        chat: i64,
        nonce: u64,
        text: String,
        reply_to: Option<i32>,
    },
    Forward {
        source: i64,
        id: i32,
        destination: i64,
        nonce: u64,
    },
    ReadVisible {
        chat: i64,
        max_id: i32,
    },
    Edits {
        chat: i64,
        id: i32,
    },
}

pub enum Event {
    Deleted {
        channel: Option<i64>,
        ids: Vec<i32>,
        keep: bool,
    },
    Search {
        chat: i64,
        token: u64,
        result: std::result::Result<crate::search::Page, String>,
    },
    Located {
        chat: i64,
        id: i32,
        request: u64,
        result: std::result::Result<crate::search::Location, String>,
    },
    Profile {
        chat: i64,
        token: u64,
        result: std::result::Result<Box<crate::profile_info::Info>, String>,
    },
    Shared {
        chat: i64,
        token: u64,
        items: std::result::Result<Vec<(Message, Option<crate::media::MediaItem>)>, String>,
        next_before: Option<i32>,
    },
    ChatSync(Option<String>),
    Forwarded {
        nonce: u64,
    },
    MediaSent {
        chat: i64,
        reply_to: Option<i32>,
    },
    MessageMedia {
        chat: i64,
        request: u64,
        items: Vec<(i32, crate::media::MediaItem)>,
    },
    MediaImage {
        item: crate::media::MediaItem,
        token: u64,
        full: bool,
        image: Option<crate::media::DecodedImage>,
    },
    MediaCatalog {
        kind: crate::media::CatalogKind,
        result: std::result::Result<Vec<crate::media::MediaItem>, String>,
    },
    StickerSets(std::result::Result<Vec<crate::media::StickerSetInfo>, String>),
    Playback {
        token: u64,
        result: std::result::Result<PathBuf, String>,
    },
    Avatar {
        chat: i64,
        photo: i64,
        bytes: Option<Vec<u8>>,
    },
    Stage(Stage),
    Status(String),
    Finished,
    Dialogs {
        items: Vec<Dialog>,
        archived: bool,
        done: bool,
    },
    DialogMetadata(Vec<Dialog>),
    Folders(Vec<ChatFolder>),
    FolderSaved(Box<ChatFolder>),
    FolderDeleted(i32),
    Qr(LoginQr),
    QrPassword {
        generation: u64,
    },
    QrCheck {
        generation: u64,
    },
    QrError {
        generation: u64,
    },
    History {
        chat: i64,
        request: u64,
        messages: Vec<Message>,
        next_before: Option<i32>,
    },
    Sent {
        chat: i64,
        nonce: u64,
        success: bool,
    },
    Edits {
        chat: i64,
        id: i32,
        versions: Vec<String>,
    },
    Fatal(String),
    Network {
        route: String,
        error: Option<String>,
    },
}

pub struct Backend {
    pub commands: mpsc::Sender<Command>,
    pub events: mpsc::Receiver<Event>,
    stop: watch::Sender<bool>,
    control: watch::Sender<Control>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Backend {
    pub fn start(
        profile: PathBuf,
        settings: Settings,
        context: egui::Context,
    ) -> std::io::Result<Self> {
        let (commands, receiver) = mpsc::channel(16);
        let (sender, events) = mpsc::channel(32);
        let (stop, shutdown) = watch::channel(false);
        let (control, configuration) = watch::channel(Control {
            settings,
            generation: 0,
        });
        let thread = thread::Builder::new()
            .name("ayulite-network".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                match runtime {
                    Ok(runtime) => runtime.block_on(async {
                        let mut events = Events { sender, context };
                        if let Err(error) =
                            run(profile, receiver, shutdown, configuration, &mut events).await
                        {
                            events
                                .send(Event::Fatal(format!("Ошибка клиента: {error}")))
                                .await;
                        }
                    }),
                    Err(_) => {
                        let _ = sender
                            .try_send(Event::Fatal("Не удалось запустить сетевой поток".into()));
                        context.request_repaint();
                    }
                }
            })?;
        Ok(Self {
            commands,
            events,
            stop,
            control,
            thread: Some(thread),
        })
    }

    pub fn configure(&self, settings: Settings) -> bool {
        if self.control.is_closed() {
            return false;
        }
        self.control.send_if_modified(|control| {
            if control.settings == settings {
                return false;
            }
            control.settings = settings;
            true
        });
        true
    }

    pub fn reconnect(&self) {
        self.control
            .send_modify(|control| control.generation = control.generation.wrapping_add(1));
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        // Closing the receiver unblocks a worker that was waiting to report an event.
        self.events.close();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Events {
    sender: mpsc::Sender<Event>,
    context: egui::Context,
}
impl Events {
    async fn send(&mut self, event: Event) {
        self.context.request_repaint();
        let _ = self.sender.send(event).await;
        self.context.request_repaint();
    }
}

async fn run(
    profile: PathBuf,
    mut commands: mpsc::Receiver<Command>,
    mut shutdown: watch::Receiver<bool>,
    mut configuration: watch::Receiver<Control>,
    events: &mut Events,
) -> Result<()> {
    loop {
        if *shutdown.borrow() {
            return Ok(());
        }
        let control = *configuration.borrow_and_update();
        events.send(Event::Stage(Stage::Connecting)).await;
        let proxy = match connection_proxy(control.settings.connection) {
            Ok(proxy) => proxy,
            Err(error) => {
                events
                    .send(Event::Network {
                        route: "Прокси Windows".into(),
                        error: Some(error.to_string()),
                    })
                    .await;
                tokio::select! {
                    _ = shutdown.changed() => return Ok(()),
                    changed = configuration.changed() => if changed.is_err() { return Ok(()); },
                }
                continue;
            }
        };
        events
            .send(Event::Network {
                route: proxy.as_ref().map_or_else(
                    || "Прямое соединение".to_owned(),
                    |p| format!("Прокси Windows · {p}"),
                ),
                error: None,
            })
            .await;
        if !run_connection(
            &profile,
            control,
            proxy,
            &mut commands,
            &mut shutdown,
            &mut configuration,
            events,
        )
        .await?
        {
            return Ok(());
        }
    }
}

async fn run_connection(
    profile: &std::path::Path,
    control: Control,
    proxy: Option<String>,
    commands: &mut mpsc::Receiver<Command>,
    shutdown: &mut watch::Receiver<bool>,
    configuration: &mut watch::Receiver<Control>,
    events: &mut Events,
) -> Result<bool> {
    let session = Arc::new(ProtectedSession::open(&profile.join("account.session"))?);
    let archive = Archive::open(&profile.join("messages.sqlite"))?;
    restore_checkpoint(&archive, &session).await?;
    let SenderPool {
        runner,
        handle,
        updates,
    } = SenderPool::with_configuration(
        Arc::clone(&session),
        API_ID,
        ConnectionParams {
            device_model: "AyuLite Rust Desktop".into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            http_proxy: proxy,
            ..Default::default()
        },
    );
    let mut pool = tokio::spawn(runner.run());
    let client = Client::new(handle.clone());
    let (forward, updates_receiver) = mpsc::channel(32);
    let (login_signal, mut login_notifications) = watch::channel(0u64);
    let login_bridge = tokio::spawn(login_update_bridge(updates, forward, login_signal));
    let mut worker = Worker {
        session: Arc::clone(&session),
        client: client.clone(),
        archive,
        settings: control.settings,
        peers: HashMap::new(),
        dialogs: [None, None],
        dialog_cache: HashMap::new(),
        dialogs_done: [false, false],
        notify_defaults: NotifyDefaults::default(),
        folders_dirty: false,
        metadata_dirty: false,
        pins_dirty: true,
        dirty_peers: HashSet::new(),
        self_id: 0,
        view: None,
        located_ids: None,
        login: None,
        password: None,
        qr_generation: None,
        ready: false,
        bootstrap: false,
        last_acked: None,
        media_sources: HashMap::new(),
        shared_sources: HashMap::new(),
        shared_token: 0,
        unresolved_peers: HashSet::new(),
        media_catalogs: HashMap::new(),
        sticker_sets: Vec::new(),
    };
    let mut pump = None;
    let mut reconnect = configuration.clone();
    let result = tokio::select! {
        biased;
        _ = shutdown.changed() => Ok(false),
        _ = wait_for_reconnect(&mut reconnect, control) => Ok(true),
        result = worker.run(updates_receiver, commands, &mut pump, configuration, &mut login_notifications, events) => result,
    };
    if let Some(pump) = pump {
        pump.abort();
        let _ = pump.await;
    }
    login_bridge.abort();
    let _ = login_bridge.await;
    worker.archive.rollback_batch()?;
    if worker.ready {
        let _ = tokio::time::timeout(
            Duration::from_secs(1),
            client.invoke(&grammers_client::tl::functions::account::UpdateStatus { offline: true }),
        )
        .await;
    }
    handle.quit();
    if tokio::time::timeout(Duration::from_secs(2), &mut pool)
        .await
        .is_err()
    {
        pool.abort();
        let _ = pool.await;
    }
    session.flush()?;
    result
}

#[derive(Clone, Copy)]
struct View {
    chat: i64,
    request: u64,
    before: Option<i32>,
    next_before: Option<i32>,
}

async fn restore_checkpoint(archive: &Archive, session: &ProtectedSession) -> Result<()> {
    // Incidental DialogIter/session writes are never the authoritative archive cursor.
    session
        .set_update_state(UpdateState::All(archive.checkpoint()?.unwrap_or_default()))
        .await?;
    Ok(())
}

async fn login_update_bridge(
    mut source: mpsc::Receiver<grammers_session::updates::UpdatesLike>,
    sink: mpsc::Sender<grammers_session::updates::UpdatesLike>,
    signal: watch::Sender<u64>,
) {
    use grammers_client::tl::enums::{Update, Updates};
    use grammers_session::updates::UpdatesLike;
    while let Some(update) = source.recv().await {
        let login = match &update {
            UpdatesLike::Updates(Updates::UpdateShort(u)) => matches!(u.update, Update::LoginToken),
            UpdatesLike::Updates(Updates::Updates(u)) => {
                u.updates.iter().any(|u| matches!(u, Update::LoginToken))
            }
            UpdatesLike::Updates(Updates::Combined(u)) => {
                u.updates.iter().any(|u| matches!(u, Update::LoginToken))
            }
            _ => false,
        };
        if login {
            signal.send_modify(|value| *value = value.wrapping_add(1));
        }
        if sink.send(update).await.is_err() {
            return;
        }
    }
}

struct Batch {
    updates: Vec<Update>,
    state: UpdatesState,
    ack: oneshot::Sender<()>,
}

enum PumpEvent {
    Batch(Batch),
    Retry(Duration),
}

async fn update_pump(
    mut stream: UpdateStream,
    session: Arc<ProtectedSession>,
    sender: mpsc::Sender<Result<PumpEvent>>,
) {
    loop {
        let result: Result<_> = async {
            let updates = stream.next_batch().await?;
            stream.sync_update_state().await?;
            Ok((updates, session.updates_state().await?))
        }
        .await;
        match result {
            Ok((updates, state)) => {
                let (ack, wait) = oneshot::channel();
                if sender
                    .send(Ok(PumpEvent::Batch(Batch {
                        updates,
                        state,
                        ack,
                    })))
                    .await
                    .is_err()
                    || wait.await.is_err()
                {
                    return;
                }
            }
            Err(error) => {
                if let Some(delay) = error
                    .downcast_ref::<grammers_client::InvocationError>()
                    .and_then(retry_delay)
                {
                    if sender.send(Ok(PumpEvent::Retry(delay))).await.is_err() {
                        return;
                    }
                    tokio::time::sleep(delay).await;
                    continue;
                }
                let _ = sender.send(Err(error)).await;
                return;
            }
        }
    }
}

struct Worker {
    located_ids: Option<Vec<i32>>,
    unresolved_peers: HashSet<i64>,
    media_sources: HashMap<(i64, i32), crate::media::MediaSource>,
    shared_sources: HashMap<(i64, i32), crate::media::MediaSource>,
    shared_token: u64,
    media_catalogs: HashMap<crate::media::CatalogKind, Vec<crate::media::MediaSource>>,
    sticker_sets: Vec<crate::media::StickerSetInfo>,
    session: Arc<ProtectedSession>,
    client: Client,
    archive: Archive,
    settings: Settings,
    peers: HashMap<i64, PeerRef>,
    dialogs: [Option<DialogIter>; 2],
    dialog_cache: HashMap<i64, Dialog>,
    dialogs_done: [bool; 2],
    notify_defaults: NotifyDefaults,
    folders_dirty: bool,
    metadata_dirty: bool,
    pins_dirty: bool,
    dirty_peers: HashSet<i64>,
    self_id: i64,
    view: Option<View>,
    login: Option<LoginToken>,
    password: Option<PasswordToken>,
    qr_generation: Option<u64>,
    ready: bool,
    bootstrap: bool,
    last_acked: Option<(i64, u64)>,
}

enum MediaJob {
    Shared {
        chat: i64,
        token: u64,
        result: std::result::Result<Vec<TelegramMessage>, String>,
    },
    Event(Event),
    Catalog(
        crate::media::CatalogKind,
        std::result::Result<Vec<crate::media::MediaSource>, String>,
    ),
    Sets(std::result::Result<Vec<crate::media::StickerSetInfo>, String>),
}

impl Worker {
    fn media_source(&self, origin: MediaOrigin) -> Option<&crate::media::MediaSource> {
        match origin {
            MediaOrigin::Message { chat, id } => self
                .media_sources
                .get(&(chat, id))
                .or_else(|| self.shared_sources.get(&(chat, id))),
            MediaOrigin::Catalog { kind, id } => self
                .media_catalogs
                .get(&kind)?
                .iter()
                .find(|source| source.item().id == id),
        }
    }

    fn remember_media(&mut self, message: &TelegramMessage) {
        let Some(chat) = message.peer_id().bot_api_dialog_id() else {
            return;
        };
        if !self.view.is_some_and(|view| view.chat == chat) {
            return;
        }
        let key = (chat, message.id());
        self.media_sources.remove(&key);
        if let Some(source) = crate::media::from_message(message) {
            self.media_sources.insert(key, source);
        }
        while self.media_sources.len() > MESSAGE_WINDOW {
            let key = if self.view.is_some_and(|v| v.before.is_some()) {
                self.media_sources.keys().max_by_key(|(_, id)| *id).copied()
            } else {
                self.media_sources.keys().min_by_key(|(_, id)| *id).copied()
            };
            if let Some(key) = key {
                self.media_sources.remove(&key);
            }
        }
    }

    fn located_history(
        &mut self,
        chat: i64,
        id: i32,
        request: u64,
        messages: Vec<TelegramMessage>,
    ) -> Result<crate::search::Location> {
        let next_before = messages.iter().map(|m| m.id()).min().filter(|id| *id > 1);
        let mut items = Vec::new();
        let mut sources = HashMap::new();
        for message in messages.into_iter().take(crate::search::PAGE_SIZE + 1) {
            let record = message_record(&message)?;
            if record.chat_id != chat || record.id <= 0 {
                continue;
            }
            self.archive
                .record_snapshot(&record, self.settings.keep_edits)?;
            // Read back the protected record so a late snapshot cannot undo a deletion policy.
            let saved = self
                .archive
                .messages_before(chat, 1, record.id.checked_add(1))?
                .pop()
                .filter(|m| m.id == record.id);
            if let Some(saved) = saved {
                let source = (!saved.deleted)
                    .then(|| crate::media::from_message(&message))
                    .flatten();
                let media = source.as_ref().map(|source| source.item());
                if let Some(source) = source {
                    sources.insert((chat, record.id), source);
                }
                items.push((saved, media));
            }
        }
        if !items.iter().any(|(m, _)| m.id == id) {
            return Err("Сообщение недоступно с текущими настройками хранения".into());
        }
        self.located_ids = Some(items.iter().map(|(message, _)| message.id).collect());
        self.view = Some(View {
            chat,
            request,
            before: Some(id),
            next_before,
        });
        self.media_sources = sources;
        Ok(crate::search::Location { items, next_before })
    }

    fn history_messages(&self) -> Result<Vec<Message>> {
        let Some(view) = self.view else {
            return Ok(Vec::new());
        };
        if let Some(ids) = &self.located_ids {
            let mut messages = Vec::new();
            for id in ids.iter().take(MESSAGE_WINDOW) {
                if let Some(message) = self
                    .archive
                    .messages_before(view.chat, 1, id.checked_add(1))?
                    .pop()
                    .filter(|m| m.id == *id)
                {
                    messages.push(message);
                }
            }
            messages.sort_by_key(|m| m.id);
            Ok(messages)
        } else {
            self.archive
                .messages_before(view.chat, MESSAGE_WINDOW, view.before)
        }
    }

    fn locate_cached(
        &mut self,
        chat: i64,
        id: i32,
        request: u64,
    ) -> Result<Option<crate::search::Location>> {
        if !self.view.is_some_and(|view| view.chat == chat) {
            return Ok(None);
        }
        let messages = self.history_messages()?;
        if !messages.iter().any(|m| m.id == id) {
            return Ok(None);
        }
        let next_before = older_cursor(self.view.and_then(|view| view.next_before), &messages);
        self.located_ids = Some(messages.iter().map(|m| m.id).collect());
        self.view = Some(View {
            chat,
            request,
            before: Some(id),
            next_before,
        });
        let items = messages
            .into_iter()
            .map(|m| {
                let media = (!m.deleted)
                    .then(|| {
                        self.media_sources
                            .get(&(chat, m.id))
                            .map(|source| source.item())
                    })
                    .flatten();
                (m, media)
            })
            .collect();
        Ok(Some(crate::search::Location { items, next_before }))
    }

    async fn run(
        &mut self,
        updates: tokio::sync::mpsc::Receiver<grammers_session::updates::UpdatesLike>,
        commands: &mut mpsc::Receiver<Command>,
        pump: &mut Option<tokio::task::JoinHandle<()>>,
        configuration: &mut watch::Receiver<Control>,
        login_notifications: &mut watch::Receiver<u64>,
        events: &mut Events,
    ) -> Result<bool> {
        let session = Arc::clone(&self.session);
        loop {
            let delay = match connection_attempt(
                self.client.is_authorized(),
                configuration,
                Duration::from_secs(15),
            )
            .await
            {
                ConnectionAttempt::Authorized(authorized) => {
                    self.ready = authorized;
                    events
                        .send(Event::Stage(if authorized {
                            Stage::Ready
                        } else {
                            Stage::Phone
                        }))
                        .await;
                    break;
                }
                ConnectionAttempt::Changed(control) => {
                    self.settings = control.settings;
                    continue;
                }
                ConnectionAttempt::Stopped => return Ok(false),
                ConnectionAttempt::Failed(error) => {
                    let Some(delay) = retry_delay(&error) else {
                        return Err(error.into());
                    };
                    events
                        .send(Event::Network {
                            route: String::new(),
                            error: Some(format!(
                                "Соединение с Telegram прервано: {error}. Повтор через {} с",
                                delay.as_secs()
                            )),
                        })
                        .await;
                    delay
                }
                ConnectionAttempt::TimedOut => {
                    events.send(Event::Network { route: String::new(), error: Some("Telegram не ответил за 15 секунд. Проверь прокси или VPN; повтор через 3 с".into()) }).await;
                    Duration::from_secs(3)
                }
            };
            tokio::select! {
                // Recreate the transport and re-read Windows proxy settings after a failed attempt.
                _ = tokio::time::sleep(delay) => return Ok(true),
                changed = configuration.changed() => {
                    if changed.is_err() { return Ok(false); }
                    self.settings = configuration.borrow_and_update().settings;
                }
            }
        }
        if self.ready {
            self.prepare(events).await?;
        }
        let mut updates = Some(updates);
        let mut sync = tokio::time::interval(Duration::from_secs(5));
        let mut presence = tokio::time::interval(Duration::from_secs(60));
        let mut metadata = tokio::time::interval(Duration::from_secs(3));
        metadata.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut next_snapshot = tokio::time::Instant::now() + Duration::from_secs(120);
        let mut metadata_retry = tokio::time::Instant::now();
        let (sender, mut batches) = mpsc::channel(1);
        let mut avatars = tokio::task::JoinSet::new();
        let mut media_jobs = tokio::task::JoinSet::new();
        let mut search_jobs = tokio::task::JoinSet::new();
        let mut search_request = None;
        let mut location_jobs = tokio::task::JoinSet::new();
        let mut location_request = None;
        loop {
            if self.ready && pump.is_none() {
                if self.archive.checkpoint()?.is_none() {
                    let grammers_client::tl::enums::updates::State::State(state) = self
                        .client
                        .invoke(&grammers_client::tl::functions::updates::GetState {})
                        .await?;
                    let state = UpdatesState {
                        pts: state.pts,
                        qts: state.qts,
                        date: state.date,
                        seq: state.seq,
                        channels: Vec::new(),
                    };
                    session
                        .set_update_state(UpdateState::All(state.clone()))
                        .await?;
                    session.flush()?;
                    self.archive.begin_batch()?;
                    self.archive.commit_batch(&state)?;
                }
                let stream = self
                    .client
                    .stream_updates(
                        updates.take().ok_or("Update stream was already started")?,
                        UpdatesConfiguration { catch_up: true },
                    )
                    .await?;
                *pump = Some(tokio::spawn(update_pump(
                    stream,
                    Arc::clone(&session),
                    sender.clone(),
                )));
            }
            if self.bootstrap {
                self.bootstrap = false;
                let _ = tokio::time::timeout(Duration::from_secs(15), self.refresh_folders(events))
                    .await;
                self.notify_defaults = tokio::time::timeout(
                    Duration::from_secs(10),
                    folders::fetch_notify_defaults(&self.client),
                )
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_default();
                let _ = self.refresh_pins(events).await;
                match tokio::time::timeout(Duration::from_secs(20), self.dialog_page(events)).await
                {
                    Ok(Ok(())) => {}
                    _ => {
                        events
                            .send(Event::Status(
                                "Не удалось загрузить список. Нажми «Загрузить ещё» для повтора"
                                    .into(),
                            ))
                            .await
                    }
                }
            }
            tokio::select! {
                changed = configuration.changed() => {
                    if changed.is_err() { return Ok(false); }
                    self.settings = configuration.borrow_and_update().settings;
                    if self.ready {
                        let _ = tokio::time::timeout(Duration::from_secs(10), self.client.invoke(&presence_request(self.settings))).await;
                    }
                }
                changed = login_notifications.changed(), if !self.ready => {
                    if changed.is_err() { return Ok(false); }
                    if let Some(generation) = self.qr_generation { events.send(Event::QrCheck {generation}).await; }
                }
                command = commands.recv() => {
                    let Some(command) = command else { return Ok(false); };
                    if matches!(&command, Command::CancelSearch) {
                        search_jobs.abort_all();
                        search_request = None;
                        continue;
                    }
                    if let Command::Search { chat, query, before, token } = &command {
                        search_jobs.abort_all();
                        let (chat, query, before, token) = (*chat, query.clone(), *before, *token);
                        search_request = Some((chat, token));
                        if let Some(peer) = self.peers.get(&chat).copied().filter(|_| self.ready) {
                            let client = self.client.clone();
                            search_jobs.spawn(async move {
                                let result = tokio::time::timeout(Duration::from_secs(20), crate::search::fetch(&client, peer, chat, &query, before))
                                    .await.map_err(|_| "Поиск не завершился вовремя. Повтори запрос".to_owned())
                                    .and_then(|r| r.map_err(|e| e.to_string()));
                                (chat, token, result)
                            });
                        } else { events.send(Event::Search { chat, token, result: Err("Диалог ещё не загружен или нет соединения".into()) }).await; }
                        continue;
                    }
                    if matches!(&command, Command::Open { .. }) {
                        location_jobs.abort_all();
                        location_request = None;
                    }
                    if let Command::Locate { chat, id, request, local } = &command {
                        location_jobs.abort_all();
                        let (chat, id, request) = (*chat, *id, *request);
                        location_request = Some((chat, request));
                        if *local {
                            match self.locate_cached(chat, id, request) {
                                Ok(Some(location)) => { events.send(Event::Located { chat, id, request, result: Ok(location) }).await; continue; }
                                Err(error) => { events.send(Event::Located { chat, id, request, result: Err(error.to_string()) }).await; continue; }
                                Ok(None) => {}
                            }
                        }
                        if let Some(peer) = self.peers.get(&chat).copied().filter(|_| self.ready) {
                            let client = self.client.clone();
                            location_jobs.spawn(async move {
                                let result = tokio::time::timeout(Duration::from_secs(20), crate::search::locate(&client, peer, id))
                                    .await.map_err(|_| "Сообщение не загрузилось вовремя. Повтори переход".to_owned())
                                    .and_then(|r| r.map_err(|e| e.to_string()));
                                (chat, id, request, result)
                            });
                        } else { events.send(Event::Located { chat, id, request, result: Err("Диалог ещё не загружен или нет соединения".into()) }).await; }
                        continue;
                    }
                    if let Command::Profile {chat,token} = &command {
                        let (chat,token)=(*chat,*token);
                        if let Some(peer)=self.peers.get(&chat).copied().filter(|_|self.ready && media_jobs.len()<2) {
                            let client=self.client.clone();
                            media_jobs.spawn(async move {
                                let result=tokio::time::timeout(Duration::from_secs(20),crate::profile_info::fetch(&client,peer)).await
                                    .map_err(|_|"Telegram не ответил вовремя. Обнови профиль".to_owned()).and_then(|r|r.map(Box::new).map_err(|e|e.to_string()));
                                MediaJob::Event(Event::Profile {chat,token,result})
                            });
                        } else {events.send(Event::Profile {chat,token,result:Err("Дождись завершения загрузки и обнови профиль".into())}).await;}
                        continue;
                    }
                    if let Command::Shared {chat,kind,before,token} = &command {
                        let (chat,kind,before,token)=(*chat,*kind,*before,*token);
                        self.shared_token=token;
                        if before.is_none() {self.shared_sources.clear();}
                        if let Some(peer)=self.peers.get(&chat).copied().filter(|_|self.ready && media_jobs.len()<2) {
                            let client=self.client.clone();
                            media_jobs.spawn(async move {
                                let result=tokio::time::timeout(Duration::from_secs(20),async {
                                    let mut iter=client.search_messages(peer).filter(kind.filter()).offset_id(before.unwrap_or(0)).limit(50);
                                    let mut messages=Vec::new();
                                    while let Some(message)=iter.next().await? {messages.push(message);}
                                    Ok::<_,grammers_client::InvocationError>(messages)
                                }).await.map_err(|_|"Медиа не загрузились вовремя".to_owned()).and_then(|r|r.map_err(|e|e.to_string()));
                                MediaJob::Shared {chat,token,result}
                            });
                        } else {events.send(Event::Shared {chat,token,items:Err("Дождись завершения загрузки и повтори".into()),next_before:None}).await;}
                        continue;
                    }
                    if let Command::MediaCatalog(kind) = &command {
                        let kind=*kind;
                        if self.ready && media_jobs.len()<2 {
                            let access = match kind {
                                crate::media::CatalogKind::StickerSet(id) => self.sticker_sets.iter().find(|s|s.id==id).map(|s|s.access_hash),
                                _=>None,
                            };
                            let client=self.client.clone();
                            media_jobs.spawn(async move {MediaJob::Catalog(kind,crate::media::load_catalog(&client,kind,access).await)});
                        } else {events.send(Event::MediaCatalog {kind,result:Err("Дождись завершения загрузки и повтори".into())}).await;}
                        continue;
                    }
                    if matches!(&command,Command::StickerSets) {
                        if self.ready && media_jobs.len()<2 {
                            let client=self.client.clone();
                            media_jobs.spawn(async move {MediaJob::Sets(crate::media::load_sticker_sets(&client).await)});
                        } else {events.send(Event::StickerSets(Err("Дождись завершения загрузки и повтори".into()))).await;}
                        continue;
                    }
                    if let Command::MediaImage { origin, token, full } = &command {
                        if let Some(source) = self.media_source(*origin).cloned() {
                            let (token,full) = (*token,*full);
                            let item = source.item();
                            if self.ready && media_jobs.len() < 2 {
                                let client = self.client.clone();
                                media_jobs.spawn(async move {
                                    let image = if full { crate::media::download_image(&client,&source).await }
                                        else { crate::media::download_thumbnail(&client,&source).await }.ok();
                                    MediaJob::Event(Event::MediaImage {item,token,full,image})
                                });
                            } else { events.send(Event::MediaImage {item,token,full,image:None}).await; }
                        }
                        continue;
                    }
                    if let Command::PlayMedia { origin, token, path } = &command {
                        let (token,path) = (*token,path.clone());
                        if let Some(source) = self.media_source(*origin).cloned().filter(|_| self.ready && media_jobs.len()<2) {
                            let client = self.client.clone();
                            media_jobs.spawn(async move {
                                let result = crate::media::download_file(&client,&source,&path).await.map(|()| path);
                                MediaJob::Event(Event::Playback {token,result})
                            });
                        } else { events.send(Event::Playback {token,result:Err("Дождись завершения загрузки и повтори".into())}).await; }
                        continue;
                    }
                    if let Command::Avatar {chat,photo}=command {
                        if self.ready && avatars.len()<crate::avatars::PARALLEL
                            && self.dialog_cache.get(&chat).is_some_and(|d| d.photo_id==Some(photo))
                            && let Some(peer)=self.peers.get(&chat).copied() {
                            let client=self.client.clone();
                            avatars.spawn(async move { (chat,photo,crate::avatars::download(client,peer,photo).await) });
                        } else { events.send(Event::Avatar {chat,photo,bytes:None}).await; }
                        continue;
                    }
                    let qr = match &command { Command::Qr { generation } => Some(*generation), _ => None };
                    let background_read = matches!(&command, Command::ReadVisible {..});
                    let sent = match &command { Command::Send {chat,nonce,..} => Some((*chat,*nonce)), _ => None };
                    let media_send=matches!(&command,Command::SendMedia {..}|Command::Forward {..});
                    let result = tokio::time::timeout(Duration::from_secs(30), self.command(command, events, configuration)).await;
                    if let Some(generation) = qr.filter(|_| !matches!(&result, Ok(Ok(())))) {
                        events.send(Event::QrError { generation }).await;
                    } else { match result {
                        Ok(Err(error)) => events.send(Event::Status(format!("Не удалось выполнить действие: {error}"))).await,
                        Err(_) => events.send(Event::Status(if sent.is_some() || media_send { "Ответ на отправку не получен. Проверь диалог перед повторной отправкой" } else { "Telegram не ответил вовремя. Действие можно повторить" }.into())).await,
                        _ => {}
                    }}
                    if let Some((chat,nonce)) = sent && self.last_acked != Some((chat,nonce)) { events.send(Event::Sent {chat,nonce,success:false}).await; }
                    if !background_read { events.send(Event::Finished).await; }
                }
                search = search_jobs.join_next(), if !search_jobs.is_empty() => {
                    if let Some(Ok((chat, token, result))) = search
                        && search_request == Some((chat, token)) {
                        search_request = None;
                        let result = result.and_then(|mut page| {
                            let mut items = Vec::new();
                            for message in page.items {
                                if !self.archive.is_deleted(message.channel_id, message.id).map_err(|e| e.to_string())? { items.push(message); }
                            }
                            page.items = items;
                            Ok(page)
                        });
                        events.send(Event::Search { chat, token, result }).await;
                    }
                }
                location = location_jobs.join_next(), if !location_jobs.is_empty() => {
                    if let Some(Ok((chat, id, request, result))) = location
                        && location_request == Some((chat, request)) {
                        location_request = None;
                        let result = result.and_then(|messages| self.located_history(chat, id, request, messages).map_err(|e| e.to_string()));
                        events.send(Event::Located { chat, id, request, result }).await;
                    }
                }
                avatar=avatars.join_next(), if !avatars.is_empty()=> {
                    if let Some(Ok((chat,photo,bytes)))=avatar { events.send(Event::Avatar {chat,photo,bytes}).await; }
                }
                media = media_jobs.join_next(), if !media_jobs.is_empty() => {
                    if let Some(Ok(result)) = media {
                        match result {
                            MediaJob::Event(event)=>events.send(event).await,
                            MediaJob::Shared {chat,token,result}=> {
                                if token!=self.shared_token {continue;}
                                let mut next_before=None;
                                let items=result.and_then(|messages| {
                                    if messages.len()==50 {next_before=messages.iter().map(|m|m.id()).min();}
                                    let mut items=Vec::new();
                                    for message in messages {
                                        let record = message_record(&message).map_err(|e| e.to_string())?;
                                        if self.archive.is_deleted(record.channel_id, record.id).map_err(|e| e.to_string())? { continue; }
                                        let source=crate::media::from_message(&message);
                                        let item=source.as_ref().map(|s|s.item());
                                        if let Some(source)=source {self.shared_sources.insert((chat,message.id()),source);}
                                        items.push((record,item));
                                    }
                                    Ok(items)
                                });
                                while self.shared_sources.len()>150 {
                                    let Some(key)=self.shared_sources.keys().max_by_key(|(_,id)|*id).copied() else {break;};
                                    self.shared_sources.remove(&key);
                                }
                                events.send(Event::Shared {chat,token,items,next_before}).await;
                            }

                            MediaJob::Sets(result)=> {
                                if let Ok(sets)=&result {self.sticker_sets=sets.clone();}
                                events.send(Event::StickerSets(result)).await;
                            }
                            MediaJob::Catalog(kind,result)=> {
                                let result=result.map(|sources| {
                                    let items=sources.iter().map(|s|s.item()).collect();
                                    if matches!(kind,crate::media::CatalogKind::StickerSet(_)) {self.media_catalogs.retain(|key,_| !matches!(key,crate::media::CatalogKind::StickerSet(_)));}
                                    self.media_catalogs.insert(kind,sources);
                                    items
                                });
                                events.send(Event::MediaCatalog {kind,result}).await;
                            }
                        }
                    }
                }
                batch = batches.recv(), if pump.is_some() => {
                    let batch = match batch.ok_or("Update worker stopped")?? {
                        PumpEvent::Batch(batch) => batch,
                        PumpEvent::Retry(delay) => {events.send(Event::Status(format!("Соединение прервано. Повтор через {} с",delay.as_secs()))).await;continue;}
                    };
                    self.archive.begin_batch()?;
                    let mut refresh = false;
                    for update in batch.updates { refresh |= self.update(update,events).await?; }
                    session.flush()?;
                    self.archive.commit_batch(&batch.state)?;
                    let _ = batch.ack.send(());
                    if refresh { self.history(events).await?; }
                }
                _ = metadata.tick(), if self.ready && tokio::time::Instant::now() >= metadata_retry => {
                    if !self.unresolved_peers.is_empty() && !self.dialogs_done.iter().all(|done|*done) {
                        let _=tokio::time::timeout(Duration::from_secs(10),self.dialog_page(events)).await;
                    }
                    if self.dialogs_done.iter().all(|done|*done) {
                        for id in self.unresolved_peers.drain() {
                            self.dialog_cache.remove(&id);
                            self.dirty_peers.remove(&id);
                        }
                    }
                    if tokio::time::Instant::now() >= next_snapshot {
                        self.metadata_dirty = true; self.folders_dirty = true;
                        next_snapshot = tokio::time::Instant::now() + Duration::from_secs(120);
                    }
                    if self.folders_dirty && !matches!(tokio::time::timeout(Duration::from_secs(10), self.refresh_folders(events)).await, Ok(Ok(()))) {
                        events.send(Event::Status("Не удалось обновить папки. Повторим автоматически".into())).await;
                    }
                    if self.metadata_dirty || self.pins_dirty || !self.dirty_peers.is_empty() {
                        match tokio::time::timeout(Duration::from_secs(15), self.refresh_metadata(events)).await {
                            Ok(Ok(())) => {events.send(Event::ChatSync(None)).await;},
                            result => {
                                let wait = result.as_ref().ok().and_then(|r| r.as_ref().err()).and_then(|e| e.downcast_ref::<grammers_client::InvocationError>()).and_then(retry_delay).unwrap_or(Duration::from_secs(30));
                                let reason=match result.as_ref().ok().and_then(|r|r.as_ref().err()).and_then(|e|e.downcast_ref::<grammers_client::InvocationError>()) {
                                    Some(grammers_client::InvocationError::Rpc(error))=>format!("Telegram: ошибка {}",error.code),
                                    Some(grammers_client::InvocationError::Io(_))=>"Соединение с Telegram прервано".into(),
                                    _=>"Telegram не ответил вовремя".into(),
                                };
                                metadata_retry = tokio::time::Instant::now() + wait;
                                events.send(Event::ChatSync(Some(format!("{reason}. Обновление чатов повторится через {} с",wait.as_secs())))).await;
                            }
                        }
                    }
                }
                _ = sync.tick() => {
                    session.flush()?;
                }
                _ = presence.tick(), if self.ready => {
                    // No typing action or media-read acknowledgement is sent by this client.
                    if !matches!(tokio::time::timeout(Duration::from_secs(10),self.client.invoke(&presence_request(self.settings))).await,Ok(Ok(_))) {
                        events.send(Event::Status("Не удалось обновить статус в Telegram".into())).await;
                    }
                }
            }
        }
    }

    async fn prepare(&mut self, events: &mut Events) -> Result<()> {
        self.ready = true;
        self.qr_generation = None;
        self.dialogs = [
            Some(self.client.iter_dialogs().folder_id(0)),
            Some(self.client.iter_dialogs().folder_id(1)),
        ];
        self.dialogs_done = [false, false];
        self.folders_dirty = true;
        self.bootstrap = true;
        events.send(Event::Stage(Stage::Ready)).await;
        Ok(())
    }

    async fn refresh_folders(&mut self, events: &mut Events) -> Result<()> {
        if self.self_id == 0 {
            self.self_id = self
                .client
                .get_me()
                .await?
                .id()
                .bot_api_dialog_id()
                .ok_or("Unsupported account")?;
        }
        let folders = folders::fetch_folders(&self.client, self.self_id).await?;
        events.send(Event::Folders(folders)).await;
        self.folders_dirty = false;
        Ok(())
    }

    async fn refresh_metadata(&mut self, events: &mut Events) -> Result<()> {
        let all = self.metadata_dirty;
        if all {
            self.dirty_peers.extend(self.dialog_cache.keys().copied());
            self.metadata_dirty = false;
            // Auxiliary notification and pin requests cannot block dialog membership refresh.
            if let Ok(Ok(defaults)) = tokio::time::timeout(
                Duration::from_secs(2),
                folders::fetch_notify_defaults(&self.client),
            )
            .await
            {
                self.notify_defaults = defaults;
            }
        }
        let pins = if all || self.pins_dirty {
            self.refresh_pins(events).await
        } else {
            Ok(())
        };
        let items: Vec<_> = self
            .dialog_cache
            .values()
            .filter(|d| self.dirty_peers.contains(&d.id))
            .filter(|d| !self.unresolved_peers.contains(&d.id))
            .filter_map(|d| self.peers.get(&d.id).map(|p| (*p, d.clone())))
            .take(100)
            .collect();
        if !items.is_empty() {
            let refreshed =
                folders::refresh_dialogs(&self.client, &items, unix_now(), &self.notify_defaults)
                    .await?;
            for dialog in &refreshed.dialogs {
                self.dialog_cache.insert(dialog.id, dialog.clone());
            }
            for id in refreshed.completed {
                self.dirty_peers.remove(&id);
            }
            events.send(Event::DialogMetadata(refreshed.dialogs)).await;
        }
        self.dirty_peers
            .retain(|id| self.dialog_cache.contains_key(id) && self.peers.contains_key(id));
        pins
    }

    fn remember_dialog(
        &mut self,
        dialog: grammers_client::peer::Dialog,
        archived: bool,
        pin_order: Option<usize>,
    ) -> Result<Option<Dialog>> {
        let Some(mut item) = Dialog::from_telegram(
            &dialog,
            unix_now(),
            self.dialog_cache.len(),
            &self.notify_defaults,
        ) else {
            return Ok(None);
        };
        if !item.apply_list_folder(&dialog.raw, archived, pin_order) {
            return Ok(None);
        }
        if self.dialog_cache.len() >= 2000 && !self.dialog_cache.contains_key(&item.id) {
            return Ok(None);
        }
        self.unresolved_peers.remove(&item.id);
        self.peers.insert(item.id, dialog.peer_ref());
        if let grammers_client::tl::enums::Dialog::Dialog(raw) = &dialog.raw
            && let (grammers_client::tl::enums::Peer::Channel(channel), Some(pts)) =
                (&raw.peer, raw.pts)
        {
            self.session.flush()?;
            self.archive
                .register_channel_baseline(channel.channel_id, pts)?;
        }
        self.dialog_cache.insert(item.id, item.clone());
        Ok(Some(item))
    }

    async fn refresh_pins(&mut self, events: &mut Events) -> Result<()> {
        self.pins_dirty = true;
        for folder in 0..2 {
            let pins = tokio::time::timeout(
                Duration::from_secs(4),
                self.client.get_pinned_dialogs(folder),
            )
            .await??;
            let ids: HashSet<_> = pins
                .iter()
                .map(|d| d.peer_id().bot_api_dialog_id_unchecked())
                .collect();
            let mut changed = Vec::new();
            for dialog in self
                .dialog_cache
                .values_mut()
                .filter(|d| d.archived == (folder == 1) && d.pinned && !ids.contains(&d.id))
            {
                dialog.pinned = false;
                self.dirty_peers.insert(dialog.id);
                changed.push(dialog.clone());
            }
            for (order, dialog) in pins.into_iter().enumerate() {
                if let Some(item) = self.remember_dialog(dialog, folder == 1, Some(order))? {
                    changed.push(item);
                }
            }
            events.send(Event::DialogMetadata(changed)).await;
        }
        self.pins_dirty = false;
        Ok(())
    }

    async fn dialog_page(&mut self, events: &mut Events) -> Result<()> {
        for index in 0..2 {
            if self.dialogs_done[index] {
                continue;
            }
            let Some(iter) = self.dialogs[index].as_mut() else {
                continue;
            };
            let mut items = Vec::new();
            let mut page = Vec::new();
            for _ in 0..50 {
                let Some(dialog) = iter.next().await? else {
                    self.dialogs_done[index] = true;
                    break;
                };
                page.push(dialog);
            }
            for dialog in page {
                if let Some(item) = self.remember_dialog(dialog, index == 1, None)? {
                    items.push(item);
                }
                // Dialog previews are display-only; they may be stale and never enter the archive.
            }
            if self.dialog_cache.len() >= 2000 {
                self.dialogs_done = [true, true];
            }
            events
                .send(Event::Dialogs {
                    items,
                    archived: index == 1,
                    done: self.dialogs_done[index],
                })
                .await;
        }
        Ok(())
    }

    async fn command(
        &mut self,
        command: Command,
        events: &mut Events,
        configuration: &watch::Receiver<Control>,
    ) -> Result<()> {
        match command {
            Command::SendMedia {
                chat,
                origin,
                reply_to,
            } if self.ready => {
                let source = self
                    .media_source(origin)
                    .ok_or("Медиа больше нет в списке. Обнови его")?;
                if reply_to.is_some_and(|id| id <= 0) {
                    return Err("Некорректное сообщение для ответа".into());
                }
                let input = source.input_message().reply_to(reply_to);
                let peer = *self.peers.get(&chat).ok_or("Диалог ещё не загружен")?;
                let message = self.client.send_message(peer, input).await?;
                events.send(Event::MediaSent { chat, reply_to }).await;
                // A server ACK precedes any fallible local storage; never invite a duplicate send.
                self.remember_media(&message);
                self.dirty_peers.insert(chat);
                self.archive
                    .record(&message_record(&message)?, self.settings.keep_edits)
                    .map_err(|error| {
                        format!("Медиа отправлено, но локальная запись не сохранена: {error}")
                    })?;
                self.history(events).await?;
            }
            Command::Qr { generation } if !self.ready => {
                self.qr_generation = Some(generation);
                self.login = None;
                self.password = None;
                match self.client.export_login_token(API_HASH).await {
                    Ok(QrLogin::Pending(token)) => {
                        let qr = LoginQr::new(generation, token.expires(), token.token())
                            .ok_or("Invalid QR token")?;
                        events.send(Event::Qr(qr)).await;
                    }
                    Ok(QrLogin::Authorized(_)) => self.prepare(events).await?,
                    Err(SignInError::PasswordRequired(token)) => {
                        self.password = Some(token);
                        events.send(Event::QrPassword { generation }).await;
                    }
                    Err(_) => events.send(Event::QrError { generation }).await,
                }
            }
            Command::Phone(phone) if !self.ready => {
                self.qr_generation = None;
                if phone.len() < 6
                    || phone.len() > 32
                    || !phone.starts_with('+')
                    || !phone[1..].chars().all(|c| c.is_ascii_digit())
                {
                    return Err("Номер нужен в формате +79991234567".into());
                }
                self.login = Some(
                    self.client
                        .request_login_code(phone.trim(), API_HASH)
                        .await?,
                );
                self.password = None;
                events.send(Event::Stage(Stage::Code)).await;
            }
            Command::Code(code) if !self.ready => {
                let token = self.login.as_ref().ok_or("Сначала запроси код входа")?;
                match self.client.sign_in(token, code.trim()).await {
                    Ok(_) => {
                        self.login = None;
                        self.prepare(events).await?;
                    }
                    Err(SignInError::PasswordRequired(token)) => {
                        self.password = Some(token);
                        events.send(Event::Stage(Stage::Password)).await;
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            Command::Password(password) if !self.ready => {
                self.qr_generation = None;
                let token = self.password.take().ok_or("Повтори запрос кода входа")?;
                match self.client.check_password(token, password.as_bytes()).await {
                    Ok(_) => {
                        self.login = None;
                        self.prepare(events).await?;
                    }
                    Err(SignInError::InvalidPassword(token)) => {
                        self.password = Some(token);
                        return Err("Неверный пароль".into());
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            Command::Dialogs if self.ready => self.dialog_page(events).await?,
            Command::RefreshFolders if self.ready => self.refresh_folders(events).await?,
            Command::SaveFolder(folder) if self.ready => {
                folders::save_folder(&self.client, &folder, &self.peers).await?;
                events.send(Event::FolderSaved(folder)).await;
                self.folders_dirty = true;
                self.refresh_folders(events).await?;
            }
            Command::DeleteFolder(id) if self.ready => {
                folders::delete_folder(&self.client, id).await?;
                events.send(Event::FolderDeleted(id)).await;
                self.folders_dirty = true;
                self.refresh_folders(events).await?;
            }
            Command::Archive { chat, archived } if self.ready => {
                let peer = *self.peers.get(&chat).ok_or("Диалог ещё не загружен")?;
                folders::set_archived(&self.client, peer, archived).await?;
                self.pins_dirty = true;
                self.unresolved_peers.remove(&chat);
                if let Some(dialog) = self.dialog_cache.get_mut(&chat) {
                    dialog.archived = archived;
                    events
                        .send(Event::DialogMetadata(vec![dialog.clone()]))
                        .await;
                }
                self.dirty_peers.insert(chat);
                self.refresh_metadata(events).await?;
            }
            Command::Open {
                chat,
                request,
                before,
            } if self.ready => {
                self.located_ids = None;
                let peer = *self.peers.get(&chat).ok_or("Диалог ещё не загружен")?;
                let cached_ids: HashSet<_> = self
                    .archive
                    .messages_before(chat, MESSAGE_WINDOW, before)?
                    .into_iter()
                    .map(|message| message.id)
                    .collect();
                self.media_sources.retain(|(source_chat, id), _| {
                    *source_chat == chat && (before.is_some() || cached_ids.contains(id))
                });
                self.view = Some(View {
                    chat,
                    request,
                    before,
                    next_before: None,
                });
                self.history(events).await?;
                let mut iter = self
                    .client
                    .iter_messages(peer)
                    .offset_id(before.unwrap_or(0))
                    .limit(50);
                let mut max_id = 0;
                let mut min_id = None;
                let mut hydrated = HashSet::new();
                while let Some(message) = iter.next().await? {
                    hydrated.insert(message.id());
                    self.remember_media(&message);
                    max_id = max_id.max(message.id());
                    min_id = Some(min_id.map_or(message.id(), |id: i32| id.min(message.id())));
                    self.archive
                        .record_snapshot(&message_record(&message)?, self.settings.keep_edits)?;
                }
                if let Some(view) = self.view.as_mut() {
                    view.next_before = min_id;
                }
                self.history(events).await?;
                if before.is_none() {
                    self.read(peer, max_id, events, configuration).await?;
                }
                let cached = self.archive.messages_before(chat, MESSAGE_WINDOW, before)?;
                let missing = media_hydration_ids(&cached, &hydrated, &self.media_sources);
                let hydration = async {
                    for ids in missing.chunks(100) {
                        let messages = self.client.get_messages_by_id(peer, ids).await?;
                        for message in messages.into_iter().flatten() {
                            self.remember_media(&message);
                            self.archive.record_snapshot(
                                &message_record(&message)?,
                                self.settings.keep_edits,
                            )?;
                        }
                    }
                    Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
                };
                // Refresh lightweight references for cached rows; file bytes remain on demand.
                let _ = tokio::time::timeout(Duration::from_secs(10), hydration).await;
                self.history(events).await?;
            }
            Command::Send {
                chat,
                nonce,
                text,
                reply_to,
            } if self.ready => {
                if text.trim().is_empty() || text.chars().count() > 4096 {
                    return Err("Сообщение должно содержать от 1 до 4096 символов".into());
                }
                if reply_to.is_some_and(|id| id <= 0) {
                    return Err("Некорректное сообщение для ответа".into());
                }
                let peer = *self.peers.get(&chat).ok_or("Диалог ещё не загружен")?;
                let message = self
                    .client
                    .send_message(
                        peer,
                        grammers_client::message::InputMessage::new()
                            .text(text)
                            .reply_to(reply_to),
                    )
                    .await?;
                self.remember_media(&message);
                self.last_acked = Some((chat, nonce));
                events
                    .send(Event::Sent {
                        chat,
                        nonce,
                        success: true,
                    })
                    .await;
                self.archive
                    .record(&message_record(&message)?, self.settings.keep_edits)
                    .map_err(|error| {
                        format!("Сообщение отправлено, но локальная запись не сохранена: {error}")
                    })?;
                if self.view.is_some_and(|v| v.chat == chat) {
                    self.history(events).await.map_err(|error| {
                        format!("Сообщение отправлено, но история не обновлена: {error}")
                    })?;
                }
            }
            Command::ReadVisible { chat, max_id } if self.ready => {
                if self
                    .view
                    .is_some_and(|v| v.chat == chat && v.before.is_none())
                {
                    let peer = *self.peers.get(&chat).ok_or("Диалог ещё не загружен")?;
                    self.read(peer, max_id, events, configuration).await?;
                    self.refresh_metadata(events).await?;
                }
            }
            Command::Forward {
                source,
                id,
                destination,
                nonce,
            } if self.ready => {
                if id <= 0 {
                    return Err("Некорректное сообщение для пересылки".into());
                }
                let from = *self
                    .peers
                    .get(&source)
                    .ok_or("Исходный чат ещё не загружен")?;
                let to = *self
                    .peers
                    .get(&destination)
                    .ok_or("Чат получателя ещё не загружен")?;
                let messages = self.client.forward_messages(to, &[id], from).await?;
                events.send(Event::Forwarded { nonce }).await;
                self.dirty_peers.insert(destination);
                for message in messages.into_iter().flatten() {
                    self.remember_media(&message);
                    self.archive
                        .record(&message_record(&message)?, self.settings.keep_edits)
                        .map_err(|e| format!("Переслано, но локальная запись не сохранена: {e}"))?;
                }
                self.history(events).await?;
            }
            Command::Edits { chat, id } if self.ready => {
                events
                    .send(Event::Edits {
                        chat,
                        id,
                        versions: self.archive.edits(chat, id)?,
                    })
                    .await
            }
            _ => return Err("Действие недоступно на этом этапе входа".into()),
        }
        Ok(())
    }

    async fn read(
        &mut self,
        peer: PeerRef,
        max_id: i32,
        events: &mut Events,
        configuration: &watch::Receiver<Control>,
    ) -> Result<()> {
        let settings = configuration.borrow().settings;
        match read_request(settings, peer, max_id) {
            Some(ReadRequest::Chat(request)) => {
                self.client.invoke(&request).await?;
            }
            Some(ReadRequest::Channel(request)) => {
                self.client.invoke(&request).await?;
            }
            None => return Ok(()),
        }
        if let Some(chat) = peer.id.bot_api_dialog_id() {
            self.dirty_peers.insert(chat);
            if self.dialog_cache.get(&chat).is_some_and(|d| d.unread_mark) {
                self.client
                    .invoke(
                        &grammers_client::tl::functions::messages::MarkDialogUnread {
                            unread: false,
                            parent_peer: None,
                            peer: grammers_client::tl::types::InputDialogPeer { peer: peer.into() }
                                .into(),
                        },
                    )
                    .await?;
            }
            if let Some(dialog) = self.dialog_cache.get_mut(&chat) {
                dialog.read_ack(max_id);
                events
                    .send(Event::DialogMetadata(vec![dialog.clone()]))
                    .await;
            }
        }
        Ok(())
    }

    async fn history(&self, events: &mut Events) -> Result<()> {
        if let Some(View {
            chat,
            request,
            next_before,
            ..
        }) = self.view
        {
            let messages = self.history_messages()?;
            let media = messages
                .iter()
                .filter(|m| !m.deleted)
                .filter_map(|m| {
                    self.media_sources
                        .get(&(chat, m.id))
                        .map(|source| (m.id, source.item()))
                })
                .collect();
            let next_before = older_cursor(next_before, &messages);
            events
                .send(Event::History {
                    chat,
                    request,
                    messages,
                    next_before,
                })
                .await;
            events
                .send(Event::MessageMedia {
                    chat,
                    request,
                    items: media,
                })
                .await;
        }
        Ok(())
    }

    async fn update(&mut self, update: Update, events: &mut Events) -> Result<bool> {
        match update {
            Update::NewMessage(message) | Update::MessageEdited(message) => {
                self.remember_media(&message);
                let mut record = message_record(&message)?;
                record.sequence = match &message.raw {
                    grammers_client::tl::enums::Update::NewMessage(u) => u.pts,
                    grammers_client::tl::enums::Update::NewChannelMessage(u) => u.pts,
                    grammers_client::tl::enums::Update::EditMessage(u) => u.pts,
                    grammers_client::tl::enums::Update::EditChannelMessage(u) => u.pts,
                    _ => 0,
                };
                if self.archive.needs_snapshot(&record)? {
                    let peer = *self
                        .peers
                        .get(&record.chat_id)
                        .ok_or("Cannot resolve an ambiguous edit without its peer")?;
                    let fresh = tokio::time::timeout(
                        Duration::from_secs(20),
                        self.client.get_messages_by_id(peer, &[record.id]),
                    )
                    .await??;
                    if let Some(Some(latest)) = fresh.into_iter().next() {
                        self.remember_media(&latest);
                        let mut latest = message_record(&latest)?;
                        if latest.text != record.text && self.settings.keep_edits {
                            self.archive.observe_old_version(&record)?;
                        }
                        if latest.text == record.text {
                            latest.sequence = record.sequence;
                        }
                        self.archive
                            .record_snapshot(&latest, self.settings.keep_edits)?;
                        return Ok(self.view.is_some_and(|view| view.chat == latest.chat_id));
                    } else {
                        self.archive.delete(
                            record.channel_id,
                            &[record.id],
                            self.settings.keep_deleted,
                        )?;
                        return Ok(self.view.is_some_and(|view| view.chat == record.chat_id));
                    }
                }
                self.dirty_peers.insert(record.chat_id);
                if let Some(peer) = message.peer() {
                    if let Some(reference) = peer.to_ref().await? {
                        self.peers.insert(record.chat_id, reference);
                    }
                    if let Some(dialog) = self.dialog_cache.get_mut(&record.chat_id) {
                        if record.timestamp >= dialog.date {
                            dialog.preview.clone_from(&record.text);
                            dialog.date = record.timestamp;
                            dialog.top_message = dialog.top_message.max(record.id);
                        }
                        dialog.name = peer.name().unwrap_or("Диалог").to_owned();
                        if !self.unresolved_peers.contains(&record.chat_id) {
                            events
                                .send(Event::DialogMetadata(vec![dialog.clone()]))
                                .await;
                        }
                    } else {
                        // Resolve the authoritative folder/unread state before exposing a new chat.
                        self.pins_dirty = true;
                        if self.unresolved_peers.is_empty() {
                            self.dialogs = [
                                Some(self.client.iter_dialogs().folder_id(0)),
                                Some(self.client.iter_dialogs().folder_id(1)),
                            ];
                            self.dialogs_done = [false, false];
                        }
                        self.unresolved_peers.insert(record.chat_id);
                        self.dialog_cache.insert(
                            record.chat_id,
                            Dialog {
                                id: record.chat_id,
                                name: peer.name().unwrap_or("Диалог").to_owned(),
                                ..Default::default()
                            },
                        );
                    }
                }
                self.archive.record(&record, self.settings.keep_edits)?;
                Ok(self.view.is_some_and(|view| view.chat == record.chat_id))
            }
            Update::MessageDeleted(deletion) => {
                self.metadata_dirty = true;
                let refresh = if let Some(view) = self.view {
                    let scope = self.peers.get(&view.chat).and_then(|p| {
                        if p.id.kind() == PeerKind::Channel {
                            p.id.bare_id()
                        } else {
                            None
                        }
                    });
                    scope == deletion.channel_id()
                        && self.archive.has_any(view.chat, deletion.messages())?
                } else {
                    false
                };
                self.archive.delete(
                    deletion.channel_id(),
                    deletion.messages(),
                    self.settings.keep_deleted,
                )?;
                events
                    .send(Event::Deleted {
                        channel: deletion.channel_id(),
                        ids: deletion.messages().to_vec(),
                        keep: self.settings.keep_deleted,
                    })
                    .await;
                Ok(refresh)
            }
            Update::Raw(raw) => {
                match folders::metadata_change(&raw.raw) {
                    folders::MetadataChange::Folders => self.folders_dirty = true,
                    folders::MetadataChange::Notifications | folders::MetadataChange::All => {
                        self.metadata_dirty = true
                    }
                    folders::MetadataChange::Peers(ids) => self.dirty_peers.extend(ids),
                    folders::MetadataChange::Archive(moves) => {
                        self.pins_dirty = true;
                        let mut changed = Vec::new();
                        for (id, archived) in moves {
                            self.unresolved_peers.remove(&id);
                            self.dirty_peers.insert(id);
                            if let Some(dialog) = self.dialog_cache.get_mut(&id) {
                                dialog.archived = archived;
                                changed.push(dialog.clone());
                            }
                        }
                        events.send(Event::DialogMetadata(changed)).await;
                    }
                    folders::MetadataChange::None => {}
                }
                Ok(false)
            }
            _ => Ok(false),
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn cached_history_beyond_the_server_page_gets_media_references_without_resurrecting_deletions()
    {
        let mut messages: Vec<_> = (1..=300)
            .map(|id| crate::model::fixture(1, None, id, "cached caption"))
            .collect();
        messages[69].deleted = true;
        let fresh: HashSet<_> = (1..=50).collect();
        let missing = media_hydration_ids(&messages, &fresh, &HashMap::new());
        assert_eq!(missing.len(), 249);
        assert!(missing.contains(&51) && missing.contains(&300));
        assert!(!missing.contains(&1) && !missing.contains(&70));
    }

    #[tokio::test]
    async fn qr_notification_bridge_preserves_every_original_update() {
        use grammers_client::tl;
        use grammers_session::updates::UpdatesLike;
        let (source, incoming) = mpsc::channel(4);
        let (outgoing, mut sink) = mpsc::channel(4);
        let (signal, changed) = watch::channel(0u64);
        let bridge = tokio::spawn(login_update_bridge(incoming, outgoing, signal));
        source
            .send(UpdatesLike::Updates(
                tl::types::UpdateShort {
                    update: tl::enums::Update::LoginToken,
                    date: 1,
                }
                .into(),
            ))
            .await
            .unwrap();
        source.send(UpdatesLike::ConnectionClosed).await.unwrap();
        assert!(matches!(sink.recv().await, Some(UpdatesLike::Updates(_))));
        assert!(matches!(
            sink.recv().await,
            Some(UpdatesLike::ConnectionClosed)
        ));
        assert_eq!(*changed.borrow(), 1);
        drop(source);
        bridge.await.unwrap();
    }

    #[tokio::test]
    #[ignore = "Live Telegram network check; always creates an empty unauthenticated profile"]
    async fn live_system_proxy_connects_and_recovers_from_a_pending_direct_attempt() {
        async fn wait(backend: &mut Backend, target: Stage) {
            tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    match backend.events.recv().await.expect("network worker stopped") {
                        Event::Stage(Stage::Ready) => {
                            panic!("a fresh profile must never be authenticated")
                        }
                        Event::Stage(stage) if stage == target => return,
                        Event::Fatal(error) => panic!("network worker failed: {error}"),
                        _ => {}
                    }
                }
            })
            .await
            .expect("Telegram stage did not arrive within 30 seconds");
        }
        let root = std::env::current_dir()
            .unwrap()
            .join("target/integration-profiles")
            .join(format!(
                "network-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        let _profile = crate::profile::Profile::open(&root).unwrap();
        let started = std::time::Instant::now();
        let mut backend =
            Backend::start(root, Settings::default(), egui::Context::default()).unwrap();
        wait(&mut backend, Stage::Phone).await;
        let first = started.elapsed().as_millis();
        assert!(backend.configure(Settings {
            connection: crate::network::ConnectionMode::Direct,
            ..Settings::default()
        }));
        wait(&mut backend, Stage::Connecting).await;
        backend.reconnect();
        wait(&mut backend, Stage::Connecting).await;
        assert!(backend.configure(Settings::default()));
        wait(&mut backend, Stage::Phone).await;
        println!(
            "unauthenticated Telegram connection and recovery passed; first response {first} ms, total {} ms",
            started.elapsed().as_millis()
        );
    }
    #[tokio::test]
    async fn pending_connection_is_cancelled_by_retry_and_has_a_bounded_wait() {
        let (sender, mut control) = watch::channel(Control {
            settings: Settings::default(),
            generation: 0,
        });
        sender.send_modify(|c| c.generation += 1);
        let pending =
            std::future::pending::<std::result::Result<bool, grammers_client::InvocationError>>();
        assert!(
            matches!(connection_attempt(pending, &mut control, Duration::from_secs(1)).await, ConnectionAttempt::Changed(c) if c.generation == 1)
        );
        let pending =
            std::future::pending::<std::result::Result<bool, grammers_client::InvocationError>>();
        assert!(matches!(
            connection_attempt(pending, &mut control, Duration::from_millis(5)).await,
            ConnectionAttempt::TimedOut
        ));
        drop(sender);
        let pending =
            std::future::pending::<std::result::Result<bool, grammers_client::InvocationError>>();
        assert!(matches!(
            connection_attempt(pending, &mut control, Duration::from_secs(1)).await,
            ConnectionAttempt::Stopped
        ));
    }
    #[test]
    fn transient_network_failures_retry_but_session_and_auth_failures_stop() {
        use grammers_client::{InvocationError, sender::RpcError};
        let rpc = |code, name: &str| {
            InvocationError::Rpc(RpcError {
                code,
                name: name.into(),
                value: None,
                caused_by: None,
            })
        };
        assert_eq!(
            retry_delay(&InvocationError::Io(
                std::io::ErrorKind::ConnectionReset.into()
            )),
            Some(Duration::from_secs(3))
        );
        assert!(retry_delay(&rpc(500, "RPC_CALL_FAIL")).is_some());
        assert!(retry_delay(&rpc(401, "AUTH_KEY_UNREGISTERED")).is_none());
        assert!(
            retry_delay(&InvocationError::Session(Box::new(std::io::Error::other(
                "fixture disk error"
            ))))
            .is_none()
        );
    }
    #[tokio::test]
    async fn archive_checkpoint_overrides_incidental_dialog_session_positions() {
        let path = std::env::temp_dir().join(format!(
            "ayulite-state-fixture-{}-{}.session",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let session = ProtectedSession::open(&path).unwrap();
        let mut archive = Archive::memory().unwrap();
        archive.begin_batch().unwrap();
        archive
            .commit_batch(&UpdatesState {
                pts: 42,
                ..Default::default()
            })
            .unwrap();
        session
            .set_update_state(UpdateState::Primary {
                pts: 999,
                date: 1,
                seq: 1,
            })
            .await
            .unwrap();
        restore_checkpoint(&archive, &session).await.unwrap();
        assert_eq!(session.updates_state().await.unwrap().pts, 42);
        let session = Arc::new(session);
        let sender_pool = SenderPool::new(Arc::clone(&session), API_ID);
        let mut worker = Worker {
            session,
            client: Client::new(sender_pool.handle),
            archive,
            settings: Settings::default(),
            peers: HashMap::new(),
            dialogs: [None, None],
            dialog_cache: HashMap::new(),
            dialogs_done: [false, false],
            notify_defaults: NotifyDefaults::default(),
            folders_dirty: false,
            metadata_dirty: false,
            pins_dirty: true,
            dirty_peers: HashSet::new(),
            self_id: 0,
            view: None,
            located_ids: None,
            login: None,
            password: None,
            qr_generation: None,
            ready: false,
            bootstrap: false,
            last_acked: None,
            media_sources: HashMap::new(),
            shared_sources: HashMap::new(),
            shared_token: 0,
            unresolved_peers: HashSet::new(),
            media_catalogs: HashMap::new(),
            sticker_sets: Vec::new(),
        };
        let (sender, mut receiver) = mpsc::channel(2);
        let mut events = Events {
            sender,
            context: egui::Context::default(),
        };
        // No network runner exists: preparing a successful login must still publish Ready.
        worker.prepare(&mut events).await.unwrap();
        assert!(worker.ready && worker.bootstrap);
        assert!(matches!(
            receiver.recv().await,
            Some(Event::Stage(Stage::Ready))
        ));
        worker.settings.ghost = false;
        let (control, live) = watch::channel(Control {
            settings: worker.settings,
            generation: 0,
        });
        control.send_modify(|c| c.settings.ghost = true);
        let peer = PeerRef {
            id: grammers_session::types::PeerId::user(42).unwrap(),
            auth: grammers_session::types::PeerAuth::from_hash(1),
        };
        // Turning Ghost on during history loading must suppress the later read, without any RPC.
        assert!(matches!(
            tokio::time::timeout(
                Duration::from_millis(100),
                worker.read(peer, 10, &mut events, &live)
            )
            .await,
            Ok(Ok(()))
        ));

        worker.peers.insert(42, peer);
        for id in [1, 2, i32::MAX] {
            worker
                .archive
                .record(&crate::model::fixture(42, None, id, "original"), true)
                .unwrap();
        }
        worker.view = Some(View {
            chat: 42,
            request: 1,
            before: None,
            next_before: Some(1),
        });
        let located = worker.locate_cached(42, i32::MAX, 2).unwrap().unwrap();
        assert_eq!(located.items.len(), 3);
        assert_eq!(worker.view.unwrap().before, Some(i32::MAX));
        let (_control, offline) = watch::channel(Control {
            settings: worker.settings,
            generation: 0,
        });
        // There is no network runner; accidentally treating a cached jump as live would time out.
        assert!(matches!(
            tokio::time::timeout(
                Duration::from_millis(100),
                worker.command(
                    Command::ReadVisible {
                        chat: 42,
                        max_id: i32::MAX
                    },
                    &mut events,
                    &offline
                )
            )
            .await,
            Ok(Ok(()))
        ));
        let mut edited = crate::model::fixture(42, None, 2, "edited while located");
        edited.revision = 10000;
        worker.archive.record(&edited, true).unwrap();
        worker.archive.delete(None, &[1], false).unwrap();
        worker.archive.delete(None, &[2], true).unwrap();
        worker.history(&mut events).await.unwrap();
        let Some(Event::History {
            request: 2,
            messages,
            ..
        }) = receiver.recv().await
        else {
            panic!("expected refreshed historical view");
        };
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].id, 2);
        assert!(messages[0].deleted);
        assert_eq!(messages[0].text, "edited while located");
        assert_eq!(messages[1].id, i32::MAX);
    }
}

fn media_hydration_ids(
    messages: &[Message],
    hydrated: &HashSet<i32>,
    sources: &HashMap<(i64, i32), crate::media::MediaSource>,
) -> Vec<i32> {
    messages
        .iter()
        .filter(|message| {
            !message.deleted
                && !hydrated.contains(&message.id)
                && !sources.contains_key(&(message.chat_id, message.id))
        })
        .take(MESSAGE_WINDOW)
        .map(|message| message.id)
        .collect()
}

pub(crate) fn message_record(message: &TelegramMessage) -> Result<Message> {
    let peer = message.peer_id();
    Ok(Message {
        chat_id: peer.bot_api_dialog_id().ok_or("Unsupported peer")?,
        channel_id: if peer.kind() == PeerKind::Channel {
            peer.bare_id()
        } else {
            None
        },
        id: message.id(),
        timestamp: message.date().as_second(),
        revision: message
            .edit_date()
            .unwrap_or_else(|| message.date())
            .as_second(),
        sequence: 0,
        outgoing: message.outgoing(),
        text: if message.text().is_empty() {
            crate::media::from_message(message).map_or_else(
                || "[Служебное сообщение]".into(),
                |source| format!("[{}]", source.item().kind.label()),
            )
        } else {
            message.text().to_owned()
        },
        deleted: false,
        edits: 0,
        presentation: message_presentation(message),
    })
}

fn message_presentation(message: &TelegramMessage) -> MessagePresentation {
    use grammers_client::tl;
    let sender = message
        .sender()
        .and_then(|peer| peer.name())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if message.outgoing() {
                "Вы".into()
            } else {
                "Участник".into()
            }
        });
    let (reply_chat, signature) = match &message.raw {
        tl::enums::Message::Message(raw) => (
            match &raw.reply_to {
                Some(tl::enums::MessageReplyHeader::Header(h)) => {
                    h.reply_to_peer_id.as_ref().map(|p| {
                        grammers_session::types::PeerId::from(p).bot_api_dialog_id_unchecked()
                    })
                }
                _ => None,
            },
            raw.post_author.clone(),
        ),
        _ => (None, None),
    };
    MessagePresentation {
        sender_id: message.sender_id().and_then(|id| id.bot_api_dialog_id()),
        sender: signature.unwrap_or(sender).chars().take(128).collect(),
        reply_to: message.reply_to_message_id(),
        reply_chat,
        forwarded_from: message
            .forward_header()
            .map(|tl::enums::MessageFwdHeader::Header(h)| {
                h.from_name
                    .unwrap_or_else(|| "Пересланное сообщение".into())
                    .chars()
                    .take(128)
                    .collect()
            }),
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .min(i64::MAX as u64) as i64
}
