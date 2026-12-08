use crate::chat_ui::{archive_row, dialog_row, folder_tab, icon_button, paint_qr, unread_badge};
use crate::media_ui::{
    CatalogState, Picker, PickerAction, TextureCache, TextureKey, Viewer, ViewerAction,
};
use crate::ui_icons::{Icon, Icons};
use ayulite_rust::{
    avatars::Cache as AvatarCache,
    backend::{Backend, Command, Dialog, Event, MediaOrigin, Stage},
    folders::{ChatFolder, Scope, sorted_dialogs},
    media::{CatalogKind, MediaItem, StickerSetInfo},
    model::{Draft, MessageWindow, ReplyDraft},
    policy::Settings,
    profile::Profile,
    qr::{LoginQr, QrFlow},
    theme::{Appearance, Colors, Theme},
};
use eframe::egui::{self, Color32, RichText};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

struct ForwardDialog {
    source: i64,
    id: i32,
    text: String,
    search: String,
    destination: Option<i64>,
    nonce: Option<u64>,
}

struct SharedDialog {
    chat: i64,
    kind: ayulite_rust::profile_info::SharedKind,
    token: u64,
    items: Vec<(ayulite_rust::model::Message, Option<MediaItem>)>,
    next_before: Option<i32>,
    loading: bool,
    error: Option<String>,
}

pub struct App {
    message_search: Option<ayulite_rust::search::State>,
    search_focus: bool,
    pending_location: Option<(u64, i32)>,
    scroll_target: Option<i32>,
    highlighted_message: Option<(i32, Instant)>,
    profile_info: Option<Result<Box<ayulite_rust::profile_info::Info>, String>>,
    profile_loading: bool,
    profile_token: u64,
    shared: Option<SharedDialog>,
    audio: ayulite_rust::audio::Audio,
    pending_voice: Option<MediaItem>,
    forward: Option<ForwardDialog>,
    page_before: Option<i32>,
    next_read: Instant,
    scroll_restore: Option<(f32, i32)>,
    scroll_reset: bool,
    media_items: HashMap<i32, MediaItem>,
    media_textures: TextureCache,
    media_catalogs: HashMap<CatalogKind, CatalogState>,
    sticker_sets: Vec<StickerSetInfo>,
    sets_requested: bool,
    picker: Picker,
    viewer: Viewer,
    viewer_origin: Option<MediaOrigin>,
    revealed_spoilers: HashSet<i64>,
    playback: Option<u64>,
    playback_files: crate::native_media::Files,
    ime_active: bool,
    context: egui::Context,
    appearance: Appearance,
    colors: Colors,
    wallpaper: Option<egui::TextureHandle>,
    avatars: AvatarCache,
    list_transition: Instant,
    chat_transition: Instant,
    info_open: bool,
    backend: Option<Backend>,
    profile: Option<Profile>,
    settings: Settings,
    stage: Stage,
    status: String,
    chat_sync_error: Option<String>,
    fatal: Option<String>,
    busy: usize,
    login: bool,
    phone: String,
    secret: String,
    dialogs: Vec<Dialog>,
    dialogs_done: [bool; 2],
    folders: Vec<ChatFolder>,
    scope: Scope,
    folders_open: bool,
    folder_editor: Option<ChatFolder>,
    pending_folder: Option<i32>,
    folder_search: String,
    icons: Icons,
    qr_flow: QrFlow,
    qr: Option<LoginQr>,
    qr_code: Option<qrcodegen::QrCode>,
    qr_next_poll: Instant,
    qr_error: bool,
    search: String,
    selected: Option<i64>,
    request: u64,
    nonce: u64,
    messages: MessageWindow,
    next_before: Option<i32>,
    drafts: HashMap<i64, Draft>,
    versions: Option<(i64, i32, Vec<String>)>,
    settings_open: bool,
    settings_panel: crate::settings::Panel,
    connection_route: String,
    connection_error: Option<String>,
    logo: egui::TextureHandle,
    started: Instant,
    first_frame: Option<u128>,
    connected: Option<u128>,
    benchmark: Option<Duration>,
    #[cfg(feature = "ui-preview")]
    preview_requested: bool,
}

impl App {
    pub fn new(
        context: &egui::Context,
        root: PathBuf,
        started: Instant,
        benchmark: Option<Duration>,
        invalid: Option<String>,
    ) -> Self {
        if let Ok(font) = std::fs::read("C:\\Windows\\Fonts\\segoeui.ttf") {
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert("system".into(), egui::FontData::from_owned(font).into());
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "system".into());
            for (name, path) in [
                ("symbols", "C:\\Windows\\Fonts\\seguisym.ttf"),
                ("emoji", "C:\\Windows\\Fonts\\seguiemj.ttf"),
            ] {
                if let Ok(data) = std::fs::read(path) {
                    fonts
                        .font_data
                        .insert(name.into(), egui::FontData::from_owned(data).into());
                    fonts
                        .families
                        .entry(egui::FontFamily::Proportional)
                        .or_default()
                        .push(name.into());
                }
            }
            context.set_fonts(fonts);
        }
        let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
            .expect("Bundled icon");
        let logo = context.load_texture(
            "app-logo",
            egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            ),
            Default::default(),
        );
        let settings_panel = crate::settings::Panel::new(context, &logo);
        let icons = Icons::new(context);
        let mut fatal = invalid;
        let profile = if fatal.is_none() {
            match Profile::open(&root) {
                Ok(p) => Some(p),
                Err(error) => {
                    fatal = Some(error.to_string());
                    None
                }
            }
        } else {
            None
        };
        let settings = profile
            .as_ref()
            .map_or_else(Settings::default, |p| p.settings);
        let mut status = String::new();
        let appearance = profile
            .as_ref()
            .map(|p| Appearance::load(&p.root))
            .transpose()
            .unwrap_or_else(|e| {
                status =
                    format!("Не удалось загрузить оформление: {e}. Файл сохранён без изменений");
                None
            })
            .unwrap_or_default();
        appearance.install(context);
        let colors = Colors::new(&appearance.theme);
        let wallpaper = load_wallpaper(context, &appearance.theme);
        let preview =
            cfg!(feature = "ui-preview") && std::env::var_os("AYULITE_PREVIEW_SCREEN").is_some();
        let backend = if let Some(profile) = profile.as_ref().filter(|_| !preview) {
            match Backend::start(profile.root.clone(), settings, context.clone()) {
                Ok(b) => Some(b),
                Err(error) => {
                    fatal = Some(error.to_string());
                    None
                }
            }
        } else {
            None
        };
        #[allow(unused_mut)]
        let mut app = Self {
            message_search: None,
            search_focus: false,
            pending_location: None,
            scroll_target: None,
            highlighted_message: None,
            profile_info: None,
            profile_loading: false,
            profile_token: 0,
            shared: None,
            audio: Default::default(),
            pending_voice: None,
            forward: None,
            page_before: None,
            next_read: Instant::now(),
            scroll_restore: None,
            scroll_reset: true,
            media_items: HashMap::new(),
            media_textures: TextureCache::default(),
            media_catalogs: HashMap::new(),
            sticker_sets: Vec::new(),
            sets_requested: false,
            picker: Picker::default(),
            viewer: Viewer::default(),
            viewer_origin: None,
            revealed_spoilers: HashSet::new(),
            playback: None,
            playback_files: crate::native_media::Files::default(),
            ime_active: false,
            context: context.clone(),
            appearance,
            colors,
            wallpaper,
            avatars: AvatarCache::default(),
            list_transition: Instant::now() - Duration::from_secs(1),
            chat_transition: Instant::now() - Duration::from_secs(1),
            info_open: false,
            backend,
            profile,
            settings,
            stage: Stage::Connecting,
            status,
            chat_sync_error: None,
            fatal,
            busy: 0,
            login: false,
            phone: String::new(),
            secret: String::new(),
            dialogs: Vec::new(),
            dialogs_done: [false, false],
            folders: Vec::new(),
            scope: Scope::All,
            folders_open: false,
            folder_editor: None,
            pending_folder: None,
            folder_search: String::new(),
            icons,
            qr_flow: QrFlow::default(),
            qr: None,
            qr_code: None,
            qr_next_poll: Instant::now(),
            qr_error: false,
            search: String::new(),
            selected: None,
            request: 0,
            nonce: 0,
            messages: MessageWindow::default(),
            next_before: None,
            drafts: HashMap::new(),
            versions: None,
            settings_open: cfg!(feature = "ui-preview"),
            settings_panel,
            connection_route: "Определение сетевого маршрута…".into(),
            connection_error: None,
            logo,
            started,
            first_frame: None,
            connected: None,
            benchmark,
            #[cfg(feature = "ui-preview")]
            preview_requested: false,
        };
        #[cfg(feature = "ui-preview")]
        app.preview_fixture();
        app
    }

    fn send(&mut self, command: Command) -> bool {
        if let Some(backend) = self.backend.as_ref()
            && backend.commands.try_send(command).is_ok()
        {
            self.busy += 1;
            self.status.clear();
            return true;
        }
        self.status = "Клиент занят или соединение закрыто. Повтори действие позже".into();
        false
    }

    fn background(&self, command: Command) -> bool {
        self.backend
            .as_ref()
            .is_some_and(|backend| backend.commands.try_send(command).is_ok())
    }

    fn chat_shortcuts_allowed(&self, context: &egui::Context) -> bool {
        !self.settings_open
            && !self.folders_open
            && self.folder_editor.is_none()
            && self.versions.is_none()
            && self.forward.is_none()
            && self.shared.is_none()
            && self.viewer.item.is_none()
            && !self.picker.open
            && !self.ime_active
            && !(self.info_open && context.content_rect().width() < 1000.0)
            && !(self.message_search.is_some() && context.content_rect().width() < 1000.0)
            && !egui::Popup::is_any_open(context)
            && !context.input(|input| {
                input
                    .events
                    .iter()
                    .any(|event| matches!(event, egui::Event::Ime(_)))
            })
    }

    fn request_media(&mut self, origin: MediaOrigin, item: &MediaItem, token: u64, full: bool) {
        if !self.background(Command::MediaImage {
            origin,
            token,
            full,
        }) {
            let key = if full {
                TextureKey::full(item)
            } else {
                TextureKey::thumbnail(item)
            };
            self.media_textures
                .finish(&self.context, key, token, None, Instant::now());
        }
    }

    fn picker_action(&mut self, chat: i64, action: PickerAction) {
        match action {
            PickerAction::InsertEmoji(emoji) => {
                use egui::{
                    TextBuffer,
                    text::{CCursor, CCursorRange},
                };
                let id = egui::Id::new(("composer-input", chat));
                let mut state = egui::TextEdit::load_state(&self.context, id).unwrap_or_default();
                let draft = self.drafts.entry(chat).or_default();
                let count = draft.text.chars().count();
                let range = state
                    .cursor
                    .char_range()
                    .map(|r| r.as_sorted_char_range())
                    .unwrap_or(count..count);
                let range = range.start.min(count)..range.end.min(count);
                if count - range.len() + emoji.chars().count() <= 4096 {
                    draft.text.delete_char_range(range.clone());
                    draft.text.insert_text(emoji, range.start);
                    state
                        .cursor
                        .set_char_range(Some(CCursorRange::one(CCursor::new(
                            range.start + emoji.chars().count(),
                        ))));
                    state.store(&self.context, id);
                }
            }
            PickerAction::Load(kind) => {
                let state = if self.background(Command::MediaCatalog(kind)) {
                    CatalogState::Loading
                } else {
                    CatalogState::Failed("Нет соединения. Повторите загрузку".into())
                };
                self.media_catalogs.insert(kind, state);
            }
            PickerAction::RefreshSets => {
                self.sets_requested = self.background(Command::StickerSets);
            }
            PickerAction::Thumbnail { item, nonce } => self.request_media(
                MediaOrigin::Catalog {
                    kind: self.picker.catalog,
                    id: item.id,
                },
                &item,
                nonce,
                false,
            ),
            PickerAction::Send { catalog, id } => {
                if self.busy == 0
                    && self.send(Command::SendMedia {
                        chat,
                        origin: MediaOrigin::Catalog { kind: catalog, id },
                        reply_to: self
                            .drafts
                            .get(&chat)
                            .and_then(|d| d.reply.as_ref().map(|r| r.id)),
                    })
                {
                    self.picker.open = false;
                }
            }
        }
    }

    fn play_media(&mut self, origin: MediaOrigin, item: MediaItem) {
        if self.playback.is_some() {
            self.status = "Дождись завершения загрузки".into();
            return;
        }
        let Some(extension) = item.playback_extension() else {
            return;
        };
        if item.kind == ayulite_rust::media::MediaKind::Voice && item.size > 32 * 1024 * 1024 {
            self.status = "Голосовое больше лимита встроенного проигрывателя 32 МиБ".into();
            return;
        }
        match self.playback_files.allocate(extension) {
            Ok(path) => {
                self.nonce = self.nonce.wrapping_add(1);
                let token = self.nonce;
                if self.background(Command::PlayMedia {
                    origin,
                    token,
                    path,
                }) {
                    self.playback = Some(token);
                    self.pending_voice =
                        (item.kind == ayulite_rust::media::MediaKind::Voice).then_some(item);
                    self.status = "Загрузка медиа…".into();
                } else {
                    self.status = "Не удалось начать загрузку. Повтори действие".into();
                }
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    fn media_viewer(&mut self, context: &egui::Context) {
        for action in self.viewer.show(context, &mut self.media_textures) {
            match action {
                ViewerAction::Load { item, nonce } => {
                    if let Some(origin) = self.viewer_origin {
                        self.request_media(origin, &item, nonce, true);
                    }
                }
                ViewerAction::OpenExternal(item) => {
                    if let Some(origin) = self.viewer_origin {
                        self.play_media(origin, item);
                    }
                }
            }
        }
        if self.viewer.item.is_none() {
            self.viewer_origin = None;
        }
    }

    fn set_stage(&mut self, stage: Stage) {
        self.stage = stage;
        self.status.clear();
        self.chat_sync_error = None;
        if stage != Stage::Phone {
            self.cancel_qr();
        }
        if stage == Stage::Connecting {
            self.message_search = None;
            self.search_focus = false;
            self.pending_location = None;
            self.scroll_target = None;
            self.highlighted_message = None;
            self.profile_info = None;
            self.profile_loading = false;
            self.shared = None;
            self.audio = Default::default();
            self.pending_voice = None;
            self.forward = None;
            self.media_items.clear();
            self.media_textures.clear();
            self.media_catalogs.clear();
            self.sticker_sets.clear();
            self.sets_requested = false;
            self.picker.open = false;
            self.viewer.item = None;
            self.viewer_origin = None;
            self.playback = None;
            self.revealed_spoilers.clear();
            self.secret.zeroize();
            self.login = false;
            self.dialogs.clear();
            self.avatars = AvatarCache::default();
            self.info_open = false;
            self.dialogs_done = [false, false];
            self.folders.clear();
            self.scope = Scope::All;
            self.folder_editor = None;
            self.pending_folder = None;
            self.selected = None;
            self.messages.0.clear();
            self.versions = None;
            self.request = self.request.wrapping_add(1);
            self.busy = 0;
        } else {
            self.connection_error = None;
        }
        if stage != Stage::Connecting && self.connected.is_none() {
            self.connected = Some(self.started.elapsed().as_millis());
        }
        if stage == Stage::Ready {
            self.phone.zeroize();
            self.secret.zeroize();
            self.login = false;
        }
    }

    fn receive(&mut self) {
        while let Some(event) = self.backend.as_mut().and_then(|b| b.events.try_recv().ok()) {
            self.handle_event(event);
        }
    }

    fn handle_event(&mut self, event: Event) {
        match event {
            Event::Deleted { channel, ids, keep } => {
                use grammers_session::types::{PeerId, PeerKind};
                let matches_chat = |chat| {
                    PeerId::from_bot_api_dialog_id(chat).is_some_and(|peer| {
                        match (peer.kind(), channel) {
                            (PeerKind::Channel, Some(id)) => peer.bare_id() == Some(id),
                            (PeerKind::User | PeerKind::Chat, None) => true,
                            _ => false,
                        }
                    })
                };
                let affected: HashSet<_> = self
                    .messages
                    .0
                    .iter()
                    .filter(|m| m.channel_id == channel && ids.contains(&m.id))
                    .map(|m| m.id)
                    .collect();
                if keep {
                    for message in &mut self.messages.0 {
                        if affected.contains(&message.id) {
                            message.deleted = true;
                        }
                    }
                } else {
                    self.messages.0.retain(|m| !affected.contains(&m.id));
                    if self.scroll_target.is_some_and(|id| affected.contains(&id)) {
                        self.scroll_target = None;
                    }
                    if self
                        .highlighted_message
                        .is_some_and(|(id, _)| affected.contains(&id))
                    {
                        self.highlighted_message = None;
                    }
                    for (&chat, draft) in &mut self.drafts {
                        if let Some(reply) = draft
                            .reply
                            .as_mut()
                            .filter(|r| matches_chat(chat) && ids.contains(&r.id))
                        {
                            reply.text = "Сообщение удалено".into();
                        }
                    }
                    if self
                        .versions
                        .as_ref()
                        .is_some_and(|(chat, id, _)| matches_chat(*chat) && ids.contains(id))
                    {
                        self.versions = None;
                    }
                    if self
                        .forward
                        .as_ref()
                        .is_some_and(|f| matches_chat(f.source) && ids.contains(&f.id))
                    {
                        self.forward = None;
                    }
                }
                self.media_items.retain(|id, _| !affected.contains(id));
                if let Some(search) = self.message_search.as_mut() {
                    search
                        .items
                        .retain(|m| m.channel_id != channel || !ids.contains(&m.id));
                }
                if let Some(shared) = self.shared.as_mut() {
                    shared
                        .items
                        .retain(|(m, _)| m.channel_id != channel || !ids.contains(&m.id));
                }
            }
            Event::Search {
                chat,
                token,
                result,
            } => {
                if self.selected == Some(chat)
                    && let Some(search) = self.message_search.as_mut()
                {
                    search.accept(chat, token, result);
                }
            }
            Event::Located {
                chat,
                id,
                request,
                result,
            } => {
                if self.selected == Some(chat) && self.pending_location == Some((request, id)) {
                    self.pending_location = None;
                    match result {
                        Ok(location) => {
                            let mut messages = MessageWindow::default();
                            let mut media = HashMap::new();
                            for (message, item) in location
                                .items
                                .into_iter()
                                .take(ayulite_rust::model::MESSAGE_WINDOW)
                            {
                                if message.chat_id == chat {
                                    if let Some(item) = item {
                                        media.insert(message.id, item);
                                    }
                                    messages.upsert(message);
                                }
                            }
                            if messages.0.iter().any(|m| m.id == id) {
                                self.messages = messages;
                                self.media_items = media;
                                self.request = request;
                                self.page_before = Some(id);
                                self.next_before = location.next_before;
                                self.scroll_restore = None;
                                self.scroll_reset = false;
                                self.scroll_target = Some(id);
                                self.highlighted_message = Some((id, Instant::now()));
                                self.media_textures.clear_full();
                                self.viewer.item = None;
                                self.viewer_origin = None;
                                self.revealed_spoilers.clear();
                                self.status.clear();
                            } else {
                                self.status = "Сообщение не найдено в загруженной истории".into();
                            }
                        }
                        Err(error) => self.status = error,
                    }
                }
            }
            Event::Profile {
                chat,
                token,
                result,
            } => {
                if self.selected == Some(chat) && self.profile_token == token {
                    self.profile_loading = false;
                    self.profile_info = Some(result);
                }
            }
            Event::Shared {
                chat,
                token,
                items,
                next_before,
            } => {
                if let Some(shared) = self
                    .shared
                    .as_mut()
                    .filter(|s| s.chat == chat && s.token == token)
                {
                    shared.loading = false;
                    match items {
                        Ok(items) => {
                            for item in items {
                                if !shared.items.iter().any(|(m, _)| m.id == item.0.id) {
                                    shared.items.push(item);
                                }
                            }
                            if shared.items.len() > 150 {
                                shared.items.drain(..shared.items.len() - 150);
                            }
                            shared.next_before = next_before;
                            shared.error = None;
                        }
                        Err(error) => shared.error = Some(error),
                    }
                }
            }
            Event::Forwarded { nonce } => {
                if self
                    .forward
                    .as_ref()
                    .is_some_and(|f| f.nonce == Some(nonce))
                {
                    self.forward = None;
                    self.status = "Сообщение переслано".into();
                }
            }
            Event::MediaSent { chat, reply_to } => {
                if let Some(draft) = self.drafts.get_mut(&chat)
                    && draft.reply.as_ref().map(|r| r.id) == reply_to
                {
                    draft.reply = None;
                }
            }
            Event::ChatSync(error) => self.chat_sync_error = error,
            Event::MessageMedia {
                chat,
                request,
                items,
            } => {
                if self.selected == Some(chat) && self.request == request {
                    if self.page_before.is_none() {
                        self.media_items.clear();
                    }
                    self.media_items
                        .extend(items.into_iter().take(ayulite_rust::model::MESSAGE_WINDOW));
                    self.media_items
                        .retain(|id, _| self.messages.0.iter().any(|m| m.id == *id));
                }
            }
            Event::MediaImage {
                item,
                token,
                full,
                image,
            } => {
                let key = if full {
                    TextureKey::full(&item)
                } else {
                    TextureKey::thumbnail(&item)
                };
                self.media_textures
                    .finish(&self.context, key, token, image, Instant::now());
            }
            Event::MediaCatalog { kind, result } => {
                if matches!(kind, CatalogKind::StickerSet(_)) {
                    self.media_catalogs.retain(|key, _| {
                        !matches!(key, CatalogKind::StickerSet(_)) || *key == kind
                    });
                }
                self.media_catalogs.insert(
                    kind,
                    match result {
                        Ok(items) => CatalogState::Ready(items),
                        Err(error) => CatalogState::Failed(error),
                    },
                );
            }
            Event::StickerSets(result) => match result {
                Ok(sets) => self.sticker_sets = sets,
                Err(error) => self.status = error,
            },
            Event::Playback { token, result } => {
                if self.playback == Some(token) {
                    self.playback = None;
                    let voice = self.pending_voice.take();
                    match result.and_then(|path| {
                        if let Some(voice) = voice {
                            self.audio.play(
                                &self.context,
                                path,
                                voice.id,
                                voice.kind.label().into(),
                                voice.duration_seconds.unwrap_or(0.0) as f32,
                            )
                        } else {
                            crate::native_media::open(&path).map_err(|e| e.to_string())
                        }
                    }) {
                        Ok(()) => self.status.clear(),
                        Err(error) => self.status = error,
                    }
                }
            }
            Event::Avatar { chat, photo, bytes } => {
                let current = self
                    .dialogs
                    .iter()
                    .find(|d| d.id == chat)
                    .and_then(|d| d.photo_id);
                self.avatars
                    .finish(&self.context, (chat, photo), current, bytes, Instant::now());
            }
            Event::Stage(stage) => self.set_stage(stage),
            Event::Status(status) => self.status = status,
            Event::Network { route, error } => {
                if !route.is_empty() {
                    self.connection_route = route;
                }
                if error.is_some() {
                    self.connection_error = error;
                }
            }
            Event::Finished => {
                self.busy = self.busy.saturating_sub(1);
                if self.busy == 0
                    && let Some(f) = self.forward.as_mut()
                {
                    f.nonce = None;
                }
                if self.busy == 0 {
                    self.pending_folder = None;
                }
            }
            Event::Qr(qr) => self.accept_qr(qr),
            Event::QrCheck { generation } => {
                if self.qr_flow.accepts(generation) {
                    self.qr_next_poll = Instant::now();
                }
            }
            Event::QrPassword { generation } => {
                if self.qr_flow.accepts(generation) {
                    self.set_stage(Stage::Password);
                    self.login = true;
                }
            }
            Event::QrError { generation } => {
                if self.qr_flow.accepts(generation) {
                    self.qr_error = true;
                    self.qr = None;
                    self.qr_code = None;
                    self.status = "Не удалось получить QR-код. Подожди и повтори вход или используй номер телефона".into();
                }
            }
            Event::FolderSaved(folder) => {
                if self.pending_folder == Some(folder.id) {
                    self.folder_editor = None;
                }
                if let Some(old) = self.folders.iter_mut().find(|f| f.id == folder.id) {
                    *old = *folder;
                } else {
                    self.folders.push(*folder);
                }
            }
            Event::FolderDeleted(id) => {
                self.folders.retain(|f| f.id != id);
                if self.scope == Scope::Custom(id) {
                    self.scope = Scope::All;
                }
            }
            Event::Folders(folders) => {
                self.folders = folders;
                if let Scope::Custom(id) = self.scope
                    && !self.folders.iter().any(|f| f.id == id)
                {
                    self.scope = Scope::All;
                }
            }
            Event::DialogMetadata(items) => merge_dialogs(&mut self.dialogs, items),
            Event::Fatal(error) => {
                self.fatal = Some(error);
                self.busy = 0;
            }
            Event::Dialogs {
                items,
                archived,
                done,
            } => {
                self.dialogs_done[usize::from(archived)] |= done;
                merge_dialogs(&mut self.dialogs, items);
            }
            Event::History {
                chat,
                request,
                messages,
                next_before,
            } => {
                if self.selected == Some(chat) && self.request == request {
                    self.next_before = next_before;
                    if self.page_before.is_some() {
                        self.messages
                            .prepend(messages.into_iter().filter(|m| m.chat_id == chat));
                    } else {
                        self.messages.0.clear();
                        for message in messages {
                            if message.chat_id == chat {
                                self.messages.upsert(message);
                            }
                        }
                    }
                }
            }
            Event::Sent {
                chat,
                nonce,
                success,
            } => {
                if let Some(draft) = self.drafts.get_mut(&chat) {
                    draft.finish(nonce, success);
                }
            }
            Event::Edits { chat, id, versions } => {
                if self.selected == Some(chat) {
                    self.versions = Some((chat, id, versions));
                }
            }
        }
    }

    fn open(&mut self, chat: i64, before: Option<i32>) {
        let older = self.selected == Some(chat) && before.is_some();
        if self.selected != Some(chat) {
            self.profile_info = None;
            self.profile_loading = false;
            self.shared = None;
            self.chat_transition = Instant::now();
        }
        self.nonce = self.nonce.wrapping_add(1);
        let request = self.nonce;
        if self.send(Command::Open {
            chat,
            request,
            before,
        }) {
            if self.selected != Some(chat) {
                self.close_message_search();
            }
            self.pending_location = None;
            self.scroll_target = None;
            self.highlighted_message = None;
            if !older {
                self.media_items.clear();
            }
            self.media_textures.clear_full();
            self.viewer.item = None;
            self.viewer_origin = None;
            self.picker.open = false;
            self.revealed_spoilers.clear();
            self.selected = Some(chat);
            self.request = request;
            self.page_before = before;
            self.next_read = Instant::now();
            if !older {
                self.messages.0.clear();
                self.scroll_restore = None;
                self.scroll_reset = true;
            }
            self.next_before = None;
            self.versions = None;
        }
    }

    fn open_message_search(&mut self) {
        let Some(chat) = self.selected else {
            return;
        };
        if self
            .message_search
            .as_ref()
            .is_none_or(|search| search.chat != chat)
        {
            self.close_message_search();
            self.message_search = Some(ayulite_rust::search::State::new(chat));
        }
        self.info_open = false;
        self.picker.open = false;
        self.search_focus = true;
    }

    fn close_message_search(&mut self) {
        if self.message_search.take().is_some() {
            self.background(Command::CancelSearch);
        }
        self.search_focus = false;
    }

    fn search_messages(&mut self, before: Option<i32>) {
        self.nonce = self.nonce.wrapping_add(1);
        let token = self.nonce;
        let Some(search) = self.message_search.as_mut() else {
            return;
        };
        let query = match search.begin(token, before) {
            Ok(query) => query,
            Err(error) => {
                search.error = Some(error);
                return;
            }
        };
        let chat = search.chat;
        if !self.background(Command::Search {
            chat,
            query,
            before,
            token,
        }) && let Some(search) = self.message_search.as_mut()
        {
            search.accept(
                chat,
                token,
                Err("Не удалось начать поиск. Повтори запрос".into()),
            );
        }
    }

    fn jump_to_message(&mut self, id: i32) {
        let Some(chat) = self.selected.filter(|_| id > 0) else {
            return;
        };
        let local = self.messages.0.iter().any(|m| m.id == id);
        self.nonce = self.nonce.wrapping_add(1);
        let request = self.nonce;
        if self.background(Command::Locate {
            chat,
            id,
            request,
            local,
        }) {
            self.pending_location = Some((request, id));
            if local {
                self.scroll_restore = None;
                self.scroll_reset = false;
                self.scroll_target = Some(id);
                self.highlighted_message = Some((id, Instant::now()));
            }
        } else {
            self.status = "Не удалось перейти к сообщению. Повтори действие".into();
        }
    }

    fn message_search_ui(&mut self, context: &egui::Context) {
        let Some(search) = self.message_search.as_mut() else {
            return;
        };
        let c = self.colors;
        let mut close = false;
        let mut submit = false;
        let mut edited = false;
        let mut next = None;
        let mut jump = None;
        let ime = self.ime_active
            || context.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))));
        let focus = std::mem::take(&mut self.search_focus);
        let mut contents = |ui: &mut egui::Ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Поиск сообщений").strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui
                        .button("×")
                        .on_hover_text("Закрыть поиск · Escape")
                        .clicked();
                });
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 66.0).max(64.0);
                let response = ui.add_sized(
                    [width, 32.0],
                    egui::TextEdit::singleline(&mut search.query)
                        .id(egui::Id::new("message-search"))
                        .return_key((!ime).then_some(egui::KeyboardShortcut::new(
                            egui::Modifiers::NONE,
                            egui::Key::Enter,
                        )))
                        .hint_text("Найти в переписке")
                        .char_limit(ayulite_rust::search::QUERY_LIMIT),
                );
                if focus {
                    response.request_focus();
                }
                edited = response.changed();
                submit =
                    !ime && response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                submit |= ui.button("Найти").clicked();
            });
            ui.add_space(6.0);
            if search.loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Ищем в истории Telegram…");
                });
            } else if let Some(error) = &search.error {
                ui.label(RichText::new(error).color(c.secondary));
                if ui.button("Повторить").clicked() {
                    if search.before.is_some() {
                        next = search.before;
                    } else {
                        submit = true;
                    }
                }
            } else if search.searched && search.items.is_empty() {
                ui.label(RichText::new("Ничего не найдено").color(c.secondary));
            } else if !search.searched {
                ui.label(
                    RichText::new("Введи текст и нажми Enter")
                        .small()
                        .color(c.secondary),
                );
            } else {
                ui.label(
                    RichText::new(format!("Показано: {}", search.items.len()))
                        .small()
                        .color(c.secondary),
                );
            }
            let height = (context.content_rect().height() - 220.0)
                .max(120.0)
                .min((ui.available_height() - 38.0).max(120.0));
            egui::ScrollArea::vertical()
                .id_salt(("message-search-results", search.chat, search.query.as_str()))
                .max_height(height)
                .show_rows(ui, 88.0, search.items.len(), |ui, range| {
                    for message in &search.items[range] {
                        if crate::chat_ui::search_result_row(ui, message).clicked() {
                            jump = Some(message.id);
                        }
                    }
                });
            if let Some(before) = search.next_before
                && ui
                    .add_enabled(!search.loading, egui::Button::new("Ещё результаты"))
                    .clicked()
            {
                next = Some(before);
            }
        };
        if context.content_rect().width() >= 1000.0 {
            egui::SidePanel::right("message-search-panel")
                .exact_width(294.0)
                .resizable(false)
                .frame(egui::Frame::new().fill(c.panel).inner_margin(12))
                .show(context, |ui| contents(ui));
        } else {
            let result = egui::Modal::new(egui::Id::new("message-search-modal"))
                .frame(
                    egui::Frame::new()
                        .fill(c.panel)
                        .inner_margin(16)
                        .corner_radius(8),
                )
                .show(context, |ui| {
                    ui.set_width((context.content_rect().width() - 72.0).clamp(240.0, 480.0));
                    contents(ui);
                });
            close |= result.backdrop_response.clicked()
                || result.response.should_close()
                || (!ime && result.should_close());
        }
        if edited {
            self.nonce = self.nonce.wrapping_add(1);
            let cancel = search.loading;
            search.invalidate(self.nonce);
            if cancel {
                self.background(Command::CancelSearch);
            }
        }
        if close {
            self.close_message_search();
            return;
        }
        if submit {
            self.search_messages(None);
        } else if let Some(before) = next {
            self.search_messages(Some(before));
        }
        if let Some(id) = jump {
            self.jump_to_message(id);
            if context.content_rect().width() < 1000.0 {
                self.close_message_search();
            }
        }
    }

    fn cancel_qr(&mut self) {
        self.qr_flow.cancel();
        self.qr = None;
        self.qr_code = None;
        self.qr_error = false;
    }

    fn accept_qr(&mut self, qr: LoginQr) {
        if self.stage != Stage::Phone || !self.qr_flow.accepts(qr.generation) || qr.expired() {
            return;
        }
        if let Ok(code) = qrcodegen::QrCode::encode_text(qr.uri(), qrcodegen::QrCodeEcc::Medium) {
            self.qr_code = Some(code);
            self.qr_next_poll = Instant::now() + qr.remaining();
            self.qr = Some(qr);
            self.qr_error = false;
        } else {
            self.qr_error = true;
            self.status = "Не удалось отрисовать QR-код".into();
        }
    }

    fn start_qr(&mut self) {
        self.cancel_qr();
        self.secret.zeroize();
        self.login = true;
        let generation = self.qr_flow.start();
        self.send(Command::Qr { generation });
        self.qr_next_poll = Instant::now() + Duration::from_secs(60);
    }

    fn welcome(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(((ui.available_height() - 460.0) * 0.4).max(16.0));
            if self.stage == Stage::Connecting {
                ui.image((self.logo.id(), egui::vec2(104.0, 104.0)));
                ui.add_space(24.0);
                ui.heading("Подключение к Telegram");
                ui.add_space(16.0);
                ui.spinner();
                ui.label(
                    RichText::new(&self.connection_route)
                        .small()
                        .color(self.colors.secondary),
                );
                if let Some(error) = &self.connection_error {
                    ui.add_space(10.0);
                    ui.add(
                        egui::Label::new(RichText::new(error).color(self.colors.secondary)).wrap(),
                    );
                }
                ui.add_space(16.0);
                if ui.button("Повторить подключение").clicked()
                    && let Some(backend) = &self.backend
                {
                    backend.reconnect();
                }
                if ui.link("Настройки соединения").clicked() {
                    self.settings_panel.page = crate::settings::Page::Connection;
                    self.settings_open = true;
                }
            } else if self.qr_flow.generation().is_some() && self.stage == Stage::Phone {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(204.0, 204.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 8, Color32::WHITE);
                if let Some(qr) = &self.qr
                    && !qr.expired()
                    && let Some(code) = &self.qr_code
                {
                    paint_qr(ui.painter(), code, rect.shrink(12.0));
                } else {
                    ui.put(
                        rect,
                        egui::Label::new(
                            RichText::new(if self.qr_error {
                                "QR недоступен"
                            } else {
                                "Загрузка QR…"
                            })
                            .color(self.colors.history),
                        ),
                    );
                }
                ui.add_space(26.0);
                ui.label(RichText::new("Быстрый вход по QR-коду").size(22.0).strong());
                ui.add_space(20.0);
                egui::Frame::new().show(ui, |ui| {
                    ui.set_max_width(320.0);
                    ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                        for (n, text) in [
                            ("1", "Открой Telegram на телефоне"),
                            ("2", "Перейди в Настройки → Устройства"),
                            (
                                "3",
                                "Нажми «Подключить устройство» и наведи камеру на QR-код",
                            ),
                        ] {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(n).color(self.colors.accent).strong());
                                ui.label(text);
                            });
                            ui.add_space(6.0);
                        }
                    });
                });
                ui.add_space(16.0);
                if self.qr_error
                    && ui
                        .add_enabled(self.busy == 0, egui::Button::new("Получить новый QR-код"))
                        .clicked()
                {
                    self.start_qr();
                }
                if ui.link("ВХОД ПО НОМЕРУ ТЕЛЕФОНА").clicked() {
                    self.cancel_qr();
                    self.secret.zeroize();
                }
                if !self.qr_error
                    && let Some(generation) = self.qr_flow.generation()
                {
                    if self.busy == 0 && Instant::now() >= self.qr_next_poll {
                        self.send(Command::Qr { generation });
                        self.qr_next_poll = Instant::now() + Duration::from_secs(60);
                    }
                    ui.ctx().request_repaint_after(Duration::from_millis(250));
                }
            } else if !self.login {
                ui.image((self.logo.id(), egui::vec2(128.0, 128.0)));
                ui.add_space(30.0);
                ui.label(RichText::new("AyuLite").size(30.0).strong());
                ui.add_space(12.0);
                ui.label(
                    RichText::new("Telegram на вашем компьютере").color(self.colors.secondary),
                );
                ui.add_space(32.0);
                if ui
                    .add_sized(
                        [260.0, 46.0],
                        egui::Button::new("НАЧАТЬ ОБЩЕНИЕ").fill(self.colors.out_bg),
                    )
                    .clicked()
                {
                    self.start_qr();
                }
                ui.add_space(14.0);
                if ui.link("Войти по номеру телефона").clicked() {
                    self.login = true;
                }
            } else {
                ui.image((self.logo.id(), egui::vec2(88.0, 88.0)));
                ui.add_space(24.0);
                let title = match self.stage {
                    Stage::Phone => "Ваш номер телефона",
                    Stage::Code => "Введите код",
                    _ => "Облачный пароль",
                };
                ui.label(RichText::new(title).size(24.0).strong());
                ui.add_space(12.0);
                ui.label(
                    RichText::new(match self.stage {
                        Stage::Phone => "Укажите номер с кодом страны",
                        Stage::Code => "Код отправлен в приложение Telegram",
                        _ => "Двухэтапная проверка включена для этого аккаунта",
                    })
                    .color(self.colors.secondary),
                );
                ui.add_space(24.0);
                ui.scope(|ui| {
                    ui.set_max_width(320.0);
                    let response = if self.stage == Stage::Phone {
                        ui.add_sized(
                            [320.0, 42.0],
                            egui::TextEdit::singleline(&mut self.phone)
                                .hint_text("+7 999 123 45 67")
                                .char_limit(32),
                        )
                    } else {
                        ui.add_sized(
                            [320.0, 42.0],
                            egui::TextEdit::singleline(&mut self.secret)
                                .password(true)
                                .hint_text(if self.stage == Stage::Code {
                                    "Код"
                                } else {
                                    "Пароль"
                                })
                                .char_limit(256),
                        )
                    };
                    ui.add_space(18.0);
                    let submit = ui
                        .add_enabled(
                            self.busy == 0,
                            egui::Button::new("ДАЛЕЕ")
                                .fill(self.colors.out_bg)
                                .min_size(egui::vec2(320.0, 44.0)),
                        )
                        .clicked()
                        || (response.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            && self.busy == 0);
                    if submit {
                        let command = match self.stage {
                            Stage::Phone => Command::Phone(Zeroizing::new(
                                self.phone.chars().filter(|c| !c.is_whitespace()).collect(),
                            )),
                            Stage::Code => {
                                Command::Code(Zeroizing::new(std::mem::take(&mut self.secret)))
                            }
                            _ => {
                                Command::Password(Zeroizing::new(std::mem::take(&mut self.secret)))
                            }
                        };
                        self.send(command);
                    }
                    ui.add_space(18.0);
                    if self.stage == Stage::Phone {
                        if ui.link("Быстрый вход по QR-коду").clicked() {
                            self.start_qr();
                        }
                    } else if ui
                        .add_enabled(
                            self.busy == 0,
                            egui::Button::new("Другой способ входа").frame(false),
                        )
                        .clicked()
                    {
                        self.stage = Stage::Phone;
                        self.secret.zeroize();
                    }
                });
            }
        });
    }

    fn sidebar(&mut self, context: &egui::Context) {
        let c = self.colors;
        let mut chosen_scope = None;
        let mut edit = None;
        let mut selection = None;
        let mut command = None;
        let mut folder_change = None;
        let own = self.dialogs.iter().find(|d| d.saved_messages).cloned();
        egui::SidePanel::left("dialogs")
            .resizable(true)
            .default_width(341.0)
            .width_range(250.0..=450.0)
            .frame(egui::Frame::new().fill(c.panel))
            .show(context, |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(8, 9))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if self.scope == Scope::Archive {
                                if icon_button(
                                    ui,
                                    &self.icons,
                                    Icon::Back,
                                    "Назад из архива",
                                    egui::vec2(34.0, 35.0),
                                )
                                .clicked()
                                {
                                    chosen_scope = Some(Scope::All);
                                }
                            } else {
                                let menu = icon_button(
                                    ui,
                                    &self.icons,
                                    Icon::Menu,
                                    "Меню",
                                    egui::vec2(34.0, 35.0),
                                );
                                egui::Popup::menu(&menu).show(|ui| {
                                    if ui.button("Настройки").clicked() {
                                        self.settings_panel.page = crate::settings::Page::Main;
                                        self.settings_open = true;
                                        ui.close();
                                    }
                                    if ui.button("Настройки чатов").clicked() {
                                        self.settings_panel.page =
                                            crate::settings::Page::Appearance;
                                        self.settings_open = true;
                                        ui.close();
                                    }
                                    if ui.button("Папки с чатами").clicked() {
                                        self.folders_open = true;
                                        ui.close();
                                    }
                                });
                            }
                            let search_width = (ui.available_width()
                                - if own.is_some() { 36.0 } else { 0.0 })
                            .max(40.0);
                            ui.scope(|ui| {
                                ui.visuals_mut().widgets.inactive.corner_radius = 18.into();
                                ui.visuals_mut().widgets.hovered.corner_radius = 18.into();
                                ui.visuals_mut().widgets.active.corner_radius = 18.into();
                                ui.add_sized(
                                    [search_width, 35.0],
                                    egui::TextEdit::singleline(&mut self.search)
                                        .id(egui::Id::new("dialog-search"))
                                        .hint_text(if self.scope == Scope::Archive {
                                            "Поиск в архиве"
                                        } else {
                                            "Поиск"
                                        })
                                        .char_limit(256)
                                        .margin(egui::Margin::symmetric(14, 7))
                                        .background_color(c.search),
                                )
                                .on_hover_text("Поиск по загруженным чатам · Ctrl+K");
                            });
                            if let Some(own) = &own {
                                let response = ui
                                    .add(
                                        egui::Button::new("")
                                            .frame(false)
                                            .min_size(egui::vec2(30.0, 35.0)),
                                    )
                                    .on_hover_text("Избранное");
                                response.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::WidgetType::Button,
                                        ui.is_enabled(),
                                        "Избранное",
                                    )
                                });
                                let texture = visible_avatar(
                                    &mut self.avatars,
                                    self.backend.as_ref(),
                                    context,
                                    own,
                                );
                                crate::chat_ui::avatar(
                                    ui,
                                    own,
                                    response.rect.center(),
                                    13.0,
                                    texture,
                                );
                                if response.clicked() {
                                    selection = Some(own.id);
                                }
                            }
                        });
                    });
                if self.scope != Scope::Archive && !self.folders.is_empty() {
                    egui::ScrollArea::horizontal()
                        .id_salt("folder-tabs")
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                if folder_tab(
                                    ui,
                                    "Все",
                                    self.scope == Scope::All,
                                    unread_badge(self.dialogs.iter().filter(|d| !d.archived)),
                                )
                                .clicked()
                                {
                                    chosen_scope = Some(Scope::All);
                                }
                                for folder in &self.folders {
                                    let response = folder_tab(
                                        ui,
                                        &folder.title,
                                        self.scope == Scope::Custom(folder.id),
                                        unread_badge(
                                            self.dialogs.iter().filter(|d| folder.contains(d)),
                                        ),
                                    );
                                    if response.clicked() {
                                        chosen_scope = Some(Scope::Custom(folder.id));
                                    }
                                    response.context_menu(|ui| {
                                        if self.busy == 0 && ui.button("Изменить папку").clicked()
                                        {
                                            edit = Some(folder.clone());
                                            ui.close();
                                        }
                                    });
                                }
                            });
                        });
                }
                if self.scope == Scope::All
                    && self.search.is_empty()
                    && archive_row(
                        ui,
                        &self.icons,
                        "",
                        unread_badge(self.dialogs.iter().filter(|d| d.archived)),
                    )
                    .clicked()
                {
                    chosen_scope = Some(Scope::Archive);
                }
                let query = self.search.to_lowercase();
                let dialogs = sorted_dialogs(&self.dialogs, self.scope, &self.folders)
                    .into_iter()
                    .filter(|d| query.is_empty() || d.name.to_lowercase().contains(&query))
                    .collect::<Vec<_>>();
                let done = match self.scope {
                    Scope::All => self.dialogs_done[0],
                    Scope::Archive => self.dialogs_done[1],
                    Scope::Custom(_) => self.dialogs_done.iter().all(|d| *d),
                };
                if !done {
                    egui::TopBottomPanel::bottom("more-dialogs")
                        .frame(egui::Frame::new().fill(c.panel))
                        .show_inside(ui, |ui| {
                            if ui
                                .add_enabled(
                                    self.busy == 0,
                                    egui::Button::new("Загрузить ещё")
                                        .frame(false)
                                        .min_size(egui::vec2(ui.available_width(), 34.0)),
                                )
                                .clicked()
                            {
                                command = Some(Command::Dialogs);
                            }
                        });
                }
                if dialogs.is_empty() {
                    ui.add_space(28.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            egui::RichText::new(if !query.is_empty() {
                                "Ничего не найдено"
                            } else if done {
                                "Здесь пока нет чатов"
                            } else {
                                "Загрузка чатов…"
                            })
                            .color(c.secondary),
                        );
                    });
                }
                let progress = self
                    .appearance
                    .motion
                    .progress(self.list_transition.elapsed());
                if progress < 1.0 {
                    context.request_repaint();
                }
                ui.set_opacity(progress);
                egui::ScrollArea::vertical()
                    .id_salt(("dialog-list", self.scope))
                    .auto_shrink([false, false])
                    .show_rows(ui, 62.0, dialogs.len(), |ui, range| {
                        for dialog in &dialogs[range] {
                            let texture = visible_avatar(
                                &mut self.avatars,
                                self.backend.as_ref(),
                                context,
                                dialog,
                            );
                            let response = dialog_row(
                                ui,
                                &self.icons,
                                dialog,
                                self.selected == Some(dialog.id),
                                texture,
                            );
                            if response.clicked() {
                                selection = Some(dialog.id);
                            }
                            response.context_menu(|ui| {
                                if self.busy != 0 {
                                    ui.label("Дождись завершения действия");
                                    return;
                                }
                                if ui
                                    .button(if dialog.archived {
                                        "Вернуть из архива"
                                    } else {
                                        "В архив"
                                    })
                                    .clicked()
                                {
                                    command = Some(Command::Archive {
                                        chat: dialog.id,
                                        archived: !dialog.archived,
                                    });
                                    ui.close();
                                }
                                ui.menu_button("Добавить в папку", |ui| {
                                    for folder in &self.folders {
                                        if ui.button(&folder.title).clicked() {
                                            let mut changed = folder.clone();
                                            changed.exclude.retain(|id| *id != dialog.id);
                                            if !changed.include.contains(&dialog.id) {
                                                changed.include.push(dialog.id);
                                            }
                                            folder_change = Some(changed);
                                            ui.close();
                                        }
                                    }
                                    if self.folders.is_empty() {
                                        ui.label("Сначала создай папку");
                                    }
                                });
                                if let Scope::Custom(id) = self.scope
                                    && let Some(folder) = self.folders.iter().find(|f| f.id == id)
                                    && ui.button("Убрать из этой папки").clicked()
                                {
                                    let mut changed = folder.clone();
                                    changed.include.retain(|id| *id != dialog.id);
                                    changed.pinned.retain(|id| *id != dialog.id);
                                    if !changed.exclude.contains(&dialog.id) {
                                        changed.exclude.push(dialog.id);
                                    }
                                    folder_change = Some(changed);
                                    ui.close();
                                }
                            });
                        }
                    });
            });
        if let Some(scope) = chosen_scope
            && self.scope != scope
        {
            self.scope = scope;
            self.search.clear();
            self.list_transition = Instant::now();
        }
        if let Some(folder) = edit {
            self.folder_editor = Some(folder);
        }
        if let Some(chat) = selection {
            self.open(chat, None);
        }
        if let Some(command) = command {
            self.send(command);
        }
        if let Some(folder) = folder_change {
            self.send(Command::SaveFolder(Box::new(folder)));
        }
    }

    fn chat(&mut self, context: &egui::Context) {
        let Some(chat) = self.selected else {
            egui::CentralPanel::default().show(context, |ui| {
                ui.centered_and_justified(|ui| {
                    ui.label(
                        RichText::new("Выбери диалог слева")
                            .size(22.0)
                            .color(self.colors.secondary),
                    );
                });
            });
            return;
        };
        if self.info_open {
            self.close_message_search();
        }
        if let Some((_, started)) = self.highlighted_message {
            if started.elapsed() >= Duration::from_secs(2) {
                self.highlighted_message = None;
            } else {
                context.request_repaint_after(
                    Duration::from_secs(2).saturating_sub(started.elapsed()),
                );
            }
        }
        self.message_search_ui(context);
        self.contact_info(context);
        let mut archive_action = None;
        let mut search_action = false;
        egui::TopBottomPanel::top("chat-header")
            .exact_height(54.0)
            .frame(
                egui::Frame::new()
                    .fill(self.colors.panel)
                    .inner_margin(egui::Margin::symmetric(20, 6)),
            )
            .show(context, |ui| {
                ui.horizontal(|ui| {
                    let dialog = self.dialogs.iter().find(|d| d.id == chat);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if ui
                            .add(
                                egui::Label::new(
                                    RichText::new(dialog.map_or("Диалог", |d| d.name.as_str()))
                                        .size(13.5)
                                        .strong(),
                                )
                                .sense(egui::Sense::click()),
                            )
                            .on_hover_text("Информация о чате")
                            .clicked()
                        {
                            self.info_open = !self.info_open;
                        }
                        ui.label(
                            RichText::new(if self.pending_location.is_some() {
                                "Переходим к сообщению…"
                            } else if dialog.is_some_and(|d| d.archived) {
                                "В архиве"
                            } else {
                                dialog.map_or("", |d| d.status.as_str())
                            })
                            .size(13.0)
                            .color(self.colors.secondary),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let more = icon_button(
                            ui,
                            &self.icons,
                            Icon::More,
                            "Действия с чатом",
                            egui::vec2(36.0, 40.0),
                        );
                        egui::Popup::menu(&more).show(|ui| {
                            if ui.button("Информация о чате").clicked() {
                                self.info_open = !self.info_open;
                                ui.close();
                            }
                            if self.busy != 0 {
                                ui.label("Дождись завершения действия");
                                return;
                            }
                            if let Some(dialog) = dialog
                                && ui
                                    .button(if dialog.archived {
                                        "Вернуть из архива"
                                    } else {
                                        "В архив"
                                    })
                                    .clicked()
                            {
                                archive_action = Some(!dialog.archived);
                                ui.close();
                            }
                        });
                        if icon_button(
                            ui,
                            &self.icons,
                            Icon::Search,
                            "Поиск в переписке · Ctrl+F",
                            egui::vec2(36.0, 40.0),
                        )
                        .clicked()
                        {
                            search_action = true;
                        }
                    });
                });
            });
        if search_action {
            self.open_message_search();
        }
        if let Some(archived) = archive_action {
            self.send(Command::Archive { chat, archived });
        }
        let mut picker_anchor = egui::Rect::NOTHING;
        let mut latest_action = false;
        egui::TopBottomPanel::bottom("composer")
            .frame(
                egui::Frame::new()
                    .fill(self.colors.composer)
                    .inner_margin(egui::Margin::symmetric(6, 2)),
            )
            .show(context, |ui| {
                let mut send = false;
                if self.page_before.is_some() {
                    ui.horizontal(|ui| ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        latest_action = ui.add_enabled(
                            self.busy == 0,
                            egui::Button::new("К последним").frame(false).small(),
                        ).clicked();
                    }));
                }
                if let Some(reply) = self.drafts.get(&chat).and_then(|d| d.reply.clone()) {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("Ответ: {}", reply.author)).color(self.colors.accent));
                        ui.label(RichText::new(&reply.text).small());
                        if ui.small_button("×").on_hover_text("Отменить ответ").clicked() { self.drafts.entry(chat).or_default().reply = None; }
                    });
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.add_enabled_ui(false, |ui| {
                        icon_button(
                            ui,
                            &self.icons,
                            Icon::Attach,
                            "Вложения пока недоступны",
                            egui::vec2(36.0, 42.0),
                        );
                    });
                    let available = (ui.available_width() - 82.0).max(100.0);
                    let shortcuts_allowed=self.chat_shortcuts_allowed(context);
                    let draft = self.drafts.entry(chat).or_default();
                    let composer_id=egui::Id::new(("composer-input",chat));
                    let send_key=shortcuts_allowed
                        && context.memory(|memory| memory.has_focus(composer_id))
                        && context.input_mut(|input| {
                            let mut send=false;
                            input.events.retain(|event| {
                                let matched=matches!(event,egui::Event::Key {key:egui::Key::Enter,pressed:true,modifiers,..} if !modifiers.shift && !modifiers.alt);
                                send|=matched;
                                !matched
                            });
                            send
                        });
                    ui.add_sized(
                        [available, 36.0],
                        egui::TextEdit::multiline(&mut draft.text)
                            .id(composer_id)
                            .return_key(egui::KeyboardShortcut::new(egui::Modifiers::SHIFT,egui::Key::Enter))
                            .hint_text("Сообщение…")
                            .desired_rows(1)
                            .char_limit(4096)
                            .frame(false)
                            .margin(egui::Margin::symmetric(6, 8)),
                    );
                    send |= send_key;
                    let emoji_button=icon_button(
                            ui,
                            &self.icons,
                            Icon::Emoji,
                            "Эмодзи, стикеры и GIF",
                            egui::vec2(34.0, 42.0),
                        );
                    picker_anchor=emoji_button.rect;
                    if emoji_button.clicked() {self.picker.open = !self.picker.open;}
                    ui.add_enabled_ui(!draft.pending() && !draft.text.trim().is_empty(), |ui| {
                        send |= icon_button(
                            ui,
                            &self.icons,
                            Icon::Send,
                            "Отправить · Enter, перенос строки · Shift+Enter",
                            egui::vec2(38.0, 42.0),
                        )
                        .clicked();
                    });
                });
                if send {
                    self.nonce = self.nonce.wrapping_add(1);
                    let nonce = self.nonce;
                    let reply_to = self.drafts.get(&chat).and_then(|d| d.reply.as_ref().map(|r| r.id));
                    if let Some(text) = self.drafts.get_mut(&chat).and_then(|d| d.begin(nonce))
                        && !self.send(Command::Send { chat, nonce, text, reply_to })
                    {
                        self.drafts
                            .get_mut(&chat)
                            .expect("existing draft")
                            .finish(nonce, false);
                    }
                }
            });
        if latest_action {
            self.open(chat, None);
        }
        if self.audio.status().id != 0 {
            egui::TopBottomPanel::bottom("voice-playback")
                .show(context, |ui| self.audio.controls(ui));
        }
        if self.picker.open && !self.settings_open && self.viewer.item.is_none() {
            if self.picker.tab == crate::media_ui::PickerTab::Stickers && !self.sets_requested {
                self.sets_requested = self.background(Command::StickerSets);
            }
            let actions = self.picker.show(
                context,
                picker_anchor,
                &self.media_catalogs,
                &self.sticker_sets,
                &mut self.media_textures,
            );
            for action in actions {
                self.picker_action(chat, action);
            }
        }
        let c = self.colors;
        let progress = self
            .appearance
            .motion
            .progress(self.chat_transition.elapsed());
        if progress < 1.0 {
            context.request_repaint();
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(c.history)
                    .inner_margin(egui::Margin::symmetric(10, 8)),
            )
            .show(context, |ui| {
                paint_wallpaper(ui, self.wallpaper.as_ref(), self.appearance.theme.tiled);
                let mut older = None;
                let mut edits = None;
                let mut reply_action = None;
                let mut forward_action = None;
                let mut jump_action = None;
                let group = self.dialogs.iter().find(|d| d.id == chat).is_some_and(|d| matches!(d.kind, ayulite_rust::folders::DialogKind::Group | ayulite_rust::folders::DialogKind::Community));
                let mut media_requests = Vec::new();
                let mut view_media = None;
                let mut voice_media = None;
                let max_width = (ui.available_width() * 0.8).clamp(100.0, 520.0);
                let available_height = ui.available_height();
                let read_outbox = self
                    .dialogs
                    .iter()
                    .find(|d| d.id == chat)
                    .map_or(0, |d| d.read_outbox_max);
                let jobs = self
                    .messages
                    .0
                    .iter()
                    .map(|message| {
                        let has_media = self.media_items.contains_key(&message.id);
                        let body = if has_media
                            && (message.text.starts_with("[Медиа или служебное")
                                || self.media_items.get(&message.id).is_some_and(|item| {
                                    message.text == format!("[{}]", item.kind.label())
                                })) {
                            ""
                        } else {
                            message.text.as_str()
                        };
                        let mut job = crate::chat_ui::message_job_with_text(
                            message,
                            c,
                            message.id <= read_outbox,
                            body,
                        );
                        job.wrap.max_width = self.media_items.get(&message.id).map_or(max_width-22.0,|item|media_tile_size(item,max_width-22.0).x);
                        job
                    })
                    .collect::<Vec<_>>();
                let mut height =
                    jobs.iter()
                        .zip(self.messages.0.iter())
                        .map(|(job, message)| {
                            ui.painter().layout_job(job.clone()).size().y
                                + 15.0
                                + if group && !message.outgoing {20.0} else {0.0}
                                + if message.presentation.forwarded_from.is_some() {18.0} else {0.0}
                                + if message.presentation.reply_to.is_some() {48.0} else {0.0}
                                + if message.deleted {20.0} else {0.0}
                                + if message.edits>0 {24.0} else {0.0}
                                + self.media_items.get(&message.id).map_or(0.0, |item| {
                                    media_tile_size(item, max_width - 22.0).y + 5.0 + if item.is_image() {0.0} else {20.0}
                                })
                        })
                        .sum::<f32>();
                let mut date=None;
                let mut side=None;
                for message in &self.messages.0 {
                    let current=crate::chat_ui::display_date(message.timestamp);
                    if date.as_ref()!=Some(&current) {height+=37.0;date=Some(current);}
                    if side.is_some_and(|last|last!=message.outgoing) {height+=5.0;}
                    side=Some(message.outgoing);
                }
                if self.next_before.is_some() || self.busy>0 {height+=26.0;}
                let mut last_side = None;
                let mut last_date = None;
                let mut first_y=None;
                let mut restored_y=None;
                let mut target_found=false;
                let reset=self.scroll_reset;
                self.scroll_reset=false;
                let scroll = egui::ScrollArea::vertical()
                    .id_salt(("history", chat))
                    .stick_to_bottom(self.page_before.is_none() && self.scroll_target.is_none())
                    .animated(!reset && self.appearance.motion != ayulite_rust::theme::Motion::Off)
                    .auto_shrink([false, false]);
                let scroll = scroll
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.set_opacity(progress);
                        if self.next_before.is_some() || self.busy > 0 {
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(
                                        self.busy == 0 && self.next_before.is_some(),
                                        egui::Button::new("Предыдущие сообщения")
                                            .frame(false)
                                            .small(),
                                    )
                                    .clicked()
                                {
                                    older = self.next_before;
                                }
                                if self.busy > 0 {
                                    ui.spinner();
                                }
                            });
                        }
                        if self.messages.0.is_empty() && self.busy == 0 {
                            ui.centered_and_justified(|ui| {
                                ui.label(
                                    RichText::new(
                                        "В этой части истории пока нет сохранённых сообщений",
                                    )
                                    .color(c.secondary),
                                );
                            });
                        }
                        if height < available_height {
                            ui.add_space((available_height - height - 12.0).max(0.0));
                        }
                        for (message, job) in self.messages.0.iter().zip(jobs) {
                            let date = crate::chat_ui::display_date(message.timestamp);
                            if last_date.as_ref() != Some(&date) {
                                ui.add_space(7.0);
                                let font=egui::FontId::proportional(12.0);
                                let width=ui.painter().layout_no_wrap(date.clone(),font.clone(),c.secondary).size().x+20.0;
                                let (row,_)=ui.allocate_exact_size(egui::vec2(ui.available_width(),22.0),egui::Sense::hover());
                                let pill=egui::Rect::from_center_size(row.center(),egui::vec2(width,22.0));
                                ui.painter().rect_filled(pill,12,c.panel.gamma_multiply(0.8));
                                ui.painter().text(pill.center(),egui::Align2::CENTER_CENTER,&date,font,c.secondary);
                                ui.add_space(5.0);
                                last_date = Some(date);
                            }
                            if last_side.is_some_and(|side| side != message.outgoing) {
                                ui.add_space(5.0);
                            }
                            last_side = Some(message.outgoing);
                            if first_y.is_none() {first_y=Some(ui.cursor().top());}
                            if self.scroll_restore.is_some_and(|(_,id)|id==message.id) {restored_y=Some(ui.cursor().top());}
                            let row = ui.push_id(message.id, |ui| {
                                ui.with_layout(
                                    egui::Layout::top_down(if message.outgoing {
                                        egui::Align::RIGHT
                                    } else {
                                        egui::Align::LEFT
                                    }),
                                    |ui| {
                                        egui::Frame::new()
                                            .fill(if message.outgoing { c.out_bg } else { c.in_bg })
                                            .stroke(if self.highlighted_message.is_some_and(|(id,_)|id == message.id) {egui::Stroke::new(1.5_f32,c.accent)} else {egui::Stroke::NONE})
                                            .corner_radius(14)
                                            .inner_margin(egui::Margin::symmetric(11, 6))
                                            .show(ui, |ui| {
                                                ui.set_max_width(max_width - 22.0);
                                                if group && !message.outgoing {
                                                    ui.label(RichText::new(if message.presentation.sender.is_empty() {"Участник"} else {&message.presentation.sender}).strong().color(c.accent));
                                                }
                                                if let Some(from) = &message.presentation.forwarded_from {
                                                    ui.label(RichText::new(if from == "Пересланное сообщение" { from.clone() } else { format!("Переслано от {from}") }).small().color(c.accent));
                                                }
                                                if let Some(id) = message.presentation.reply_to {
                                                    let parent = self.messages.0.iter().find(|m| m.id == id && message.presentation.reply_chat.is_none_or(|peer|peer == chat));
                                                    let heading = parent.map_or("Ответ на сообщение", |m| m.presentation.sender.as_str());
                                                    let excerpt = parent.map_or_else(|| format!("Сообщение №{id}"), |m| m.text.chars().take(140).collect());
                                                    let quote = egui::Frame::new().fill(c.history.gamma_multiply(0.5)).inner_margin(5).show(ui, |ui| {
                                                        ui.label(RichText::new(heading).small().strong().color(c.accent));
                                                        ui.label(RichText::new(excerpt).small());
                                                    });
                                                    if message.presentation.reply_chat.is_none_or(|peer|peer == chat) {
                                                        if ui.interact(quote.response.rect,ui.id().with(("reply-link",id)),egui::Sense::click())
                                                            .on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Перейти к сообщению").clicked() {jump_action=Some(id);}
                                                    } else {quote.response.on_hover_text("Ответ из другого чата: переход пока недоступен");}
                                                }
                                                if let Some(item) =
                                                    self.media_items.get(&message.id)
                                                {
                                                    let tile =
                                                        media_tile_size(item, max_width - 22.0);
                                                    ui.set_max_width(tile.x);
                                                    let (rect, response) = ui.allocate_exact_size(
                                                        tile,
                                                        egui::Sense::click(),
                                                    );
                                                    let spoiler = item.spoiler
                                                        && !self
                                                            .revealed_spoilers
                                                            .contains(&item.id);
                                                    let key = TextureKey::thumbnail(item);
                                                    if !spoiler && item.kind == ayulite_rust::media::MediaKind::Voice {
                                                        ui.painter().rect_filled(rect,8,c.history.gamma_multiply(0.5));
                                                        ui.painter().text(rect.center(),egui::Align2::CENTER_CENTER,"▶ Слушать голосовое",egui::FontId::proportional(14.0),c.accent);
                                                    } else if ui.is_rect_visible(rect) {
                                                        if !spoiler
                                                            && let Some((id, size)) = self
                                                                .media_textures
                                                                .get(key, Instant::now())
                                                        {
                                                            crate::media_ui::paint_fit(
                                                                ui.painter(),
                                                                id,
                                                                size,
                                                                rect,
                                                            );
                                                        } else {
                                                            ui.painter().rect_filled(
                                                                rect,
                                                                8,
                                                                c.history.gamma_multiply(0.7),
                                                            );
                                                            ui.painter().text(
                                                                rect.center(),
                                                                egui::Align2::CENTER_CENTER,
                                                                if spoiler {
                                                                    "Нажмите, чтобы открыть спойлер"
                                                                } else if !item.emoji.is_empty() {
                                                                    &item.emoji
                                                                } else {
                                                                    item.kind.label()
                                                                },
                                                                egui::FontId::proportional(16.0),
                                                                c.secondary,
                                                            );
                                                            if !spoiler
                                                                && let Some(token) = self
                                                                    .media_textures
                                                                    .request(key, Instant::now())
                                                            {
                                                                media_requests.push((
                                                                    MediaOrigin::Message {
                                                                        chat,
                                                                        id: message.id,
                                                                    },
                                                                    item.clone(),
                                                                    token,
                                                                ));
                                                            }
                                                        }
                                                    }
                                                    response.widget_info(|| {
                                                        egui::WidgetInfo::labeled(
                                                            egui::WidgetType::Button,
                                                            ui.is_enabled(),
                                                            format!(
                                                                "Открыть {}",
                                                                item.kind.label()
                                                            ),
                                                        )
                                                    });
                                                    if !spoiler && matches!(item.kind,ayulite_rust::media::MediaKind::Video|ayulite_rust::media::MediaKind::Animation) {
                                                        ui.painter().circle_filled(rect.center(),19.0,Color32::from_black_alpha(130));
                                                        ui.painter().text(rect.center(),egui::Align2::CENTER_CENTER,"▶",egui::FontId::proportional(22.0),Color32::WHITE);
                                                    }
                                                    if response.clicked() {
                                                        if spoiler {
                                                            self.revealed_spoilers.insert(item.id);
                                                        } else if item.kind == ayulite_rust::media::MediaKind::Voice {
                                                            voice_media=Some((MediaOrigin::Message {chat,id:message.id},item.clone()));
                                                        } else {
                                                            view_media = Some((
                                                                MediaOrigin::Message {
                                                                    chat,
                                                                    id: message.id,
                                                                },
                                                                item.clone(),
                                                            ));
                                                        }
                                                    }
                                                    if !item.is_image() {
                                                        ui.label(
                                                            RichText::new(&item.name)
                                                                .small()
                                                                .color(c.secondary),
                                                        );
                                                    }
                                                }
                                                ui.add(
                                                    egui::Label::new(job).wrap().selectable(true),
                                                )
                                                .context_menu(|ui| {
                                                    if ui.add_enabled(!message.deleted, egui::Button::new("Ответить")).clicked() {
                                                        reply_action = Some(ReplyDraft { id: message.id, author: message.presentation.sender.clone(), text: message.text.chars().take(120).collect() });
                                                        ui.close();
                                                    }
                                                    if ui.add_enabled(!message.deleted, egui::Button::new("Переслать")).clicked() {
                                                        forward_action = Some((message.id, message.text.chars().take(180).collect::<String>()));
                                                        ui.close();
                                                    }
                                                    if ui
                                                        .add_enabled(
                                                            !message.text.is_empty(),
                                                            egui::Button::new("Копировать"),
                                                        )
                                                        .clicked()
                                                    {
                                                        ui.ctx().copy_text(message.text.clone());
                                                        ui.close();
                                                    }
                                                });
                                                if message.deleted {
                                                    ui.label(
                                                        RichText::new(
                                                            "Удалено · сохранено локально",
                                                        )
                                                        .small()
                                                        .color(c.secondary),
                                                    );
                                                }
                                                if message.edits > 0
                                                    && ui
                                                        .small_button(format!(
                                                            "Правки: {}",
                                                            message.edits
                                                        ))
                                                        .clicked()
                                                {
                                                    edits = Some(message.id);
                                                }
                                            });
                                    },
                                );
                            });
                            if self.scroll_target == Some(message.id) {
                                ui.scroll_to_rect(row.response.rect,Some(egui::Align::Center));
                                target_found=true;
                            }
                        }
                        if reset {ui.scroll_to_cursor(Some(egui::Align::BOTTOM));}
                    });
                if let Some(reply) = reply_action {
                    self.drafts.entry(chat).or_default().reply = Some(reply);
                    context.memory_mut(|m|m.request_focus(egui::Id::new(("composer-input",chat))));
                }
                if let Some((id, text)) = forward_action {
                    self.forward = Some(ForwardDialog { source: chat, id, text, search: String::new(), destination: None, nonce: None });
                }
                let jump_requested=jump_action.is_some();
                if let Some(id)=jump_action {self.jump_to_message(id);older=None;}
                if target_found {self.scroll_target=None;}
                let at_bottom = scroll.state.offset.y + scroll.inner_rect.height() >= scroll.content_size.y - 8.0;
                let scrolling_up = context.input(|i| i.raw_scroll_delta.y > 0.0);
                if !jump_requested && self.pending_location.is_none() && scrolling_up && scroll.state.offset.y < 80.0 && self.busy == 0 && self.next_before.is_some() {
                    older = self.next_before;
                }
                if self.page_before.is_none() && self.pending_location.is_none() && !target_found && self.scroll_target.is_none() && at_bottom && !self.settings.ghost && self.chat_shortcuts_allowed(context)
                    && context.input(|i|i.viewport().focused == Some(true)) && Instant::now() >= self.next_read
                    && self.dialogs.iter().any(|d|d.id == chat && (d.unread > 0 || d.unread_mark))
                    && let Some(max_id) = self.messages.0.iter().filter(|m|!m.deleted).map(|m|m.id).max()
                    && self.background(Command::ReadVisible { chat, max_id }) {
                    self.next_read = Instant::now() + Duration::from_secs(3);
                }
                if let Some((old_y,first))=self.scroll_restore
                    && self.messages.0.first().is_some_and(|m|m.id<first) {
                    let mut state=scroll.state;
                    // Anchor the old first row even when the 300-row window drops its newest rows.
                    state.offset.y=restored_y.map_or(0.0,|y|(state.offset.y+y-old_y).max(0.0));
                    state.store(context,scroll.id);
                    self.scroll_restore=None;
                    context.request_repaint();
                }
                if let Some(before) = older {
                    if let Some(first) = self.messages.0.first() {
                        self.scroll_restore = Some((first_y.unwrap_or(scroll.inner_rect.top()),first.id));
                    }
                    self.open(chat, Some(before));
                }
                if let Some(id) = edits {
                    self.send(Command::Edits { chat, id });
                }
                for (origin, item, token) in media_requests {
                    self.request_media(origin, &item, token, false);
                }
                if let Some((origin, item)) = view_media {
                    self.viewer_origin = Some(origin);
                    self.viewer.item = Some(item);
                }
                if let Some((origin,item))=voice_media {self.play_media(origin,item);}
            });
    }

    fn open_shared(
        &mut self,
        chat: i64,
        kind: ayulite_rust::profile_info::SharedKind,
        before: Option<i32>,
    ) {
        self.nonce = self.nonce.wrapping_add(1);
        let token = self.nonce;
        let items = if before.is_some() {
            self.shared
                .take()
                .filter(|s| s.chat == chat && s.kind == kind)
                .map_or(Vec::new(), |s| s.items)
        } else {
            Vec::new()
        };
        let loading = self.background(Command::Shared {
            chat,
            kind,
            before,
            token,
        });
        self.shared = Some(SharedDialog {
            chat,
            kind,
            token,
            items,
            next_before: before,
            loading,
            error: (!loading).then(|| "Не удалось начать загрузку. Повтори".into()),
        });
    }

    fn shared_ui(&mut self, context: &egui::Context) {
        let Some(shared) = self.shared.as_mut() else {
            return;
        };
        let mut close = false;
        let mut next = false;
        let mut open = None;
        let mut requests = Vec::new();
        let result = egui::Modal::new(egui::Id::new("shared-media")).show(context, |ui| {
            ui.set_width((context.content_rect().width() - 72.0).clamp(240.0, 620.0));
            ui.horizontal(|ui| {
                ui.heading(shared.kind.label());
                close = ui.button("Закрыть").clicked();
            });
            egui::ScrollArea::vertical()
                .id_salt(("shared-items", shared.chat, shared.kind))
                .max_height((context.content_rect().height() - 190.0).max(120.0))
                .show_rows(ui, 92.0, shared.items.len(), |ui, range| {
                    for (message, item) in &shared.items[range] {
                        ui.push_id(message.id, |ui| {
                            ui.horizontal(|ui| {
                                if let Some(item) = item {
                                    let (rect, response) = ui.allocate_exact_size(
                                        egui::vec2(100.0, 78.0),
                                        egui::Sense::click(),
                                    );
                                    let key = TextureKey::thumbnail(item);
                                    let spoiler =
                                        item.spoiler && !self.revealed_spoilers.contains(&item.id);
                                    if !spoiler
                                        && let Some((id, size)) =
                                            self.media_textures.get(key, Instant::now())
                                    {
                                        crate::media_ui::paint_fit(ui.painter(), id, size, rect);
                                    } else {
                                        ui.painter().rect_filled(rect, 6, self.colors.in_bg);
                                        ui.painter().text(
                                            rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            if spoiler {
                                                "Спойлер"
                                            } else if item.kind
                                                == ayulite_rust::media::MediaKind::Voice
                                            {
                                                "▶"
                                            } else {
                                                item.kind.label()
                                            },
                                            egui::FontId::proportional(14.0),
                                            self.colors.accent,
                                        );
                                        if ui.is_rect_visible(rect)
                                            && !spoiler
                                            && item.kind != ayulite_rust::media::MediaKind::Voice
                                            && let Some(token) =
                                                self.media_textures.request(key, Instant::now())
                                        {
                                            requests.push((
                                                MediaOrigin::Message {
                                                    chat: shared.chat,
                                                    id: message.id,
                                                },
                                                item.clone(),
                                                token,
                                            ));
                                        }
                                    }
                                    if response.clicked() && spoiler {
                                        self.revealed_spoilers.insert(item.id);
                                    } else if response.clicked() {
                                        open = Some((
                                            MediaOrigin::Message {
                                                chat: shared.chat,
                                                id: message.id,
                                            },
                                            item.clone(),
                                        ));
                                    }
                                }
                                ui.vertical(|ui| {
                                    if let Some(item) = item {
                                        ui.label(&item.name);
                                    }
                                    ui.add(
                                        egui::Label::new(
                                            message.text.chars().take(180).collect::<String>(),
                                        )
                                        .wrap()
                                        .selectable(true),
                                    );
                                    ui.label(
                                        egui::RichText::new(crate::chat_ui::display_date(
                                            message.timestamp,
                                        ))
                                        .small()
                                        .color(self.colors.secondary),
                                    );
                                    if let Some(url) = message.text.split_whitespace().find(|s| {
                                        s.starts_with("https://") || s.starts_with("http://")
                                    }) {
                                        ui.hyperlink_to(
                                            "Открыть ссылку",
                                            url.trim_end_matches(['.', ',', ')', ']']),
                                        );
                                    }
                                });
                            })
                        });
                    }
                });
            if shared.loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Загрузка…");
                });
            } else if shared.items.is_empty() && shared.error.is_none() {
                ui.label("В этом разделе пока нет сообщений");
            }
            if let Some(error) = &shared.error {
                ui.label(error);
                next = ui.button("Повторить").clicked();
            } else if shared.next_before.is_some() && !shared.loading {
                next = ui.button("Загрузить ещё").clicked();
            }
        });
        let (chat, kind, before) = (shared.chat, shared.kind, shared.next_before);
        if close || (result.should_close() && self.viewer.item.is_none()) {
            self.shared = None;
            return;
        }
        for (origin, item, token) in requests {
            self.request_media(origin, &item, token, false);
        }
        if let Some((origin, item)) = open {
            if item.kind == ayulite_rust::media::MediaKind::Voice {
                self.play_media(origin, item);
            } else {
                self.viewer_origin = Some(origin);
                self.viewer.item = Some(item);
            }
        }
        if next {
            self.open_shared(chat, kind, before);
        }
    }

    fn forward_ui(&mut self, context: &egui::Context) {
        let Some(forward) = self.forward.as_mut() else {
            return;
        };
        let mut confirm = None;
        let mut close = false;
        let response = egui::Modal::new(egui::Id::new("forward-message")).show(context, |ui| {
            ui.set_width((context.content_rect().width() - 70.0).clamp(240.0, 420.0));
            ui.heading("Переслать сообщение");
            ui.label(&forward.text);
            ui.add(egui::TextEdit::singleline(&mut forward.search).hint_text("Кому переслать"));
            let query = forward.search.to_lowercase();
            egui::ScrollArea::vertical()
                .max_height(280.0)
                .show(ui, |ui| {
                    for dialog in self
                        .dialogs
                        .iter()
                        .filter(|d| d.name.to_lowercase().contains(&query))
                    {
                        ui.selectable_value(
                            &mut forward.destination,
                            Some(dialog.id),
                            &dialog.name,
                        );
                    }
                });
            ui.horizontal(|ui| {
                close = ui
                    .add_enabled(forward.nonce.is_none(), egui::Button::new("Отмена"))
                    .clicked();
                if ui
                    .add_enabled(
                        forward.destination.is_some() && forward.nonce.is_none() && self.busy == 0,
                        egui::Button::new("Переслать"),
                    )
                    .clicked()
                {
                    confirm = forward.destination;
                }
                if forward.nonce.is_some() {
                    ui.spinner();
                }
            });
        });
        if close || (response.should_close() && forward.nonce.is_none()) {
            self.forward = None;
            return;
        }
        if let Some(destination) = confirm {
            let forward = self.forward.as_ref().expect("open forward dialog");
            let (source, id) = (forward.source, forward.id);
            self.nonce = self.nonce.wrapping_add(1);
            let nonce = self.nonce;
            if self.send(Command::Forward {
                source,
                id,
                destination,
                nonce,
            }) {
                self.forward.as_mut().expect("open forward dialog").nonce = Some(nonce);
            }
        }
    }

    fn contact_info(&mut self, context: &egui::Context) {
        let Some(dialog) = self
            .dialogs
            .iter()
            .find(|d| Some(d.id) == self.selected)
            .cloned()
        else {
            return;
        };
        let c = self.colors;
        if self.info_open && self.profile_info.is_none() && !self.profile_loading {
            self.nonce = self.nonce.wrapping_add(1);
            let token = self.nonce;
            if self.background(Command::Profile {
                chat: dialog.id,
                token,
            }) {
                self.profile_loading = true;
                self.profile_token = token;
            } else {
                self.profile_info =
                    Some(Err("Не удалось запросить профиль. Нажми «Обновить»".into()));
            }
        }
        let texture = if self.info_open {
            visible_avatar(&mut self.avatars, self.backend.as_ref(), context, &dialog)
        } else {
            None
        };
        let mut close = false;
        let mut refresh = false;
        let mut category = None;
        let mut contents = |ui: &mut egui::Ui| {
            ui.set_min_width(260.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close |= ui
                        .button("×")
                        .on_hover_text("Закрыть информацию о чате")
                        .clicked();
                })
            });
            ui.add_space(12.0);
            ui.vertical_centered(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(88.0), egui::Sense::hover());
                crate::chat_ui::avatar(ui, &dialog, r.center(), 44.0, texture);
                ui.add_space(12.0);
                ui.label(RichText::new(&dialog.name).size(15.0).strong());
                ui.label(RichText::new(&dialog.status).size(13.0).color(c.secondary));
                ui.add_space(24.0);
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt(("profile-fields", dialog.id))
                .show(ui, |ui| {
                    if self.profile_loading {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Загрузка профиля…");
                        });
                    }
                    if let Some(Err(error)) = &self.profile_info {
                        ui.label(error);
                    }
                    if let Some(Ok(info)) = &self.profile_info {
                        egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(20, 12))
                            .show(ui, |ui| {
                                for (label, value) in [
                                    ("Телефон", info.phone.as_deref()),
                                    ("Имя пользователя", info.username.as_deref()),
                                    (
                                        "О себе",
                                        (!info.about.is_empty()).then_some(info.about.as_str()),
                                    ),
                                    ("День рождения", info.birthday.as_deref()),
                                    ("Личный канал", info.personal_channel.as_deref()),
                                ] {
                                    if let Some(value) = value {
                                        ui.add(egui::Label::new(value).wrap().selectable(true));
                                        ui.label(RichText::new(label).small().color(c.secondary));
                                        ui.add_space(16.0);
                                    }
                                }
                                ui.add(egui::Label::new(dialog.id.to_string()).selectable(true));
                                ui.label(RichText::new("ID").small().color(c.secondary));
                                if let Some(count) = info.members {
                                    ui.label(format!("{count} участников"));
                                }
                                if let Some(count) = info.gifts.filter(|n| *n > 0) {
                                    ui.label(format!("Подарки: {count}"));
                                }
                            });
                        ui.separator();
                        for (kind, count) in &info.counters {
                            if *count > 0
                                && ui
                                    .add(
                                        egui::Button::new(format!(
                                            "{}{count}  {}",
                                            if info.counters_inexact { "≈" } else { "" },
                                            kind.label()
                                        ))
                                        .frame(false)
                                        .min_size(egui::vec2(ui.available_width(), 36.0)),
                                    )
                                    .clicked()
                            {
                                category = Some(*kind);
                            }
                        }
                        if let Some(error) = &info.counter_error {
                            ui.label(RichText::new(error).small().color(c.secondary));
                        }
                        if info.common_count > 0 {
                            ui.collapsing(
                                format!("{} общих групп", info.common_count),
                                |ui| {
                                    for name in &info.common_groups {
                                        ui.label(name);
                                    }
                                    if let Some(error) = &info.common_error {
                                        ui.label(error);
                                    } else if info.common_groups.len() < info.common_count as usize
                                    {
                                        ui.label(format!(
                                            "Показаны первые {} групп",
                                            info.common_groups.len()
                                        ));
                                    }
                                },
                            );
                        }
                    }
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(20, 16))
                        .show(ui, |ui| {
                            ui.label(RichText::new("Уведомления").color(c.accent));
                            ui.label(if dialog.muted {
                                "Без звука"
                            } else {
                                "Включены"
                            });
                            refresh = ui.button("Обновить профиль").clicked();
                        });
                    ui.add_space(20.0);
                    ui.label(RichText::new("Расположение").color(c.accent));
                    ui.label(if dialog.archived {
                        "В архиве"
                    } else {
                        "Все чаты"
                    });
                });
        };
        if context.content_rect().width() >= 1000.0 {
            egui::SidePanel::right("contact-info")
                .exact_width(294.0)
                .resizable(false)
                .frame(egui::Frame::new().fill(c.panel).inner_margin(12))
                .show_animated(context, self.info_open, |ui| contents(ui));
        } else if self.info_open {
            let response = egui::Modal::new(egui::Id::new("contact-info-modal"))
                .frame(
                    egui::Frame::new()
                        .fill(c.panel)
                        .inner_margin(16)
                        .corner_radius(8),
                )
                .show(context, |ui| contents(ui));
            close |= response.should_close();
        }
        if close {
            self.info_open = false;
        }
        if refresh {
            self.profile_info = None;
            self.profile_loading = false;
        }
        if let Some(kind) = category {
            self.open_shared(dialog.id, kind, None);
        }
    }

    fn new_folder(&mut self) {
        let id = (2..=255).find(|id| !self.folders.iter().any(|f| f.id == *id));
        if let Some(id) = id {
            self.folder_editor = Some(ChatFolder {
                id,
                ..Default::default()
            });
            self.folder_search.clear();
        } else {
            self.status = "Достигнут предел папок".into();
        }
    }

    fn folder_dialogs(&mut self, context: &egui::Context) {
        let mut edit = None;
        let mut create = false;
        if self.folders_open && self.folder_editor.is_none() {
            let response = egui::Modal::new(egui::Id::new("folders-manager"))
                .frame(
                    egui::Frame::new()
                        .fill(self.colors.panel)
                        .corner_radius(8)
                        .inner_margin(20),
                )
                .show(context, |ui| {
                    ui.set_width(400.0_f32.min(context.content_rect().width() - 72.0));
                    ui.horizontal(|ui| {
                        ui.heading("Папки с чатами");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("×").clicked() {
                                self.folders_open = false;
                            }
                        });
                    });
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new("Папки синхронизируются с другими клиентами Telegram")
                            .size(14.0)
                            .color(self.colors.secondary),
                    );
                    ui.add_space(16.0);
                    egui::ScrollArea::vertical()
                        .max_height((context.content_rect().height() - 270.0).max(100.0))
                        .show(ui, |ui| {
                            for folder in &self.folders {
                                if ui
                                    .add_sized(
                                        [ui.available_width(), 44.0],
                                        egui::Button::new(&folder.title).frame(false),
                                    )
                                    .clicked()
                                {
                                    edit = Some(folder.clone());
                                }
                            }
                        });
                    ui.add_space(12.0);
                    create = ui
                        .add_sized(
                            [ui.available_width(), 42.0],
                            egui::Button::new("Создать папку").fill(self.colors.out_bg),
                        )
                        .clicked();
                    if ui
                        .add_enabled(
                            self.busy == 0,
                            egui::Button::new("Обновить папки").frame(false),
                        )
                        .clicked()
                    {
                        self.send(Command::RefreshFolders);
                    }
                });
            if response.should_close() {
                self.folders_open = false;
            }
        }
        if create {
            self.new_folder();
        }
        if let Some(folder) = edit {
            self.folder_editor = Some(folder);
            self.folder_search.clear();
        }
        let Some(mut folder) = self.folder_editor.take() else {
            return;
        };
        let mut keep = true;
        let mut save = false;
        let mut delete = false;
        let response=egui::Modal::new(egui::Id::new("folder-editor")).frame(egui::Frame::new().fill(self.colors.panel).corner_radius(8).inner_margin(20)).show(context,|ui| {
            ui.set_width(400.0_f32.min(context.content_rect().width()-72.0));
            ui.horizontal(|ui| { ui.heading(if self.folders.iter().any(|f| f.id == folder.id) {"Изменить папку"} else {"Новая папка"}); ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui| { if ui.button("×").clicked() {keep=false;} }); });
            ui.add_space(12.0);
            let editable = folder.editable() && self.busy == 0;
            if !folder.editable() { ui.label("Общая папка: просмотр доступен, редактирование пока не перенесено"); }
            ui.add_enabled_ui(editable,|ui| {
                ui.label(RichText::new("Название папки").color(self.colors.accent));
                ui.add(egui::TextEdit::singleline(&mut folder.title).char_limit(12).hint_text("Например, Работа").desired_width(f32::INFINITY));
            });
            ui.add_space(12.0);
            egui::ScrollArea::vertical().id_salt("folder-editor-content").max_height((context.content_rect().height()-260.0).max(100.0)).show(ui,|ui| {
                ui.add_enabled_ui(editable,|ui| {
                    ui.label(RichText::new("Включённые типы чатов").color(self.colors.accent));
                    ui.horizontal_wrapped(|ui| { ui.checkbox(&mut folder.contacts,"Контакты"); ui.checkbox(&mut folder.non_contacts,"Не из контактов"); ui.checkbox(&mut folder.groups,"Группы"); ui.checkbox(&mut folder.broadcasts,"Каналы"); ui.checkbox(&mut folder.bots,"Боты"); });
                    ui.add_space(8.0); ui.label(RichText::new("Исключить").color(self.colors.accent));
                    ui.checkbox(&mut folder.exclude_muted,"Без уведомлений"); ui.checkbox(&mut folder.exclude_read,"Прочитанные"); ui.checkbox(&mut folder.exclude_archived,"Архивированные");
                    ui.add_space(12.0); ui.label(RichText::new("Добавить отдельные чаты").color(self.colors.accent));
                    ui.add(egui::TextEdit::singleline(&mut self.folder_search).hint_text("Найти чат").char_limit(128).desired_width(f32::INFINITY));
                    let query=self.folder_search.to_lowercase();
                    for dialog in &self.dialogs {
                        if !query.is_empty() && !dialog.name.to_lowercase().contains(&query) {continue;}
                        let mut included=folder.include.contains(&dialog.id) || folder.pinned.contains(&dialog.id);
                        if ui.checkbox(&mut included, &dialog.name).changed() {
                            folder.include.retain(|id| *id != dialog.id);
                            if included { folder.include.push(dialog.id); folder.exclude.retain(|id| *id != dialog.id); }
                            else { folder.pinned.retain(|id| *id != dialog.id); }
                        }
                    }
                    if !self.dialogs_done.iter().all(|d| *d) { ui.label(RichText::new("В списке только загруженные чаты. Остальные участники существующей папки сохранятся").small().color(self.colors.secondary)); }
                    if !folder.exclude.is_empty() { ui.label(RichText::new(format!("Явных исключений: {}. Убрать чат можно через его контекстное меню",folder.exclude.len())).small().color(self.colors.secondary)); }
                });
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                save = ui.add_enabled(editable && !folder.title.trim().is_empty(),egui::Button::new("Сохранить").fill(self.colors.out_bg)).clicked();
                if self.folders.iter().any(|f| f.id == folder.id) { delete = ui.add_enabled(editable,egui::Button::new("Удалить папку").frame(false)).clicked(); }
                if ui.button("Отмена").clicked() {keep=false;}
            });
        });
        if response.should_close() {
            keep = false;
        }
        if save && self.send(Command::SaveFolder(Box::new(folder.clone()))) {
            self.pending_folder = Some(folder.id);
        }
        if delete && self.send(Command::DeleteFolder(folder.id)) {
            keep = false;
        }
        if keep {
            self.folder_editor = Some(folder);
        }
    }

    fn settings(&mut self, context: &egui::Context) {
        let previous = self.settings;
        let previous_motion = self.appearance.motion;
        let editable = self.busy == 0 && self.fatal.is_none() && self.profile.is_some();
        let actions = self.settings_panel.show(
            context,
            &mut self.settings,
            &mut self.appearance,
            self.stage,
            editable,
            (&self.connection_route, self.connection_error.as_deref()),
        );
        if self.appearance.motion != previous_motion {
            let motion = self.appearance.motion;
            self.appearance.motion = previous_motion;
            self.change_appearance(None, Some(motion));
        }
        if let Some(preset) = actions.theme_preset {
            self.change_appearance(
                Some(match preset {
                    1 => Theme::night(),
                    2 => Theme::light(),
                    _ => Theme::graphite(),
                }),
                None,
            );
        }
        if actions.import_theme {
            match ayulite_rust::theme::choose_theme_file()
                .and_then(|path| path.map(|p| Theme::read(&p)).transpose())
            {
                Ok(Some(theme)) => {
                    self.change_appearance(Some(theme), None);
                }
                Ok(None) => {}
                Err(error) => self.status = format!("Не удалось загрузить тему: {error}"),
            }
        }
        if actions.close {
            self.settings_open = false;
        }
        if actions.login {
            self.settings_open = false;
            self.login = true;
        }
        if actions.folders {
            self.settings_open = false;
            self.folders_open = true;
        }
        if actions.reconnect
            && let Some(backend) = &self.backend
        {
            backend.reconnect();
        }
        if self.settings != previous {
            let saved = self
                .profile
                .as_ref()
                .ok_or_else(|| std::io::Error::other("Профиль недоступен"))
                .and_then(|p| p.save_settings(self.settings));
            match saved {
                Ok(()) => {
                    if !self
                        .backend
                        .as_ref()
                        .is_some_and(|b| b.configure(self.settings))
                    {
                        self.settings = previous;
                        self.status = "Сетевой поток остановлен. Перезапусти клиент".into();
                        if let Some(profile) = self.profile.as_ref() {
                            let _ = profile.save_settings(previous);
                        }
                    }
                }
                Err(error) => {
                    self.settings = previous;
                    self.status = format!("Настройки не сохранены: {error}");
                }
            }
        }
    }

    fn change_appearance(
        &mut self,
        theme: Option<Theme>,
        motion: Option<ayulite_rust::theme::Motion>,
    ) -> bool {
        let appearance = Appearance {
            theme: theme.unwrap_or_else(|| self.appearance.theme.clone()),
            motion: motion.unwrap_or(self.appearance.motion),
        };
        let result = self
            .profile
            .as_ref()
            .ok_or_else(|| std::io::Error::other("Профиль недоступен"))
            .and_then(|p| appearance.save(&p.root));
        match result {
            Ok(()) => {
                if self.appearance.theme != appearance.theme {
                    self.wallpaper = load_wallpaper(&self.context, &appearance.theme);
                }
                self.appearance = appearance;
                self.colors = Colors::new(&self.appearance.theme);
                self.appearance.install(&self.context);
                true
            }
            Err(error) => {
                self.status = format!("Оформление не сохранено: {error}");
                false
            }
        }
    }
}

impl App {
    #[cfg(feature = "ui-preview")]
    fn preview_fixture(&mut self) {
        let Ok(screen) = std::env::var("AYULITE_PREVIEW_SCREEN") else {
            return;
        };
        self.settings_open = false;
        self.stage = Stage::Ready;
        self.dialogs_done = [true, true];
        self.dialogs = vec![
            Dialog {
                id: 1,
                name: "Команда AyuLite".into(),
                preview: "Макет готов, можно посмотреть".into(),
                date: 43200,
                unread: 3,
                pinned: true,
                kind: ayulite_rust::folders::DialogKind::Group,
                ..Default::default()
            },
            Dialog {
                id: 2,
                name: "Алексей".into(),
                preview: "Увидимся завтра!".into(),
                date: 42600,
                contact: true,
                ..Default::default()
            },
            Dialog {
                id: 3,
                name: "Дизайн".into(),
                preview: "Обновили иконки и отступы".into(),
                date: 42000,
                muted: true,
                unread: 12,
                kind: ayulite_rust::folders::DialogKind::Channel,
                ..Default::default()
            },
            Dialog {
                id: 4,
                name: "Сохранённые сообщения".into(),
                preview: "Идеи для следующей версии".into(),
                date: 40000,
                ..Default::default()
            },
            Dialog {
                id: 5,
                name: "Старый проект".into(),
                preview: "Материалы встречи".into(),
                date: 39000,
                archived: true,
                unread: 2,
                kind: ayulite_rust::folders::DialogKind::Group,
                ..Default::default()
            },
            Dialog {
                id: 6,
                name: "Заметки".into(),
                preview: "Список полезных ссылок".into(),
                date: 38000,
                archived: true,
                ..Default::default()
            },
        ];
        self.folders = vec![
            ChatFolder {
                id: 2,
                title: "Работа".into(),
                emoticon: Some("💼".into()),
                include: vec![1, 3, 5],
                ..Default::default()
            },
            ChatFolder {
                id: 3,
                title: "Личные".into(),
                contacts: true,
                non_contacts: true,
                ..Default::default()
            },
        ];
        self.selected = Some(1);
        self.messages.0 = vec![
            ayulite_rust::model::Message {
                chat_id: 1,
                id: 1,
                text: "Привет! Собрали новый интерфейс.".into(),
                timestamp: 43200,
                revision: 43200,
                channel_id: None,
                sequence: 0,
                outgoing: false,
                deleted: false,
                edits: 0,
                presentation: Default::default(),
            },
            ayulite_rust::model::Message {
                chat_id: 1,
                id: 2,
                text: "Папки и архив теперь под рукой".into(),
                timestamp: 43260,
                revision: 43260,
                channel_id: None,
                sequence: 0,
                outgoing: true,
                deleted: false,
                edits: 0,
                presentation: Default::default(),
            },
            ayulite_rust::model::Message {
                chat_id: 1,
                id: 3,
                text:
                    "Это синтетический макет для проверки интерфейса. Здесь нет личной переписки."
                        .into(),
                timestamp: 43320,
                revision: 43320,
                channel_id: None,
                sequence: 0,
                outgoing: false,
                deleted: false,
                edits: 0,
                presentation: Default::default(),
            },
        ];
        for message in &mut self.messages.0 {
            message.presentation.sender = if message.outgoing {
                "Вы"
            } else if message.id == 1 {
                "Алексей"
            } else {
                "Мария"
            }
            .into();
        }
        self.messages.0[1].presentation.reply_to = Some(1);
        self.messages.0[2].presentation.forwarded_from = Some("Тестовый канал".into());
        for dialog in &mut self.dialogs {
            dialog.status = if dialog.id == 1 {
                "группа"
            } else {
                "был(а) недавно"
            }
            .into();
            dialog.read_outbox_max = 2;
            if dialog.id == 4 {
                dialog.saved_messages = true;
                continue;
            }
            dialog.photo_id = Some(dialog.id * 100);
            let id = dialog.id as u8;
            let image = image::RgbImage::from_fn(96, 96, |x, y| {
                let (x, y) = (x as i32, y as i32);
                let pixel = if (x - 48).pow(2) + (y - 82).pow(2) < 900 {
                    [35 + id * 13, 55, 80 + id * 9]
                } else if (x - 48).pow(2) + (y - 37).pow(2) < 310 {
                    [228, 181 - id * 3, 146]
                } else if (x - 48).pow(2) + (y - 29).pow(2) < 360 {
                    [60, 43 + id * 4, 35]
                } else {
                    [100 + id * 13, (120 + y / 3) as u8, 160 - id * 9]
                };
                image::Rgb(pixel)
            });
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgb8(image)
                .write_to(&mut bytes, image::ImageFormat::Jpeg)
                .unwrap();
            self.avatars.finish(
                &self.context,
                (dialog.id, dialog.id * 100),
                dialog.photo_id,
                Some(bytes.into_inner()),
                Instant::now(),
            );
        }
        if let Ok(theme) = std::env::var("AYULITE_PREVIEW_THEME") {
            self.appearance.theme = match theme.as_str() {
                "light" => Theme::light(),
                "night" => Theme::night(),
                "tiled" => {
                    let mut theme = Theme::night();
                    theme.name = "Морская тема".into();
                    theme.palette.insert("msgOutBg".into(), [86, 125, 136, 255]);
                    let image = image::RgbImage::from_fn(48, 48, |x, y| {
                        image::Rgb(if (x / 12 + y / 12) % 2 == 0 {
                            [25, 42, 50]
                        } else {
                            [28, 46, 54]
                        })
                    });
                    let mut data = std::io::Cursor::new(Vec::new());
                    image::DynamicImage::ImageRgb8(image)
                        .write_to(&mut data, image::ImageFormat::Png)
                        .unwrap();
                    theme.wallpaper = data.into_inner();
                    theme.tiled = true;
                    theme
                }
                _ => Theme::default(),
            };
            self.appearance.install(&self.context);
            self.colors = Colors::new(&self.appearance.theme);
            self.wallpaper = load_wallpaper(&self.context, &self.appearance.theme);
        }
        if matches!(
            screen.as_str(),
            "media" | "viewer" | "emoji" | "stickers" | "gifs" | "profile" | "shared" | "voice"
        ) {
            let make_item = |id, kind, name: &str, mime: &str| MediaItem {
                id,
                kind,
                name: name.into(),
                mime_type: mime.into(),
                size: 4096,
                width: 320,
                height: 180,
                duration_seconds: Some(4.0),
                emoji: if kind == ayulite_rust::media::MediaKind::Sticker {
                    "🙂".into()
                } else {
                    String::new()
                },
                spoiler: false,
            };
            let photo = make_item(
                10001,
                ayulite_rust::media::MediaKind::Photo,
                "Тестовая фотография",
                "image/jpeg",
            );
            let video = make_item(
                10002,
                ayulite_rust::media::MediaKind::Video,
                "Тестовое видео",
                "video/mp4",
            );
            self.media_items.insert(1, photo.clone());
            self.media_items.insert(2, video.clone());
            self.messages.0[0].text = "Фотография открывается по нажатию".into();
            self.messages.0[1].text = "Видео и звук — через проигрыватель Windows".into();
            let stickers: Vec<_> = (0..12)
                .map(|id| {
                    make_item(
                        11000 + id,
                        ayulite_rust::media::MediaKind::Sticker,
                        "Тестовый стикер",
                        "image/webp",
                    )
                })
                .collect();
            let gifs: Vec<_> = (0..9)
                .map(|id| {
                    make_item(
                        12000 + id,
                        ayulite_rust::media::MediaKind::Animation,
                        "Тестовый GIF",
                        "video/mp4",
                    )
                })
                .collect();
            for item in [photo.clone(), video]
                .iter()
                .chain(stickers.iter())
                .chain(gifs.iter())
            {
                let key = TextureKey::thumbnail(item);
                let token = self.media_textures.request(key, Instant::now()).unwrap();
                let image = image::RgbaImage::from_fn(320, 180, |x, y| {
                    let shift = (item.id % 40) as u8;
                    let pixel = if y > 100 {
                        [44 + shift, 92 + (x % 45) as u8, 108, 255]
                    } else if (x as i32 - 230).pow(2) + (y as i32 - 48).pow(2) < 500 {
                        [240, 207, 138, 255]
                    } else {
                        [64 + shift, 122 + (y / 4) as u8, 165, 255]
                    };
                    image::Rgba(pixel)
                });
                self.media_textures.finish(
                    &self.context,
                    key,
                    token,
                    Some(ayulite_rust::media::DecodedImage {
                        width: 320,
                        height: 180,
                        rgba: image.into_raw(),
                    }),
                    Instant::now(),
                );
            }
            self.media_catalogs
                .insert(CatalogKind::Favorites, CatalogState::Ready(stickers));
            self.media_catalogs
                .insert(CatalogKind::SavedGifs, CatalogState::Ready(gifs));
            self.sets_requested = true;
            if screen == "voice" {
                let voice = make_item(
                    13001,
                    ayulite_rust::media::MediaKind::Voice,
                    "Голосовое сообщение",
                    "audio/ogg",
                );
                self.media_items.insert(3, voice);
                self.messages.0[2].text = "Нажми, чтобы послушать в клиенте".into();
            }
            if screen == "shared" {
                self.shared = Some(SharedDialog {
                    chat: 1,
                    kind: ayulite_rust::profile_info::SharedKind::Photos,
                    token: 1,
                    items: (0..5)
                        .map(|id| {
                            let mut message = self.messages.0[0].clone();
                            message.id = 100 + id;
                            message.text = format!("Материал встречи {}", id + 1);
                            (message, Some(photo.clone()))
                        })
                        .collect(),
                    next_before: Some(95),
                    loading: false,
                    error: None,
                });
            }
            if screen == "viewer" {
                let token = self
                    .media_textures
                    .request(TextureKey::full(&photo), Instant::now())
                    .unwrap();
                let image = image::RgbaImage::from_fn(960, 540, |x, y| {
                    image::Rgba(if y > 300 {
                        [54, 105 + (x % 30) as u8, 116, 255]
                    } else {
                        [82, 142, 183, 255]
                    })
                });
                self.media_textures.finish(
                    &self.context,
                    TextureKey::full(&photo),
                    token,
                    Some(ayulite_rust::media::DecodedImage {
                        width: 960,
                        height: 540,
                        rgba: image.into_raw(),
                    }),
                    Instant::now(),
                );
                self.viewer.item = Some(photo);
                self.viewer_origin = Some(MediaOrigin::Message { chat: 1, id: 1 });
            }
            if matches!(screen.as_str(), "emoji" | "stickers" | "gifs") {
                self.picker.open = true;
                self.picker.tab = match screen.as_str() {
                    "stickers" => crate::media_ui::PickerTab::Stickers,
                    "gifs" => crate::media_ui::PickerTab::Gifs,
                    _ => crate::media_ui::PickerTab::Emoji,
                };
                if screen == "gifs" {
                    self.picker.catalog = CatalogKind::SavedGifs;
                }
            }
        }
        match screen.as_str() {
            "search" | "located" => {
                let seed = self.messages.0[0].clone();
                self.messages.0.clear();
                for id in 1..=35 {
                    let mut message = seed.clone();
                    message.id = id;
                    message.timestamp = 1_796_731_200 + i64::from(id) * 60;
                    message.revision = message.timestamp;
                    message.outgoing = id % 3 == 0;
                    message.text = if id == 16 {
                        "План запуска: проверяем поиск, цитаты и старую историю.".into()
                    } else {
                        format!("Обсудили пункт {id}. Материалы встречи готовы.")
                    };
                    message.presentation = ayulite_rust::model::MessagePresentation {
                        sender: if id % 2 == 0 {
                            "Мария".into()
                        } else {
                            "Алексей".into()
                        },
                        reply_to: (id == 17).then_some(16),
                        ..Default::default()
                    };
                    self.messages.upsert(message);
                }
                self.drafts.entry(1).or_default().text.clear();
                if screen == "search" {
                    let mut search = ayulite_rust::search::State::new(1);
                    search.query = "план".into();
                    search.begin(1, None).unwrap();
                    let items = (1..=70)
                        .map(|id| {
                            let mut message = seed.clone();
                            message.id = id;
                            message.timestamp = 1_796_731_200 + i64::from(id) * 60;
                            message.text =
                                format!("План встречи: пункт {id}. Обсудим детали в чате.");
                            message.presentation = ayulite_rust::model::MessagePresentation {
                                sender: if id % 2 == 0 {
                                    "Мария".into()
                                } else {
                                    "Алексей".into()
                                },
                                ..Default::default()
                            };
                            message
                        })
                        .collect();
                    search.accept(
                        1,
                        1,
                        Ok(ayulite_rust::search::Page::from_messages(1, None, items)),
                    );
                    self.message_search = Some(search);
                } else {
                    self.page_before = Some(16);
                    self.next_before = Some(1);
                    self.scroll_reset = false;
                    self.scroll_target = Some(16);
                    self.highlighted_message = Some((16, Instant::now()));
                }
            }
            "profile" => {
                use ayulite_rust::profile_info::{Info, SharedKind};
                self.dialogs[0].name = "Алексей".into();
                self.dialogs[0].kind = ayulite_rust::folders::DialogKind::User;
                self.dialogs[0].status = "был(а) недавно".into();
                self.info_open = true;
                self.profile_info = Some(Ok(Box::new(Info {
                    phone: Some("+7 000 000-00-00".into()),
                    username: Some("@ayulite_fixture".into()),
                    about: "Синтетический профиль для проверки интерфейса".into(),
                    birthday: Some("3 декабря".into()),
                    personal_channel: Some("Дневник проекта".into()),
                    common_count: 2,
                    common_groups: vec!["Команда AyuLite".into(), "Дизайн".into()],
                    gifts: Some(1),
                    counters: SharedKind::ALL
                        .into_iter()
                        .zip([24, 5, 12, 1, 16, 4, 8])
                        .collect(),
                    ..Default::default()
                })));
            }
            "reply" => {
                self.drafts.entry(1).or_default().reply = Some(ReplyDraft {
                    id: 1,
                    author: "Алексей".into(),
                    text: "Привет! Собрали новый интерфейс.".into(),
                });
            }
            "forward" => {
                self.forward = Some(ForwardDialog {
                    source: 1,
                    id: 1,
                    text: "Привет! Собрали новый интерфейс.".into(),
                    search: String::new(),
                    destination: Some(2),
                    nonce: None,
                });
            }
            "appearance" => {
                self.settings_open = true;
                self.settings_panel.page = crate::settings::Page::Appearance;
            }
            "info" => {
                self.info_open = true;
            }
            "archive" => {
                self.scope = Scope::Archive;
                self.selected = Some(5);
                self.messages.0.clear();
            }
            "folders" => {
                self.folders_open = true;
            }
            "folder-edit" => {
                self.folder_editor = Some(self.folders[0].clone());
            }
            "qr" => {
                self.stage = Stage::Phone;
                self.login = true;
                let generation = self.qr_flow.start();
                let expires = (std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_secs()
                    + 30) as i32;
                self.accept_qr(
                    LoginQr::new(generation, expires, b"PUBLIC-UI-FIXTURE-NOT-A-LOGIN-TOKEN")
                        .unwrap(),
                );
                self.qr_next_poll = Instant::now() + Duration::from_secs(60);
            }
            _ => {}
        }
    }

    #[cfg(feature = "ui-preview")]
    fn preview_capture(&mut self, context: &egui::Context) {
        use eframe::icon_data::IconDataExt;
        let Some(path) = std::env::var_os("AYULITE_PREVIEW_TO") else {
            return;
        };
        let image = context.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            let icon = egui::IconData {
                width: image.width() as u32,
                height: image.height() as u32,
                rgba: image.pixels.iter().flat_map(|p| p.to_array()).collect(),
            };
            std::fs::write(path, icon.to_png_bytes().expect("Preview PNG encoding"))
                .expect("Preview PNG output");
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            if !self.preview_requested
                && context.cumulative_pass_nr() >= 4
                && self.started.elapsed() >= Duration::from_millis(500)
            {
                self.preview_requested = true;
                context.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            }
            context.request_repaint();
        }
    }

    fn render(&mut self, context: &egui::Context) {
        #[cfg(feature = "ui-preview")]
        self.preview_capture(context);
        if self.first_frame.is_none() {
            self.first_frame = Some(self.started.elapsed().as_millis());
        }
        self.receive();
        self.ime_active = context.input(|input| {
            input
                .events
                .iter()
                .fold(self.ime_active, |active, event| match event {
                    egui::Event::Ime(egui::ImeEvent::Enabled | egui::ImeEvent::Preedit(_)) => true,
                    egui::Event::Ime(egui::ImeEvent::Disabled | egui::ImeEvent::Commit(_)) => false,
                    _ => active,
                })
        });
        if let Some(duration) = self.benchmark {
            if self.started.elapsed() >= duration {
                context.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                context.request_repaint_after(duration.saturating_sub(self.started.elapsed()));
            }
        }
        if !self.status.is_empty() || self.chat_sync_error.is_some() {
            egui::TopBottomPanel::bottom("status")
                .frame(egui::Frame::new().fill(self.colors.history).inner_margin(8))
                .show(context, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(if self.status.is_empty() {
                                self.chat_sync_error.as_deref().unwrap_or_default()
                            } else {
                                &self.status
                            })
                            .size(13.0)
                            .color(Color32::from_rgb(255, 190, 126)),
                        );
                        if ui.small_button("×").clicked() {
                            if self.status.is_empty() {
                                self.chat_sync_error = None;
                            } else {
                                self.status.clear();
                            }
                        }
                    });
                });
        }
        if self.stage != Stage::Ready {
            egui::TopBottomPanel::top("intro-top")
                .exact_height(40.0)
                .frame(egui::Frame::new().fill(self.colors.panel))
                .show(context, |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icon_button(
                            ui,
                            &self.icons,
                            Icon::Settings,
                            "Настройки",
                            egui::vec2(44.0, 36.0),
                        )
                        .clicked()
                        {
                            self.settings_panel.page = crate::settings::Page::Main;
                            self.settings_open = true;
                        }
                    });
                });
        }
        if let Some(error) = self.fatal.as_ref() {
            egui::CentralPanel::default().show(context,|ui| { ui.heading("Не удалось открыть клиент"); ui.label(error); ui.label("Данные профиля сохранены. Закрой окно и проверь доступ к отдельной папке AyuLite Rust."); });
        } else if self.stage == Stage::Ready {
            if self.chat_shortcuts_allowed(context) {
                if context.input_mut(|i| {
                    i.consume_shortcut(&egui::KeyboardShortcut::new(
                        egui::Modifiers::CTRL,
                        egui::Key::F,
                    ))
                }) {
                    self.open_message_search();
                }
                let search = egui::Id::new("dialog-search");
                if context.input_mut(|i| {
                    i.consume_shortcut(&egui::KeyboardShortcut::new(
                        egui::Modifiers::CTRL,
                        egui::Key::K,
                    ))
                }) {
                    context.memory_mut(|m| m.request_focus(search));
                }
                if context.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                    if self.message_search.is_some() {
                        self.close_message_search();
                    } else if !self.search.is_empty() {
                        self.search.clear();
                    } else {
                        self.info_open = false;
                    }
                }
            }
            self.sidebar(context);
            self.chat(context);
            self.forward_ui(context);
            self.shared_ui(context);
        } else {
            egui::CentralPanel::default().show(context, |ui| self.welcome(ui));
        }
        if self.settings_open {
            self.settings(context);
        }
        self.folder_dialogs(context);
        self.media_viewer(context);
        if let Some((chat, id, versions)) = self.versions.as_ref() {
            let mut open = true;
            egui::Window::new(format!("История правок · сообщение {id}"))
                .id(egui::Id::new(("versions", chat, id)))
                .open(&mut open)
                .default_width(480.0)
                .show(context, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(500.0)
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(
                                    "Предыдущие версии, сохранённые этим клиентом (до 100)",
                                )
                                .small()
                                .color(self.colors.secondary),
                            );
                            for (index, text) in versions.iter().enumerate() {
                                ui.separator();
                                ui.label(format!("Версия {}", index + 1));
                                ui.add(egui::Label::new(text).wrap().selectable(true));
                            }
                        });
                });
            if !open {
                self.versions = None;
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.render(context);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.phone.zeroize();
        self.secret.zeroize();
        if self.benchmark.is_some()
            && let Some(profile) = self.profile.as_ref()
        {
            let report = serde_json::json!({"version":env!("CARGO_PKG_VERSION"),"first_ui_update_ms":self.first_frame,"telegram_response_ms":self.connected,"authenticated":self.stage == Stage::Ready,"fatal":self.fatal.is_some()});
            let _ = std::fs::write(profile.root.join("benchmark.json"), report.to_string());
        }
    }
}

fn media_tile_size(item: &MediaItem, width: f32) -> egui::Vec2 {
    if matches!(
        item.kind,
        ayulite_rust::media::MediaKind::Audio
            | ayulite_rust::media::MediaKind::Voice
            | ayulite_rust::media::MediaKind::File
    ) {
        return egui::vec2(width.min(260.0), 60.0);
    }
    let available = egui::vec2(width.min(320.0), 220.0);
    if item.width > 0 && item.height > 0 {
        crate::media_ui::fit_size(egui::vec2(item.width as f32, item.height as f32), available)
            .max(egui::vec2(80.0, 60.0))
    } else {
        egui::vec2(available.x.min(220.0), 160.0)
    }
}

fn load_wallpaper(context: &egui::Context, theme: &Theme) -> Option<egui::TextureHandle> {
    if theme.wallpaper.is_empty() {
        return None;
    }
    let image = ayulite_rust::theme::decode_image(&theme.wallpaper, 2048).ok()?;
    let image = egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    );
    Some(context.load_texture(
        "chat-wallpaper",
        image,
        egui::TextureOptions {
            wrap_mode: egui::TextureWrapMode::Repeat,
            ..egui::TextureOptions::LINEAR
        },
    ))
}

fn paint_wallpaper(ui: &egui::Ui, texture: Option<&egui::TextureHandle>, tiled: bool) {
    let Some(texture) = texture else {
        return;
    };
    let r = ui.clip_rect();
    let source = texture.size_vec2();
    let uv = if tiled {
        egui::Rect::from_min_max(
            egui::Pos2::ZERO,
            egui::pos2(r.width() / source.x, r.height() / source.y),
        )
    } else {
        let scale = (r.width() / source.x).max(r.height() / source.y);
        let size = egui::vec2(
            r.width() / (source.x * scale),
            r.height() / (source.y * scale),
        );
        egui::Rect::from_center_size(egui::pos2(0.5, 0.5), size)
    };
    ui.painter().image(texture.id(), r, uv, Color32::WHITE);
}

fn visible_avatar(
    cache: &mut AvatarCache,
    backend: Option<&Backend>,
    context: &egui::Context,
    dialog: &Dialog,
) -> Option<egui::TextureId> {
    let photo = dialog.photo_id?;
    let key = (dialog.id, photo);
    let now = Instant::now();
    let texture = cache.get(key, now);
    if texture.is_none()
        && let Some(backend) = backend
        && cache.request(key, now)
        && backend
            .commands
            .try_send(Command::Avatar {
                chat: dialog.id,
                photo,
            })
            .is_err()
    {
        cache.finish(context, key, Some(photo), None, now);
    }
    if let Some(delay) = cache.retry_after(key, now) {
        context.request_repaint_after(delay);
    }
    texture
}

fn merge_dialogs(dialogs: &mut Vec<Dialog>, items: Vec<Dialog>) {
    for dialog in items {
        if let Some(existing) = dialogs.iter_mut().find(|d| d.id == dialog.id) {
            *existing = dialog;
        } else if dialogs.len() < 2000 {
            dialogs.push(dialog);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovered_chat_sync_clears_its_warning_without_erasing_send_errors_or_drafts() {
        let context = egui::Context::default();
        let mut app = ready_fixture(&context);
        app.handle_event(Event::ChatSync(Some("temporary fixture failure".into())));
        assert!(app.chat_sync_error.is_some());
        app.handle_event(Event::Status("send error fixture".into()));
        app.handle_event(Event::ChatSync(None));
        assert!(app.chat_sync_error.is_none());
        assert_eq!(app.status, "send error fixture");
        assert_eq!(app.drafts[&1].text, "Unsent fixture");
    }

    #[test]
    fn composer_shift_enter_inserts_newline_and_emoji_replaces_unicode_selection() {
        use egui::text::{CCursor, CCursorRange};
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.selected = Some(1);
        app.drafts.get_mut(&1).unwrap().text = "Привет 🌍!".into();
        gui_frame(&mut app, &ctx, vec![]);
        let id = egui::Id::new(("composer-input", 1_i64));
        let mut state = egui::TextEdit::load_state(&ctx, id).unwrap();
        state
            .cursor
            .set_char_range(Some(CCursorRange::two(CCursor::new(7), CCursor::new(8))));
        state.store(&ctx, id);
        app.picker_action(1, PickerAction::InsertEmoji("🙂"));
        assert_eq!(app.drafts[&1].text, "Привет 🙂!");
        ctx.memory_mut(|m| m.request_focus(id));
        gui_frame(
            &mut app,
            &ctx,
            key(egui::Key::Enter, egui::Modifiers::SHIFT),
        );
        assert!(
            app.drafts[&1].text.contains('\n'),
            "Shift+Enter must create a newline without attempting to send"
        );
        assert!(
            app.status.is_empty(),
            "newline must not try the disconnected backend"
        );
    }

    #[test]
    fn stale_media_lists_are_ignored_and_reconnect_drops_media_state() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.selected = Some(1);
        app.request = 12;
        app.messages
            .0
            .push(conversation_message(1, "known history row"));
        let item = MediaItem {
            id: 25,
            kind: ayulite_rust::media::MediaKind::Photo,
            name: "Fixture".into(),
            mime_type: "image/jpeg".into(),
            size: 10,
            width: 20,
            height: 20,
            duration_seconds: None,
            emoji: String::new(),
            spoiler: false,
        };
        app.handle_event(Event::MessageMedia {
            chat: 2,
            request: 12,
            items: vec![(1, item.clone())],
        });
        app.handle_event(Event::MessageMedia {
            chat: 1,
            request: 11,
            items: vec![(1, item.clone())],
        });
        assert!(app.media_items.is_empty());
        app.handle_event(Event::MessageMedia {
            chat: 1,
            request: 12,
            items: vec![(1, item.clone())],
        });
        assert_eq!(app.media_items.len(), 1);
        app.viewer.item = Some(item);
        app.picker.open = true;
        app.set_stage(Stage::Connecting);
        assert!(app.media_items.is_empty() && app.viewer.item.is_none() && !app.picker.open);
        assert_eq!(app.drafts[&1].text, "Unsent fixture");
    }

    #[test]
    fn ime_candidate_confirmation_does_not_send_the_composer_draft() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.selected = Some(1);
        gui_frame(&mut app, &ctx, vec![]);
        ctx.memory_mut(|m| m.request_focus(egui::Id::new(("composer-input", 1_i64))));
        gui_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Ime(egui::ImeEvent::Enabled),
                egui::Event::Ime(egui::ImeEvent::Preedit("候補".into())),
            ],
        );
        gui_frame(&mut app, &ctx, key(egui::Key::Enter, egui::Modifiers::NONE));
        assert!(
            app.status.is_empty(),
            "Enter must confirm IME, not reach the disconnected sending backend"
        );
        assert!(!app.drafts[&1].text.is_empty());
    }

    #[test]
    fn narrow_contact_modal_blocks_composer_enter() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.selected = Some(1);
        app.dialogs.push(Dialog {
            id: 1,
            name: "Fixture contact".into(),
            ..Default::default()
        });
        gui_frame(&mut app, &ctx, vec![]);
        app.info_open = true;
        ctx.memory_mut(|m| m.request_focus(egui::Id::new(("composer-input", 1_i64))));
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(760.0, 540.0),
                )),
                events: key(egui::Key::Enter, egui::Modifiers::NONE),
                ..Default::default()
            },
            |ctx| app.render(ctx),
        );
        assert!(app.status.is_empty());
        assert_eq!(app.drafts[&1].text, "Unsent fixture");
    }

    fn ready_fixture(ctx: &egui::Context) -> App {
        let mut app = App::new(
            ctx,
            PathBuf::new(),
            Instant::now(),
            None,
            Some("fixture".into()),
        );
        app.fatal = None;
        app.stage = Stage::Ready;
        app.settings_open = false;
        app.dialogs_done = [true, true];
        app.drafts.entry(1).or_default().text = "Unsent fixture".into();
        app
    }

    fn conversation_message(id: i32, text: &str) -> ayulite_rust::model::Message {
        ayulite_rust::model::Message {
            chat_id: 1,
            channel_id: None,
            id,
            timestamp: 100,
            revision: 100,
            sequence: 0,
            outgoing: false,
            text: text.into(),
            deleted: false,
            edits: 0,
            presentation: Default::default(),
        }
    }

    #[test]
    fn profile_and_shared_results_reject_stale_chats_and_keep_bounded_pages() {
        use ayulite_rust::profile_info::{Info, SharedKind};
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.selected = Some(1);
        app.profile_token = 4;
        app.profile_loading = true;
        for (chat, token) in [(2, 4), (1, 3)] {
            app.handle_event(Event::Profile {
                chat,
                token,
                result: Ok(Box::new(Info::default())),
            });
            assert!(app.profile_info.is_none() && app.profile_loading);
        }
        app.handle_event(Event::Profile {
            chat: 1,
            token: 4,
            result: Ok(Box::new(Info {
                phone: Some("+70000000000".into()),
                about: "Public profile fixture".into(),
                ..Default::default()
            })),
        });
        assert!(!app.profile_loading);
        assert_eq!(
            app.profile_info
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .phone
                .as_deref(),
            Some("+70000000000")
        );
        app.shared = Some(SharedDialog {
            chat: 1,
            kind: SharedKind::Photos,
            token: 5,
            items: Vec::new(),
            next_before: None,
            loading: true,
            error: None,
        });
        app.handle_event(Event::Shared {
            chat: 1,
            token: 4,
            items: Ok(vec![(conversation_message(999, "stale"), None)]),
            next_before: None,
        });
        assert!(app.shared.as_ref().unwrap().items.is_empty());
        for page in 0..4 {
            app.handle_event(Event::Shared {
                chat: 1,
                token: 5,
                items: Ok((0..50)
                    .map(|id| {
                        (
                            conversation_message(300 - page * 50 - id, "shared fixture"),
                            None,
                        )
                    })
                    .collect()),
                next_before: Some(250 - page * 50),
            });
        }
        let shared = app.shared.as_ref().unwrap();
        assert_eq!(shared.items.len(), 150);
        assert_eq!(shared.items[0].0.id, 250);
        app.set_stage(Stage::Connecting);
        assert!(app.profile_info.is_none() && app.shared.is_none());
    }

    #[test]
    fn group_authors_reply_blocks_and_profile_fields_are_rendered() {
        use ayulite_rust::profile_info::Info;
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.appearance.motion = ayulite_rust::theme::Motion::Off;
        app.appearance.install(&ctx);
        app.selected = Some(1);
        app.dialogs.push(Dialog {
            id: 1,
            name: "Public group".into(),
            kind: ayulite_rust::folders::DialogKind::Group,
            ..Default::default()
        });
        let mut first = conversation_message(1, "Original public message");
        first.presentation.sender = "Alice fixture".into();
        let mut second = conversation_message(2, "Public answer");
        second.presentation.sender = "Bob fixture".into();
        second.presentation.reply_to = Some(1);
        second.presentation.forwarded_from = Some("Source fixture".into());
        app.messages.0 = vec![first, second];
        for _ in 0..3 {
            gui_frame(&mut app, &ctx, vec![]);
        }
        let output = gui_frame(&mut app, &ctx, vec![]);
        for label in [
            "Alice fixture",
            "Bob fixture",
            "Original public message",
            "Переслано от Source fixture",
        ] {
            assert!(text_position(&output, label).is_some(), "missing {label}");
        }
        app.info_open = true;
        app.profile_info = Some(Ok(Box::new(Info {
            phone: Some("+70000000000".into()),
            username: Some("@public_fixture".into()),
            about: "Public biography".into(),
            ..Default::default()
        })));
        gui_frame(&mut app, &ctx, vec![]);
        let output = gui_frame(&mut app, &ctx, vec![]);
        for label in ["+70000000000", "@public_fixture", "Public biography"] {
            assert!(text_position(&output, label).is_some(), "missing {label}");
        }
    }

    #[test]
    fn reply_and_forward_menus_preserve_the_draft_and_require_explicit_destination() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.appearance.motion = ayulite_rust::theme::Motion::Off;
        app.appearance.install(&ctx);
        app.selected = Some(1);
        app.messages
            .0
            .push(conversation_message(1, "Reply menu fixture"));
        for action in ["Ответить", "Переслать"] {
            for _ in 0..3 {
                gui_frame(&mut app, &ctx, vec![]);
            }
            let output = gui_frame(&mut app, &ctx, vec![]);
            let pos = output
                .shapes
                .iter()
                .rev()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text().starts_with("Reply menu fixture") => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap();
            let clip = output
                .shapes
                .iter()
                .rev()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text().starts_with("Reply menu fixture") => {
                        Some(s.clip_rect)
                    }
                    _ => None,
                })
                .unwrap();
            assert!(
                clip.contains(pos),
                "message menu target {pos:?} outside {clip:?}"
            );
            let output = mouse_click(&mut app, &ctx, pos, egui::PointerButton::Secondary);
            let output = if text_position(&output, action).is_some() {
                output
            } else {
                gui_frame(&mut app, &ctx, vec![])
            };
            let pos = text_position(&output, action).unwrap_or_else(|| {
                panic!(
                    "missing action {action}, popup={}, labels={:?}",
                    egui::Popup::is_any_open(&ctx),
                    output
                        .shapes
                        .iter()
                        .filter_map(|s| if let egui::Shape::Text(t) = &s.shape {
                            Some(t.galley.text())
                        } else {
                            None
                        })
                        .collect::<Vec<_>>()
                )
            });
            mouse_click(&mut app, &ctx, pos, egui::PointerButton::Primary);
            assert_eq!(app.drafts[&1].text, "Unsent fixture");
            assert_eq!(app.busy, 0);
        }
        assert_eq!(app.drafts[&1].reply.as_ref().unwrap().id, 1);
        assert_eq!(app.forward.as_ref().unwrap().id, 1);
        assert!(app.forward.as_ref().unwrap().destination.is_none());
        assert!(!app.chat_shortcuts_allowed(&ctx));
        app.handle_event(Event::Forwarded { nonce: 99 });
        assert!(app.forward.is_some());
        app.forward.as_mut().unwrap().nonce = Some(5);
        app.handle_event(Event::Forwarded { nonce: 5 });
        assert!(app.forward.is_none());
    }

    #[test]
    fn older_history_preserves_the_visible_anchor_when_the_window_is_full() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.appearance.motion = ayulite_rust::theme::Motion::Off;
        app.appearance.install(&ctx);
        app.selected = Some(1);
        app.page_before = Some(100);
        app.scroll_reset = false;
        app.next_before = Some(100);
        app.messages.0 = (100..400)
            .map(|id| conversation_message(id, &format!("History anchor {id}")))
            .collect();
        for _ in 0..3 {
            gui_frame(&mut app, &ctx, vec![]);
        }
        let output = gui_frame(&mut app, &ctx, vec![]);
        let old = text_position(&output, "History anchor 100").unwrap().y;
        let button = text_position(&output, "Предыдущие сообщения").unwrap();
        mouse_click(&mut app, &ctx, button, egui::PointerButton::Primary);
        assert!(app.scroll_restore.is_some());
        app.status.clear();
        app.handle_event(Event::History {
            chat: 1,
            request: app.request,
            messages: (50..100)
                .map(|id| conversation_message(id, &format!("History anchor {id}")))
                .collect(),
            next_before: Some(50),
        });
        gui_frame(&mut app, &ctx, vec![]);
        let output = gui_frame(&mut app, &ctx, vec![]);
        let new = text_position(&output, "History anchor 100").unwrap().y;
        assert!((old - new).abs() < 2.0, "anchor moved from {old} to {new}");
        assert_eq!(app.messages.0.len(), 300);
        assert_eq!(app.messages.0[0].id, 50);
        assert!(app.scroll_restore.is_none());
    }

    #[test]
    fn shared_spoilers_stay_hidden_even_when_the_thumbnail_is_already_cached() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        let item = MediaItem {
            id: 25,
            kind: ayulite_rust::media::MediaKind::Photo,
            name: "Spoiler fixture".into(),
            mime_type: "image/png".into(),
            size: 16,
            width: 2,
            height: 2,
            duration_seconds: None,
            emoji: String::new(),
            spoiler: true,
        };
        let key = TextureKey::thumbnail(&item);
        let token = app.media_textures.request(key, Instant::now()).unwrap();
        app.media_textures.finish(
            &ctx,
            key,
            token,
            Some(ayulite_rust::media::DecodedImage {
                width: 2,
                height: 2,
                rgba: vec![255; 16],
            }),
            Instant::now(),
        );
        let texture = app.media_textures.get(key, Instant::now()).unwrap().0;
        app.shared = Some(SharedDialog {
            chat: 1,
            kind: ayulite_rust::profile_info::SharedKind::Photos,
            token: 1,
            items: vec![(conversation_message(1, "Hidden fixture"), Some(item))],
            next_before: None,
            loading: false,
            error: None,
        });
        for _ in 0..3 {
            gui_frame(&mut app, &ctx, vec![]);
        }
        let output = gui_frame(&mut app, &ctx, vec![]);
        let shows_image = |output: &egui::FullOutput| {
            output
                .shapes
                .iter()
                .any(|s| matches!(&s.shape,egui::Shape::Mesh(m) if m.texture_id==texture))
        };
        assert!(!shows_image(&output));
        let reveal = text_position(&output, "Спойлер").unwrap();
        mouse_click(&mut app, &ctx, reveal, egui::PointerButton::Primary);
        let output = gui_frame(&mut app, &ctx, vec![]);
        assert!(shows_image(&output));
        assert!(app.viewer.item.is_none());
        assert!(app.playback.is_none());
    }

    #[test]
    fn opening_latest_history_places_the_last_voice_above_the_composer() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.appearance.motion = ayulite_rust::theme::Motion::Off;
        app.appearance.install(&ctx);
        app.selected = Some(1);
        app.messages.0 = (1..=100)
            .map(|id| conversation_message(id, "History fixture"))
            .collect();
        app.media_items.insert(
            100,
            MediaItem {
                id: 25,
                kind: ayulite_rust::media::MediaKind::Voice,
                name: "Voice fixture".into(),
                mime_type: "audio/ogg".into(),
                size: 10,
                width: 0,
                height: 0,
                duration_seconds: Some(1.0),
                emoji: String::new(),
                spoiler: false,
            },
        );
        for _ in 0..3 {
            gui_frame(&mut app, &ctx, vec![]);
        }
        let output = gui_frame(&mut app, &ctx, vec![]);
        let (pos, clip) = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().starts_with("▶ Слушать голосовое") => {
                    Some((t.visual_bounding_rect().center(), s.clip_rect))
                }
                _ => None,
            })
            .expect("voice button");
        assert!(
            clip.contains(pos),
            "last voice at {pos:?} clipped by {clip:?}"
        );
    }

    fn gui_frame(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100.0, 760.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| app.render(ctx),
        )
    }

    fn key(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
        [true, false]
            .into_iter()
            .map(|pressed| egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers,
            })
            .collect()
    }

    #[test]
    fn deletion_clears_reply_previews_in_inactive_drafts_without_crossing_channels() {
        use grammers_session::types::PeerId;
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.selected = Some(2);
        let channel99 = PeerId::channel(99).unwrap().bot_api_dialog_id_unchecked();
        let channel98 = PeerId::channel(98).unwrap().bot_api_dialog_id_unchecked();
        for chat in [1, channel99, channel98] {
            let draft = app.drafts.entry(chat).or_default();
            draft.text = "Unsent text".into();
            draft.reply = Some(ReplyDraft {
                id: 7,
                author: "Sender".into(),
                text: "Private quote".into(),
            });
        }
        app.handle_event(Event::Deleted {
            channel: None,
            ids: vec![7],
            keep: false,
        });
        assert_ne!(app.drafts[&1].reply.as_ref().unwrap().text, "Private quote");
        assert_eq!(
            app.drafts[&channel99].reply.as_ref().unwrap().text,
            "Private quote"
        );
        app.handle_event(Event::Deleted {
            channel: Some(99),
            ids: vec![7],
            keep: false,
        });
        assert_ne!(
            app.drafts[&channel99].reply.as_ref().unwrap().text,
            "Private quote"
        );
        assert_eq!(
            app.drafts[&channel98].reply.as_ref().unwrap().text,
            "Private quote"
        );
        for chat in [1, channel99, channel98] {
            assert_eq!(app.drafts[&chat].text, "Unsent text");
            assert_eq!(app.drafts[&chat].reply.as_ref().unwrap().id, 7);
        }
    }

    #[test]
    fn scoped_deletions_clear_old_history_search_results_and_reply_previews() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.selected = Some(1);
        app.page_before = Some(10);
        app.messages
            .upsert(conversation_message(1, "Deleted private text"));
        let mut channel = conversation_message(2, "Keep other channel");
        channel.channel_id = Some(99);
        app.messages.upsert(channel);
        app.message_search = Some(ayulite_rust::search::State::new(1));
        app.message_search
            .as_mut()
            .unwrap()
            .items
            .push(conversation_message(1, "Deleted search hit"));
        app.drafts.get_mut(&1).unwrap().reply = Some(ReplyDraft {
            id: 1,
            author: "Sender".into(),
            text: "Deleted quote".into(),
        });
        app.handle_event(Event::Deleted {
            channel: Some(98),
            ids: vec![1, 2],
            keep: false,
        });
        assert_eq!(app.messages.0.len(), 2);
        app.handle_event(Event::Deleted {
            channel: None,
            ids: vec![1, 2],
            keep: false,
        });
        assert_eq!(app.messages.0.len(), 1);
        assert_eq!(app.messages.0[0].channel_id, Some(99));
        assert!(app.message_search.as_ref().unwrap().items.is_empty());
        assert!(
            !app.drafts[&1]
                .reply
                .as_ref()
                .unwrap()
                .text
                .contains("Deleted quote")
        );
        assert_eq!(app.drafts[&1].text, "Unsent fixture");
        app.handle_event(Event::Deleted {
            channel: Some(99),
            ids: vec![2],
            keep: true,
        });
        assert!(app.messages.0[0].deleted);
    }

    #[test]
    fn narrow_search_ime_escape_preserves_the_search_panel() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.selected = Some(1);
        app.open_message_search();
        for events in [
            vec![],
            vec![],
            key(egui::Key::Escape, egui::Modifiers::NONE),
        ] {
            app.ime_active = true;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760.0, 540.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| app.render(ctx),
            );
        }
        assert!(app.message_search.is_some());
        assert_eq!(app.drafts[&1].text, "Unsent fixture");
    }

    #[test]
    fn search_ime_enter_preserves_focus_and_does_not_submit() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.selected = Some(1);
        app.open_message_search();
        for _ in 0..3 {
            let _ = gui_frame(&mut app, &ctx, vec![]);
        }
        app.ime_active = true;
        let _ = gui_frame(&mut app, &ctx, key(egui::Key::Enter, egui::Modifiers::NONE));
        assert!(ctx.memory(|m| m.has_focus(egui::Id::new("message-search"))));
        assert!(!app.message_search.as_ref().unwrap().searched);
        assert_eq!(app.drafts[&1].text, "Unsent fixture");
    }

    #[test]
    fn failed_or_stale_location_keeps_history_and_draft_and_success_opens_a_historical_window() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.selected = Some(1);
        app.request = 5;
        app.messages
            .upsert(conversation_message(100, "Current history"));
        app.pending_location = Some((10, 1));
        for (chat, request) in [(2, 10), (1, 9)] {
            app.handle_event(Event::Located {
                chat,
                id: 1,
                request,
                result: Err("stale".into()),
            });
            assert_eq!(app.pending_location, Some((10, 1)));
            assert_eq!(app.messages.0[0].id, 100);
            assert_eq!(app.request, 5);
        }
        app.handle_event(Event::Located {
            chat: 1,
            id: 1,
            request: 10,
            result: Err("offline".into()),
        });
        assert!(app.pending_location.is_none());
        assert_eq!(app.messages.0[0].id, 100);
        assert_eq!(app.request, 5);
        assert!(app.page_before.is_none());
        app.pending_location = Some((11, 1));
        let mut wrong = conversation_message(99, "Other chat");
        wrong.chat_id = 2;
        app.handle_event(Event::Located {
            chat: 1,
            id: 1,
            request: 11,
            result: Ok(ayulite_rust::search::Location {
                items: vec![(wrong, None), (conversation_message(1, "Old target"), None)],
                next_before: None,
            }),
        });
        assert_eq!(app.messages.0.len(), 1);
        assert_eq!(app.messages.0[0].id, 1);
        assert_eq!(app.request, 11);
        assert_eq!(app.page_before, Some(1));
        assert_eq!(app.scroll_target, Some(1));
        assert_eq!(app.drafts[&1].text, "Unsent fixture");
    }

    #[test]
    fn historical_return_remains_visible_after_centering_an_old_message() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.selected = Some(1);
        app.page_before = Some(60);
        app.scroll_target = Some(60);
        for id in 1..=120 {
            app.messages.upsert(conversation_message(id, "History row"));
        }
        for _ in 0..5 {
            let _ = gui_frame(&mut app, &ctx, vec![]);
        }
        let output = gui_frame(&mut app, &ctx, vec![]);
        let (position, clip) = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "К последним" => {
                    Some((t.visual_bounding_rect().center(), s.clip_rect))
                }
                _ => None,
            })
            .expect("return to latest button");
        assert!(
            clip.contains(position),
            "Return button at {position:?} clipped by {clip:?}"
        );
        let (position, clip) = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Unsent fixture" => {
                    Some((t.visual_bounding_rect().center(), s.clip_rect))
                }
                _ => None,
            })
            .expect("composer remains rendered below the return button");
        assert!(clip.contains(position), "Composer clipped by {clip:?}");
        assert!(position.y > 650.0, "Composer stays at the bottom");
    }

    #[test]
    fn oldest_history_keeps_a_return_to_latest_button() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.selected = Some(1);
        app.messages
            .upsert(conversation_message(1, "Oldest message"));
        app.page_before = Some(1);
        app.next_before = None;
        let output = gui_frame(&mut app, &ctx, vec![]);
        assert!(text_position(&output, "К последним").is_some());
    }

    #[test]
    fn search_escape_and_enter_preserve_the_composer_and_ime_blocks_ctrl_f() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.selected = Some(1);
        app.search = "Sidebar filter".into();
        for _ in 0..3 {
            let _ = gui_frame(&mut app, &ctx, vec![]);
        }
        app.ime_active = true;
        let _ = gui_frame(&mut app, &ctx, key(egui::Key::F, egui::Modifiers::CTRL));
        assert!(app.message_search.is_none());
        app.ime_active = false;
        let _ = gui_frame(&mut app, &ctx, key(egui::Key::F, egui::Modifiers::CTRL));
        app.message_search.as_mut().unwrap().query = "server search".into();
        let _ = gui_frame(&mut app, &ctx, key(egui::Key::Enter, egui::Modifiers::NONE));
        assert!(app.message_search.as_ref().unwrap().error.is_some());
        assert_eq!(app.busy, 0);
        assert_eq!(app.drafts[&1].text, "Unsent fixture");
        let _ = gui_frame(
            &mut app,
            &ctx,
            key(egui::Key::Escape, egui::Modifiers::NONE),
        );
        assert!(app.message_search.is_none());
        assert_eq!(app.search, "Sidebar filter");
        assert_eq!(app.drafts[&1].text, "Unsent fixture");
    }

    #[test]
    fn ctrl_f_focuses_message_search_without_changing_the_composer_draft() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.selected = Some(1);
        for _ in 0..3 {
            let _ = gui_frame(&mut app, &ctx, vec![]);
        }
        let _ = gui_frame(&mut app, &ctx, key(egui::Key::F, egui::Modifiers::CTRL));
        assert!(ctx.memory(|m| m.has_focus(egui::Id::new("message-search"))));
        assert_eq!(app.drafts[&1].text, "Unsent fixture");
    }

    #[test]
    fn search_shortcuts_preserve_drafts_and_respect_modals() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        for _ in 0..3 {
            let _ = gui_frame(&mut app, &ctx, vec![]);
        }
        let _ = gui_frame(&mut app, &ctx, key(egui::Key::K, egui::Modifiers::CTRL));
        assert!(
            ctx.memory(|m| m.has_focus(egui::Id::new("dialog-search"))),
            "focus={:?}, popup={}",
            ctx.memory(|m| m.focused()),
            egui::Popup::is_any_open(&ctx)
        );
        app.search = "Search fixture".into();
        let _ = gui_frame(
            &mut app,
            &ctx,
            key(egui::Key::Escape, egui::Modifiers::NONE),
        );
        assert!(app.search.is_empty());
        app.info_open = true;
        let _ = gui_frame(
            &mut app,
            &ctx,
            key(egui::Key::Escape, egui::Modifiers::NONE),
        );
        assert!(!app.info_open);
        app.settings_open = true;
        app.search = "Keep while modal".into();
        let _ = gui_frame(
            &mut app,
            &ctx,
            key(egui::Key::Escape, egui::Modifiers::NONE),
        );
        assert_eq!(app.search, "Keep while modal");
        assert_eq!(app.drafts[&1].text, "Unsent fixture");
    }

    fn text_position(output: &egui::FullOutput, value: &str) -> Option<egui::Pos2> {
        output.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text().starts_with(value) => {
                Some(t.visual_bounding_rect().center())
            }
            _ => None,
        })
    }

    fn mouse_click(
        app: &mut App,
        ctx: &egui::Context,
        pos: egui::Pos2,
        button: egui::PointerButton,
    ) -> egui::FullOutput {
        let mut output = None;
        for pressed in [true, false] {
            output = Some(gui_frame(
                app,
                ctx,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            ));
        }
        output.unwrap()
    }

    #[test]
    fn narrow_contact_modal_blocks_background_search_shortcuts() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.dialogs.push(Dialog {
            id: 1,
            name: "Fixture".into(),
            ..Default::default()
        });
        app.selected = Some(1);
        app.info_open = true;
        app.search = "Keep while info is open".into();
        let inputs = [
            vec![],
            vec![],
            key(egui::Key::K, egui::Modifiers::CTRL),
            key(egui::Key::Escape, egui::Modifiers::NONE),
        ];
        for (index, events) in inputs.into_iter().enumerate() {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760.0, 540.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| app.render(ctx),
            );
            if index == 2 {
                assert!(!ctx.memory(|m| m.has_focus(egui::Id::new("dialog-search"))));
            }
        }
        assert_eq!(app.search, "Keep while info is open");
        assert!(!app.info_open);
        assert_eq!(app.drafts[&1].text, "Unsent fixture");
    }

    #[test]
    fn message_menu_copies_only_the_exact_body() {
        let ctx = egui::Context::default();
        let mut app = ready_fixture(&ctx);
        app.appearance.motion = ayulite_rust::theme::Motion::Off;
        app.selected = Some(1);
        app.messages.0.push(ayulite_rust::model::Message {
            chat_id: 1,
            channel_id: None,
            id: 1,
            timestamp: 100,
            revision: 100,
            sequence: 0,
            outgoing: true,
            text: "Copy fixture\nSecond line".into(),
            deleted: false,
            edits: 0,
            presentation: Default::default(),
        });
        let mut output = gui_frame(&mut app, &ctx, vec![]);
        for _ in 0..3 {
            output = gui_frame(&mut app, &ctx, vec![]);
        }
        let pos = text_position(&output, "Copy fixture").expect("Message rendered");
        let output = mouse_click(&mut app, &ctx, pos, egui::PointerButton::Secondary);
        let output = if text_position(&output, "Копировать").is_some() {
            output
        } else {
            gui_frame(&mut app, &ctx, vec![])
        };
        let pos = text_position(&output, "Копировать").unwrap_or_else(|| {
            panic!(
                "Message menu: popup={}, labels={:?}",
                egui::Popup::is_any_open(&ctx),
                output
                    .shapes
                    .iter()
                    .filter_map(|s| if let egui::Shape::Text(t) = &s.shape {
                        Some(t.galley.text())
                    } else {
                        None
                    })
                    .collect::<Vec<_>>()
            )
        });
        let output = mouse_click(&mut app, &ctx, pos, egui::PointerButton::Primary);
        assert!(output.platform_output.commands.iter().any(|c| matches!(c,
            egui::OutputCommand::CopyText(text) if text == "Copy fixture\nSecond line")));
        assert_eq!(app.drafts[&1].text, "Unsent fixture");
        assert_eq!(app.busy, 0);
    }

    #[test]
    fn own_avatar_cannot_expand_or_clip_the_chat_list_header() {
        let context = egui::Context::default();
        let mut app = App::new(
            &context,
            PathBuf::new(),
            Instant::now(),
            None,
            Some("fixture".into()),
        );
        app.fatal = None;
        app.stage = Stage::Ready;
        app.dialogs_done = [true, true];
        app.dialogs = vec![Dialog {
            id: 1,
            name: "Saved messages".into(),
            saved_messages: true,
            ..Default::default()
        }];
        for _ in 0..5 {
            let _ = context.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760.0, 540.0),
                    )),
                    ..Default::default()
                },
                |ctx| app.render(ctx),
            );
        }
        let panel =
            egui::containers::panel::PanelState::load(&context, egui::Id::new("dialogs")).unwrap();
        assert!(
            panel.rect.width() <= 342.0,
            "chat list expanded to {}",
            panel.rect.width()
        );
    }

    #[test]
    fn failed_appearance_save_keeps_theme_motion_and_privacy_unchanged() {
        let context = egui::Context::default();
        let mut app = App::new(
            &context,
            PathBuf::new(),
            Instant::now(),
            None,
            Some("fixture".into()),
        );
        let root = std::env::temp_dir().join(format!(
            "ayulite-appearance-failure-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        app.profile = Some(Profile::open(&root).unwrap());
        std::fs::create_dir(root.join("appearance.dat")).unwrap();
        std::fs::write(root.join("appearance.dat/keep.txt"), b"PUBLIC-FIXTURE").unwrap();
        let before = app.appearance.clone();
        let privacy = app.settings;
        assert!(
            !app.change_appearance(Some(Theme::light()), Some(ayulite_rust::theme::Motion::Off))
        );
        assert!(app.appearance == before && app.settings == privacy);
        assert_eq!(
            std::fs::read(root.join("appearance.dat/keep.txt")).unwrap(),
            b"PUBLIC-FIXTURE"
        );
        assert!(!app.status.is_empty());
    }

    #[test]
    fn contact_avatar_stays_at_the_top_of_the_visible_info_panel() {
        fn avatars(shape: &egui::Shape, ys: &mut Vec<f32>) {
            match shape {
                egui::Shape::Circle(c) if (c.radius - 44.0).abs() < 0.1 => ys.push(c.center.y),
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        avatars(shape, ys);
                    }
                }
                _ => {}
            }
        }
        let context = egui::Context::default();
        let mut app = App::new(
            &context,
            PathBuf::new(),
            Instant::now(),
            None,
            Some("fixture".into()),
        );
        app.fatal = None;
        app.stage = Stage::Ready;
        app.selected = Some(1);
        app.info_open = true;
        app.appearance.motion = ayulite_rust::theme::Motion::Off;
        app.appearance.install(&context);
        app.dialogs = vec![Dialog {
            id: 1,
            name: "Public contact".into(),
            ..Default::default()
        }];
        let mut ys = Vec::new();
        for _ in 0..3 {
            let output = context.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1100.0, 760.0),
                    )),
                    ..Default::default()
                },
                |ctx| app.render(ctx),
            );
            for shape in output.shapes {
                avatars(&shape.shape, &mut ys);
            }
        }
        assert!(
            ys.iter().any(|y| (50.0..250.0).contains(y)),
            "avatar centers: {ys:?}"
        );
    }
    #[test]
    fn automatic_folder_snapshot_is_not_a_save_acknowledgement() {
        let context = egui::Context::default();
        let mut app = App::new(
            &context,
            PathBuf::new(),
            Instant::now(),
            None,
            Some("fixture".into()),
        );
        app.pending_folder = Some(2);
        app.folder_editor = Some(ChatFolder {
            id: 2,
            title: "Unsaved".into(),
            ..Default::default()
        });
        app.handle_event(Event::Folders(vec![ChatFolder {
            id: 2,
            title: "Old".into(),
            ..Default::default()
        }]));
        assert_eq!(app.folder_editor.as_ref().unwrap().title, "Unsaved");
        app.handle_event(Event::Status("Synthetic rejected save".into()));
        app.handle_event(Event::Finished);
        assert!(
            app.folder_editor.is_some(),
            "a failed save must retain edits"
        );
        app.pending_folder = Some(2);
        app.handle_event(Event::FolderSaved(Box::new(ChatFolder {
            id: 2,
            title: "Saved".into(),
            ..Default::default()
        })));
        assert!(app.folder_editor.is_none());
        assert_eq!(app.folders[0].title, "Saved");
    }

    #[test]
    fn cancelled_qr_cannot_restore_an_old_credential_or_survive_reconnect() {
        let context = egui::Context::default();
        let mut app = App::new(
            &context,
            PathBuf::new(),
            Instant::now(),
            None,
            Some("fixture".into()),
        );
        app.stage = Stage::Phone;
        let first = app.qr_flow.start();
        let expires = (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 30) as i32;
        app.cancel_qr();
        app.accept_qr(LoginQr::new(first, expires, b"PUBLIC-OLD-FIXTURE").unwrap());
        assert!(app.qr.is_none() && app.qr_code.is_none());
        let current = app.qr_flow.start();
        app.accept_qr(LoginQr::new(current, expires, b"PUBLIC-CURRENT-FIXTURE").unwrap());
        assert!(app.qr.is_some() && app.qr_code.is_some());
        app.set_stage(Stage::Password);
        assert!(app.qr.is_none() && app.qr_flow.generation().is_none());
        app.set_stage(Stage::Connecting);
        assert!(app.qr_code.is_none());
    }

    #[test]
    fn dialog_metadata_move_keeps_one_row_and_changes_archive_membership() {
        let mut dialogs = vec![Dialog {
            id: 7,
            name: "Fixture".into(),
            ..Default::default()
        }];
        let folders = vec![ChatFolder {
            id: 2,
            title: "Fixture".into(),
            include: vec![7],
            ..Default::default()
        }];
        merge_dialogs(
            &mut dialogs,
            vec![Dialog {
                id: 7,
                name: "Updated".into(),
                archived: true,
                unread: 4,
                ..Default::default()
            }],
        );
        assert_eq!(dialogs.len(), 1);
        assert!(sorted_dialogs(&dialogs, Scope::All, &folders).is_empty());
        assert_eq!(
            sorted_dialogs(&dialogs, Scope::Archive, &folders)[0].unread,
            4
        );
        assert_eq!(
            sorted_dialogs(&dialogs, Scope::Custom(2), &folders)[0].name,
            "Updated"
        );
    }

    #[test]
    fn reconnect_clears_login_secrets_but_preserves_unsent_drafts() {
        let context = egui::Context::default();
        let mut app = App::new(
            &context,
            PathBuf::new(),
            Instant::now(),
            None,
            Some("fixture".into()),
        );
        app.drafts.entry(1).or_default().text = "Public unsent fixture".into();
        for stage in [Stage::Code, Stage::Password] {
            app.stage = stage;
            app.secret = "Public synthetic secret".into();
            app.login = true;
            app.set_stage(Stage::Connecting);
            assert!(
                app.secret.is_empty(),
                "reconnect kept the previous login secret"
            );
            assert!(!app.login);
            app.set_stage(Stage::Phone);
            assert!(app.secret.is_empty());
            assert_eq!(app.drafts[&1].text, "Public unsent fixture");
        }
    }
    #[test]
    fn settings_exposes_telegram_sections_without_opening_an_account() {
        let context = egui::Context::default();
        let mut app = App::new(
            &context,
            PathBuf::new(),
            Instant::now(),
            None,
            Some("fixture".into()),
        );
        app.fatal = None;
        app.settings_open = true;
        let mut text = String::new();
        fn collect(shape: &egui::epaint::Shape, text: &mut String) {
            match shape {
                egui::epaint::Shape::Text(s) => {
                    text.push_str(s.galley.text());
                    text.push('\n');
                }
                egui::epaint::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, text);
                    }
                }
                _ => {}
            }
        }
        for _ in 0..2 {
            let output = context.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760.0, 540.0),
                    )),
                    ..Default::default()
                },
                |ctx| app.render(ctx),
            );
            for shape in output.shapes {
                collect(&shape.shape, &mut text);
            }
        }
        for label in [
            "Настройки",
            "Конфиденциальность",
            "Настройки чатов",
            "Продвинутые настройки",
            "Язык",
        ] {
            assert!(text.contains(label), "missing settings section: {label}");
        }
        assert!(
            app.settings_open,
            "opening settings must not immediately dismiss the modal"
        );
    }
    #[test]
    fn welcome_settings_and_chat_render_without_a_network_or_account() {
        let context = egui::Context::default();
        let mut app = App::new(
            &context,
            PathBuf::new(),
            Instant::now(),
            None,
            Some("fixture: no profile is opened".into()),
        );
        app.fatal = None;
        for stage in [
            Stage::Connecting,
            Stage::Phone,
            Stage::Code,
            Stage::Password,
            Stage::Ready,
        ] {
            app.stage = stage;
            app.login = true;
            app.settings_open = true;
            if stage == Stage::Ready {
                app.dialogs.push(Dialog {
                    id: 1,
                    name: "Public test fixture".into(),
                    ..Default::default()
                });
                app.selected = Some(1);
                app.messages.0.push(ayulite_rust::model::Message {
                    chat_id: 1,
                    channel_id: None,
                    id: 1,
                    timestamp: 100,
                    revision: 100,
                    sequence: 0,
                    outgoing: false,
                    text: "Public test message".into(),
                    deleted: true,
                    edits: 1,
                    presentation: Default::default(),
                });
                app.versions = Some((1, 1, vec!["Public old text".into()]));
            }
            for size in [egui::vec2(1100.0, 760.0), egui::vec2(760.0, 540.0)] {
                for page in [
                    crate::settings::Page::Main,
                    crate::settings::Page::AyuLite,
                    crate::settings::Page::Privacy,
                    crate::settings::Page::Advanced,
                    crate::settings::Page::Connection,
                    crate::settings::Page::About,
                    crate::settings::Page::Appearance,
                ] {
                    app.settings_panel.page = page;
                    let output = context.run(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                            ..Default::default()
                        },
                        |ctx| app.render(ctx),
                    );
                    assert!(!output.shapes.is_empty());
                }
            }
        }
    }
}
