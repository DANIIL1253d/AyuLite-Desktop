use crate::{
    archive::{Archive, Result},
    folders::{self, ChatFolder, NotifyDefaults},
    model::{MESSAGE_WINDOW, Message, older_cursor},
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

pub enum Command {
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
    },
    Edits {
        chat: i64,
        id: i32,
    },
}

pub enum Event {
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
        dirty_peers: HashSet::new(),
        self_id: 0,
        view: None,
        login: None,
        password: None,
        qr_generation: None,
        ready: false,
        bootstrap: false,
        last_acked: None,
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

impl Worker {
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
        let (sender, mut batches) = mpsc::channel(1);
        let mut avatars = tokio::task::JoinSet::new();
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
                    let sent = match &command { Command::Send {chat,nonce,..} => Some((*chat,*nonce)), _ => None };
                    let result = tokio::time::timeout(Duration::from_secs(30), self.command(command, events)).await;
                    if let Some(generation) = qr.filter(|_| !matches!(&result, Ok(Ok(())))) {
                        events.send(Event::QrError { generation }).await;
                    } else { match result {
                        Ok(Err(error)) => events.send(Event::Status(format!("Не удалось выполнить действие: {error}"))).await,
                        Err(_) => events.send(Event::Status(if sent.is_some() { "Ответ на отправку не получен. Проверь диалог перед повторной отправкой" } else { "Telegram не ответил вовремя. Действие можно повторить" }.into())).await,
                        _ => {}
                    }}
                    if let Some((chat,nonce)) = sent && self.last_acked != Some((chat,nonce)) { events.send(Event::Sent {chat,nonce,success:false}).await; }
                    events.send(Event::Finished).await;
                }
                avatar=avatars.join_next(), if !avatars.is_empty()=> {
                    if let Some(Ok((chat,photo,bytes)))=avatar { events.send(Event::Avatar {chat,photo,bytes}).await; }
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
                _ = metadata.tick(), if self.ready => {
                    if tokio::time::Instant::now() >= next_snapshot {
                        self.metadata_dirty = true; self.folders_dirty = true;
                        next_snapshot = tokio::time::Instant::now() + Duration::from_secs(120);
                    }
                    if self.folders_dirty && !matches!(tokio::time::timeout(Duration::from_secs(10), self.refresh_folders(events)).await, Ok(Ok(()))) {
                        events.send(Event::Status("Не удалось обновить папки. Повторим автоматически".into())).await;
                    }
                    if (self.metadata_dirty || !self.dirty_peers.is_empty()) && !matches!(tokio::time::timeout(Duration::from_secs(15), self.refresh_metadata(events)).await, Ok(Ok(()))) {
                        events.send(Event::Status("Не удалось обновить состояние чатов. Повторим автоматически".into())).await;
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
            self.notify_defaults = folders::fetch_notify_defaults(&self.client).await?;
            for index in 0..2 {
                let pins = folders::fetch_pin_order(&self.client, index).await?;
                for (order, id) in pins.into_iter().enumerate() {
                    if let Some(dialog) = self.dialog_cache.get_mut(&id) {
                        dialog.pin_order = order;
                    }
                }
            }
        }
        let items: Vec<_> = self
            .dialog_cache
            .values()
            .filter(|d| all || self.dirty_peers.contains(&d.id))
            .filter_map(|d| self.peers.get(&d.id).map(|p| (*p, d.clone())))
            .collect();
        for chunk in items.chunks(100) {
            let refreshed =
                folders::refresh_dialogs(&self.client, chunk, unix_now(), &self.notify_defaults)
                    .await?;
            for dialog in &refreshed {
                self.dialog_cache.insert(dialog.id, dialog.clone());
            }
            events.send(Event::DialogMetadata(refreshed)).await;
        }
        self.metadata_dirty = false;
        self.dirty_peers.clear();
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
            for _ in 0..50 {
                if self.peers.len() >= 2000 {
                    self.dialogs_done[index] = true;
                    break;
                }
                let Some(dialog) = iter.next().await? else {
                    self.dialogs_done[index] = true;
                    break;
                };
                let Some(mut item) = Dialog::from_telegram(
                    &dialog,
                    unix_now(),
                    self.dialog_cache.len(),
                    &self.notify_defaults,
                ) else {
                    continue;
                };
                item.archived = index == 1;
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
                items.push(item);
                // Dialog previews are display-only; they may be stale and never enter the archive.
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

    async fn command(&mut self, command: Command, events: &mut Events) -> Result<()> {
        match command {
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
                self.dirty_peers.insert(chat);
                self.refresh_metadata(events).await?;
            }
            Command::Open {
                chat,
                request,
                before,
            } if self.ready => {
                let peer = *self.peers.get(&chat).ok_or("Диалог ещё не загружен")?;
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
                while let Some(message) = iter.next().await? {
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
                    self.read(peer, max_id).await?;
                }
            }
            Command::Send { chat, nonce, text } if self.ready => {
                if text.trim().is_empty() || text.chars().count() > 4096 {
                    return Err("Сообщение должно содержать от 1 до 4096 символов".into());
                }
                let peer = *self.peers.get(&chat).ok_or("Диалог ещё не загружен")?;
                let message = self.client.send_message(peer, text.as_str()).await?;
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

    async fn read(&mut self, peer: PeerRef, max_id: i32) -> Result<()> {
        match read_request(self.settings, peer, max_id) {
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
        }
        Ok(())
    }

    async fn history(&self, events: &mut Events) -> Result<()> {
        if let Some(View {
            chat,
            request,
            before,
            next_before,
        }) = self.view
        {
            let messages = self.archive.messages_before(chat, MESSAGE_WINDOW, before)?;
            let next_before = older_cursor(next_before, &messages);
            events
                .send(Event::History {
                    chat,
                    request,
                    messages,
                    next_before,
                })
                .await;
        }
        Ok(())
    }

    async fn update(&mut self, update: Update, events: &mut Events) -> Result<bool> {
        match update {
            Update::NewMessage(message) | Update::MessageEdited(message) => {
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
                        }
                        dialog.name = peer.name().unwrap_or("Диалог").to_owned();
                        events
                            .send(Event::DialogMetadata(vec![dialog.clone()]))
                            .await;
                    } else {
                        // Resolve the authoritative folder/unread state before exposing a new chat.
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
                Ok(refresh)
            }
            Update::Raw(raw) => {
                match folders::metadata_change(&raw.raw) {
                    folders::MetadataChange::Folders => self.folders_dirty = true,
                    folders::MetadataChange::Notifications | folders::MetadataChange::All => {
                        self.metadata_dirty = true
                    }
                    folders::MetadataChange::Peers(ids) => self.dirty_peers.extend(ids),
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
            dirty_peers: HashSet::new(),
            self_id: 0,
            view: None,
            login: None,
            password: None,
            qr_generation: None,
            ready: false,
            bootstrap: false,
            last_acked: None,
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
    }
}

fn message_record(message: &TelegramMessage) -> Result<Message> {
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
            "[Медиа или служебное сообщение — просмотр пока недоступен]".into()
        } else {
            message.text().to_owned()
        },
        deleted: false,
        edits: 0,
    })
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .min(i64::MAX as u64) as i64
}
