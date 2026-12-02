use crate::chat_ui::{archive_row, dialog_row, folder_button, icon_button, paint_qr, unread_badge};
use crate::ui_icons::{Icon, Icons};
use ayulite_rust::{
    backend::{Backend, Command, Dialog, Event, Stage},
    folders::{ChatFolder, Scope, sorted_dialogs},
    model::{Draft, MessageWindow},
    policy::Settings,
    profile::Profile,
    qr::{LoginQr, QrFlow},
};
use eframe::egui::{self, Color32, RichText};
use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

const MUTED: Color32 = Color32::from_rgb(127, 145, 164);
const PANEL: Color32 = Color32::from_rgb(23, 33, 43);
const RAIL: Color32 = Color32::from_rgb(14, 22, 33);
const ACTIVE: Color32 = Color32::from_rgb(43, 82, 120);
const TEXT: Color32 = Color32::from_rgb(245, 245, 245);
const ACCENT: Color32 = Color32::from_rgb(104, 190, 228);

pub struct App {
    backend: Option<Backend>,
    profile: Option<Profile>,
    settings: Settings,
    stage: Stage,
    status: String,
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
        context.set_visuals(egui::Visuals::dark());
        let mut style = (*context.style()).clone();
        style.visuals.panel_fill = PANEL;
        style.visuals.override_text_color = Some(TEXT);
        style.visuals.widgets.noninteractive.bg_stroke = egui::Stroke::NONE;
        style.visuals.window_fill = Color32::from_rgb(26, 38, 52);
        style.visuals.extreme_bg_color = Color32::from_rgb(16, 25, 35);
        style.visuals.selection.bg_fill = Color32::from_rgb(40, 90, 119);
        style.visuals.selection.stroke.color = Color32::WHITE;
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 8.0);
        style
            .text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(16.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, egui::FontId::proportional(16.0));
        context.set_style(style);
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
            backend,
            profile,
            settings,
            stage: Stage::Connecting,
            status: String::new(),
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

    fn set_stage(&mut self, stage: Stage) {
        self.stage = stage;
        self.status.clear();
        if stage != Stage::Phone {
            self.cancel_qr();
        }
        if stage == Stage::Connecting {
            self.secret.zeroize();
            self.login = false;
            self.dialogs.clear();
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
                    self.messages.0.clear();
                    self.next_before = next_before;
                    for message in messages {
                        if message.chat_id == chat {
                            self.messages.upsert(message);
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
        let request = self.request.wrapping_add(1);
        if self.send(Command::Open {
            chat,
            request,
            before,
        }) {
            self.selected = Some(chat);
            self.request = request;
            self.messages.0.clear();
            self.next_before = None;
            self.versions = None;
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
                ui.label(RichText::new(&self.connection_route).small().color(MUTED));
                if let Some(error) = &self.connection_error {
                    ui.add_space(10.0);
                    ui.add(egui::Label::new(RichText::new(error).color(MUTED)).wrap());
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
                            .color(RAIL),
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
                                ui.label(RichText::new(n).color(ACCENT).strong());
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
                ui.label(RichText::new("Telegram на вашем компьютере").color(MUTED));
                ui.add_space(32.0);
                if ui
                    .add_sized(
                        [260.0, 46.0],
                        egui::Button::new("НАЧАТЬ ОБЩЕНИЕ").fill(ACTIVE),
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
                    .color(MUTED),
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
                                .fill(ACTIVE)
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
        let mut chosen_scope = None;
        let mut edit = None;
        let mut create = false;
        egui::SidePanel::left("folder-rail")
            .exact_width(72.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(RAIL))
            .show(context, |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                let menu = icon_button(ui, &self.icons, Icon::Menu, "Меню", egui::vec2(72.0, 54.0));
                menu.context_menu(|ui| {
                    if ui.button("Настройки").clicked() {
                        self.settings_open = true;
                        ui.close();
                    }
                    if ui.button("Папки с чатами").clicked() {
                        self.folders_open = true;
                        ui.close();
                    }
                });
                if menu.clicked() {
                    self.settings_panel.page = crate::settings::Page::Main;
                    self.settings_open = true;
                }
                egui::ScrollArea::vertical()
                    .id_salt("folder-rail-scroll")
                    .show(ui, |ui| {
                        if folder_button(
                            ui,
                            &self.icons,
                            Icon::All,
                            "Все чаты",
                            self.scope == Scope::All,
                            unread_badge(self.dialogs.iter().filter(|d| !d.archived)),
                        )
                        .clicked()
                        {
                            chosen_scope = Some(Scope::All);
                        }
                        for folder in &self.folders {
                            let icon = if folder.groups && !folder.broadcasts {
                                Icon::Groups
                            } else if folder.broadcasts && !folder.groups {
                                Icon::Channels
                            } else {
                                if folder.emoticon.as_deref() == Some("💼") {
                                    Icon::Work
                                } else {
                                    Icon::Folder
                                }
                            };
                            let response = folder_button(
                                ui,
                                &self.icons,
                                icon,
                                &folder.title,
                                self.scope == Scope::Custom(folder.id),
                                unread_badge(self.dialogs.iter().filter(|d| folder.contains(d))),
                            );
                            if response.clicked() {
                                chosen_scope = Some(Scope::Custom(folder.id));
                            }
                            response.context_menu(|ui| {
                                if self.busy != 0 {
                                    ui.label("Дождись завершения действия");
                                    return;
                                }
                                if ui.button("Изменить папку").clicked() {
                                    edit = Some(folder.clone());
                                    ui.close();
                                }
                            });
                        }
                        let response =
                            folder_button(ui, &self.icons, Icon::Settings, "Папки", false, 0);
                        if response.clicked() {
                            self.folders_open = true;
                        }
                        response.context_menu(|ui| {
                            if ui.button("Создать папку").clicked() {
                                create = true;
                                ui.close();
                            }
                        });
                    });
            });
        if let Some(scope) = chosen_scope {
            self.scope = scope;
            self.search.clear();
        }
        if let Some(folder) = edit {
            self.folder_editor = Some(folder);
        }
        if create {
            self.new_folder();
        }
        let mut selection = None;
        let mut command = None;
        let mut folder_change = None;
        egui::SidePanel::left("dialogs")
            .resizable(true)
            .default_width(326.0)
            .width_range(250.0..=450.0)
            .frame(egui::Frame::new().fill(PANEL))
            .show(context, |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(10, 9))
                    .show(ui, |ui| {
                        ui.visuals_mut().widgets.inactive.corner_radius = 18.into();
                        ui.horizontal(|ui| {
                            if self.scope == Scope::Archive
                                && icon_button(
                                    ui,
                                    &self.icons,
                                    Icon::Back,
                                    "Назад из архива",
                                    egui::vec2(28.0, 35.0),
                                )
                                .clicked()
                            {
                                self.scope = Scope::All;
                            }
                            egui::Frame::new()
                                .fill(Color32::from_rgb(36, 47, 61))
                                .corner_radius(18)
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.search)
                                            .hint_text(if self.scope == Scope::Archive {
                                                "Поиск в архиве"
                                            } else {
                                                "Поиск"
                                            })
                                            .desired_width(f32::INFINITY)
                                            .min_size(egui::vec2(0.0, 35.0))
                                            .char_limit(256)
                                            .margin(egui::Margin::symmetric(14, 6))
                                            .frame(false),
                                    )
                                    .on_hover_text("Поиск по загруженным чатам");
                                });
                        });
                    });
                egui::ScrollArea::vertical()
                    .id_salt(("dialog-list", self.scope))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.scope == Scope::All && self.search.is_empty() {
                            let archives = self
                                .dialogs
                                .iter()
                                .filter(|d| d.archived)
                                .collect::<Vec<_>>();
                            let preview = archives
                                .iter()
                                .take(3)
                                .map(|d| d.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ");
                            if archive_row(
                                ui,
                                &self.icons,
                                &preview,
                                unread_badge(archives.into_iter()),
                            )
                            .clicked()
                            {
                                self.scope = Scope::Archive;
                            }
                        }
                        let query = self.search.to_lowercase();
                        let dialogs = sorted_dialogs(&self.dialogs, self.scope, &self.folders);
                        let mut count = 0;
                        for dialog in dialogs {
                            if !query.is_empty() && !dialog.name.to_lowercase().contains(&query) {
                                continue;
                            }
                            count += 1;
                            let response = dialog_row(
                                ui,
                                &self.icons,
                                dialog,
                                self.selected == Some(dialog.id),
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
                        let done = match self.scope {
                            Scope::All => self.dialogs_done[0],
                            Scope::Archive => self.dialogs_done[1],
                            Scope::Custom(_) => self.dialogs_done.iter().all(|d| *d),
                        };
                        if count == 0 {
                            ui.add_space(28.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new(if !query.is_empty() {
                                        "Ничего не найдено"
                                    } else if done {
                                        "Здесь пока нет чатов"
                                    } else {
                                        "Загрузка чатов…"
                                    })
                                    .color(MUTED),
                                );
                            });
                        }
                        if !done {
                            ui.add_space(8.0);
                            if ui
                                .add_enabled(
                                    self.busy == 0,
                                    egui::Button::new("Загрузить ещё")
                                        .frame(false)
                                        .min_size(egui::vec2(ui.available_width(), 40.0)),
                                )
                                .clicked()
                            {
                                command = Some(Command::Dialogs);
                            }
                        }
                    });
            });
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
                    ui.label(RichText::new("Выбери диалог слева").size(22.0).color(MUTED));
                });
            });
            return;
        };
        let mut archive_action = None;
        egui::TopBottomPanel::top("chat-header")
            .exact_height(54.0)
            .frame(
                egui::Frame::new()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::symmetric(20, 6)),
            )
            .show(context, |ui| {
                ui.horizontal(|ui| {
                    let dialog = self.dialogs.iter().find(|d| d.id == chat);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(
                            RichText::new(dialog.map_or("Диалог", |d| d.name.as_str()))
                                .size(16.0)
                                .strong(),
                        );
                        ui.label(
                            RichText::new(if dialog.is_some_and(|d| d.archived) {
                                "В архиве"
                            } else if self.settings.ghost {
                                "Ghost Mode"
                            } else {
                                "Telegram"
                            })
                            .size(13.0)
                            .color(MUTED),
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
                        ui.add_enabled_ui(false, |ui| {
                            icon_button(
                                ui,
                                &self.icons,
                                Icon::Search,
                                "Поиск в переписке пока недоступен",
                                egui::vec2(36.0, 40.0),
                            );
                        });
                    });
                });
            });
        if let Some(archived) = archive_action {
            self.send(Command::Archive { chat, archived });
        }
        egui::TopBottomPanel::bottom("composer")
            .frame(
                egui::Frame::new()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::symmetric(6, 5)),
            )
            .show(context, |ui| {
                let mut send = false;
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
                    let draft = self.drafts.entry(chat).or_default();
                    let response = ui.add_sized(
                        [available, 36.0],
                        egui::TextEdit::multiline(&mut draft.text)
                            .hint_text("Написать сообщение…")
                            .desired_rows(1)
                            .char_limit(4096)
                            .frame(false)
                            .margin(egui::Margin::symmetric(6, 8)),
                    );
                    send |= response.has_focus()
                        && ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter));
                    ui.add_enabled_ui(false, |ui| {
                        icon_button(
                            ui,
                            &self.icons,
                            Icon::Emoji,
                            "Стикеры пока недоступны",
                            egui::vec2(34.0, 42.0),
                        );
                    });
                    ui.add_enabled_ui(!draft.pending() && !draft.text.trim().is_empty(), |ui| {
                        send |= icon_button(
                            ui,
                            &self.icons,
                            Icon::Send,
                            "Отправить · Ctrl+Enter",
                            egui::vec2(38.0, 42.0),
                        )
                        .clicked();
                    });
                });
                if send {
                    self.nonce = self.nonce.wrapping_add(1);
                    let nonce = self.nonce;
                    if let Some(text) = self.drafts.get_mut(&chat).and_then(|d| d.begin(nonce))
                        && !self.send(Command::Send { chat, nonce, text })
                    {
                        self.drafts
                            .get_mut(&chat)
                            .expect("existing draft")
                            .finish(nonce, false);
                    }
                }
            });
        egui::CentralPanel::default().frame(egui::Frame::central_panel(&context.style()).fill(Color32::from_rgb(15,25,35))).show(context,|ui| {
            let mut older = None;
            let mut edits = None;
            egui::ScrollArea::vertical().id_salt(("history",chat,self.request)).stick_to_bottom(true).show(ui,|ui| {
                if self.next_before.is_some() || self.busy > 0 {
                    ui.horizontal(|ui| {
                        if ui.add_enabled(self.busy == 0,egui::Button::new("Предыдущие сообщения").frame(false).small()).clicked() {older=self.next_before;}
                        if ui.add_enabled(self.busy == 0,egui::Button::new("К последним").frame(false).small()).clicked() {older=Some(0);}
                        if self.busy>0 {ui.spinner();}
                    });
                }
                if self.messages.0.is_empty() && self.busy == 0 { ui.label("В этой части истории пока нет сохранённых сообщений"); }
                for message in &self.messages.0 {
                    ui.push_id(message.id,|ui| {
                        let fill = if message.outgoing { ACTIVE } else { Color32::from_rgb(24,37,51) };
                        ui.with_layout(egui::Layout::top_down(if message.outgoing {egui::Align::RIGHT} else {egui::Align::LEFT}),|ui| {
                            egui::Frame::new().fill(fill).corner_radius(8).inner_margin(12).show(ui,|ui| {
                                ui.set_max_width((ui.available_width()*0.85).clamp(180.0,740.0));
                                ui.add(egui::Label::new(&message.text).wrap().selectable(true));
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new(crate::chat_ui::display_time(message.timestamp)).small().color(MUTED));
                                    if message.deleted { ui.label(RichText::new("Удалено · сохранено локально").small().color(Color32::from_rgb(240,159,143))); }
                                    if message.edits > 0 && ui.small_button(format!("Правки: {}",message.edits)).clicked() { edits = Some(message.id); }
                                });
                            });
                        });
                    });
                }
            });
            if let Some(before) = older { self.open(chat,if before == 0 {None} else {Some(before)}); }
            if let Some(id) = edits { self.send(Command::Edits {chat,id}); }
        });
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
                        .fill(PANEL)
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
                            .color(MUTED),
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
                            egui::Button::new("Создать папку").fill(ACTIVE),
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
        let response=egui::Modal::new(egui::Id::new("folder-editor")).frame(egui::Frame::new().fill(PANEL).corner_radius(8).inner_margin(20)).show(context,|ui| {
            ui.set_width(400.0_f32.min(context.content_rect().width()-72.0));
            ui.horizontal(|ui| { ui.heading(if self.folders.iter().any(|f| f.id == folder.id) {"Изменить папку"} else {"Новая папка"}); ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui| { if ui.button("×").clicked() {keep=false;} }); });
            ui.add_space(12.0);
            let editable = folder.editable() && self.busy == 0;
            if !folder.editable() { ui.label("Общая папка: просмотр доступен, редактирование пока не перенесено"); }
            ui.add_enabled_ui(editable,|ui| {
                ui.label(RichText::new("Название папки").color(ACCENT));
                ui.add(egui::TextEdit::singleline(&mut folder.title).char_limit(12).hint_text("Например, Работа").desired_width(f32::INFINITY));
            });
            ui.add_space(12.0);
            egui::ScrollArea::vertical().id_salt("folder-editor-content").max_height((context.content_rect().height()-260.0).max(100.0)).show(ui,|ui| {
                ui.add_enabled_ui(editable,|ui| {
                    ui.label(RichText::new("Включённые типы чатов").color(ACCENT));
                    ui.horizontal_wrapped(|ui| { ui.checkbox(&mut folder.contacts,"Контакты"); ui.checkbox(&mut folder.non_contacts,"Не из контактов"); ui.checkbox(&mut folder.groups,"Группы"); ui.checkbox(&mut folder.broadcasts,"Каналы"); ui.checkbox(&mut folder.bots,"Боты"); });
                    ui.add_space(8.0); ui.label(RichText::new("Исключить").color(ACCENT));
                    ui.checkbox(&mut folder.exclude_muted,"Без уведомлений"); ui.checkbox(&mut folder.exclude_read,"Прочитанные"); ui.checkbox(&mut folder.exclude_archived,"Архивированные");
                    ui.add_space(12.0); ui.label(RichText::new("Добавить отдельные чаты").color(ACCENT));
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
                    if !self.dialogs_done.iter().all(|d| *d) { ui.label(RichText::new("В списке только загруженные чаты. Остальные участники существующей папки сохранятся").small().color(MUTED)); }
                    if !folder.exclude.is_empty() { ui.label(RichText::new(format!("Явных исключений: {}. Убрать чат можно через его контекстное меню",folder.exclude.len())).small().color(MUTED)); }
                });
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                save = ui.add_enabled(editable && !folder.title.trim().is_empty(),egui::Button::new("Сохранить").fill(ACTIVE)).clicked();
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
        let editable = self.busy == 0 && self.fatal.is_none() && self.profile.is_some();
        let actions = self.settings_panel.show(
            context,
            &mut self.settings,
            self.stage,
            editable,
            &self.connection_route,
            self.connection_error.as_deref(),
        );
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
            },
        ];
        match screen.as_str() {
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
            if !self.preview_requested && context.cumulative_pass_nr() >= 4 {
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
        if let Some(duration) = self.benchmark {
            if self.started.elapsed() >= duration {
                context.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                context.request_repaint_after(duration.saturating_sub(self.started.elapsed()));
            }
        }
        if !self.status.is_empty() {
            egui::TopBottomPanel::bottom("status")
                .frame(egui::Frame::new().fill(RAIL).inner_margin(8))
                .show(context, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(&self.status)
                                .size(13.0)
                                .color(Color32::from_rgb(255, 190, 126)),
                        );
                        if ui.small_button("×").clicked() {
                            self.status.clear();
                        }
                    });
                });
        }
        if self.stage != Stage::Ready {
            egui::TopBottomPanel::top("intro-top")
                .exact_height(40.0)
                .frame(egui::Frame::new().fill(PANEL))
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
            self.sidebar(context);
            self.chat(context);
        } else {
            egui::CentralPanel::default().show(context, |ui| self.welcome(ui));
        }
        if self.settings_open {
            self.settings(context);
        }
        self.folder_dialogs(context);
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
                                .color(MUTED),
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
