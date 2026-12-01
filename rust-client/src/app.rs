use ayulite_rust::{
    backend::{Backend, Command, Dialog, Event, Stage},
    model::{Draft, MessageWindow},
    policy::Settings,
    profile::Profile,
};
use eframe::egui::{self, Color32, RichText};
use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

const MUTED: Color32 = Color32::from_rgb(153, 172, 190);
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
    dialogs_done: bool,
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
        style.visuals.panel_fill = Color32::from_rgb(23, 33, 45);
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
        let backend = if let Some(profile) = profile.as_ref() {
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
        Self {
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
            dialogs_done: false,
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
        }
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
        if stage == Stage::Connecting {
            self.secret.zeroize();
            self.login = false;
            self.dialogs.clear();
            self.dialogs_done = false;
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
                Event::Finished => self.busy = self.busy.saturating_sub(1),
                Event::Fatal(error) => {
                    self.fatal = Some(error);
                    self.busy = 0;
                }
                Event::Dialogs { items, done } => {
                    self.dialogs_done |= done;
                    for dialog in items {
                        if let Some(existing) = self.dialogs.iter_mut().find(|d| d.id == dialog.id)
                        {
                            existing.name = dialog.name;
                        } else if self.dialogs.len() < 2000 {
                            self.dialogs.push(dialog);
                        }
                    }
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

    fn welcome(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.13).max(16.0));
            ui.image((self.logo.id(), egui::vec2(104.0, 104.0)));
            ui.add_space(14.0);
            ui.heading(RichText::new("AyuLite Rust").size(30.0));
            ui.label(RichText::new("Первая экспериментальная версия").color(MUTED));
            ui.add_space(14.0);
            ui.label("Текстовые диалоги, сохранение удалённых сообщений и история правок.");
            ui.label(
                RichText::new("Медиа, звонки и остальные функции AyuGram ещё переносятся.")
                    .color(MUTED),
            );
            ui.add_space(24.0);
            if self.stage == Stage::Connecting {
                ui.spinner();
                ui.label("Подключение к Telegram…");
                ui.label(RichText::new(&self.connection_route).small().color(MUTED));
                if let Some(error) = &self.connection_error {
                    ui.add_space(8.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(error).color(Color32::from_rgb(240, 178, 142)),
                        )
                        .wrap(),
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
            } else if !self.login {
                if ui.button("Войти в Telegram").clicked() {
                    self.login = true;
                }
                ui.label(
                    RichText::new("Можно пока оставить клиент на этом экране.")
                        .small()
                        .color(MUTED),
                );
            } else {
                ui.scope(|ui| {
                    ui.set_max_width(360.0);
                    let prompt = match self.stage {
                        Stage::Phone => "Телефон с кодом страны",
                        Stage::Code => "Код из Telegram",
                        _ => "Пароль двухэтапной проверки",
                    };
                    ui.label(prompt);
                    let response = if self.stage == Stage::Phone {
                        ui.add_sized(
                            [320.0, 36.0],
                            egui::TextEdit::singleline(&mut self.phone)
                                .hint_text("+79991234567")
                                .char_limit(32),
                        )
                    } else {
                        ui.add_sized(
                            [320.0, 36.0],
                            egui::TextEdit::singleline(&mut self.secret)
                                .password(true)
                                .char_limit(256),
                        )
                    };
                    let submit = ui
                        .add_enabled(
                            self.busy == 0,
                            egui::Button::new(if self.stage == Stage::Phone {
                                "Получить код"
                            } else {
                                "Продолжить"
                            }),
                        )
                        .clicked()
                        || (response.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            && self.busy == 0);
                    if submit {
                        let command = match self.stage {
                            Stage::Phone => Command::Phone(Zeroizing::new(self.phone.clone())),
                            Stage::Code => {
                                Command::Code(Zeroizing::new(std::mem::take(&mut self.secret)))
                            }
                            _ => {
                                Command::Password(Zeroizing::new(std::mem::take(&mut self.secret)))
                            }
                        };
                        self.send(command);
                    }
                    if self.stage != Stage::Phone
                        && self.busy == 0
                        && ui.button("Другой номер / новый код").clicked()
                    {
                        self.stage = Stage::Phone;
                        self.secret.zeroize();
                    }
                    ui.label(
                        RichText::new("Вход выполняется только в этом окне.")
                            .small()
                            .color(MUTED),
                    );
                });
            }
        });
    }

    fn sidebar(&mut self, context: &egui::Context) {
        egui::SidePanel::left("dialogs")
            .resizable(true)
            .default_width(286.0)
            .width_range(220.0..=450.0)
            .show(context, |ui| {
                ui.add_space(5.0);
                ui.horizontal(|ui| {
                    ui.heading("Диалоги");
                    if ui.button("Настройки").clicked() {
                        self.settings_panel.page = crate::settings::Page::Main;
                        self.settings_open = true;
                    }
                });
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("Поиск в загруженных диалогах")
                        .desired_width(f32::INFINITY)
                        .char_limit(256),
                );
                ui.separator();
                let query = self.search.to_lowercase();
                let mut selection = None;
                egui::ScrollArea::vertical()
                    .id_salt("dialog-list")
                    .show(ui, |ui| {
                        for dialog in &self.dialogs {
                            if !query.is_empty() && !dialog.name.to_lowercase().contains(&query) {
                                continue;
                            }
                            let selected = self.selected == Some(dialog.id);
                            if ui
                                .add_sized(
                                    [ui.available_width(), 48.0],
                                    egui::Button::selectable(selected, &dialog.name),
                                )
                                .clicked()
                            {
                                selection = Some(dialog.id);
                            }
                        }
                        if self.dialogs.is_empty() {
                            ui.label("Диалоги загружаются…");
                        }
                        if !self.dialogs_done
                            && ui
                                .add_enabled(self.busy == 0, egui::Button::new("Загрузить ещё"))
                                .clicked()
                        {
                            self.send(Command::Dialogs);
                        }
                    });
                if let Some(chat) = selection {
                    self.open(chat, None);
                }
            });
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
        egui::TopBottomPanel::top("chat-header").show(context, |ui| {
            ui.add_space(5.0);
            ui.heading(
                self.dialogs
                    .iter()
                    .find(|d| d.id == chat)
                    .map_or("Диалог", |d| d.name.as_str()),
            );
            ui.label(
                RichText::new(if self.settings.ghost {
                    "Ghost Mode · отметки прочтения отключены"
                } else {
                    "Отметки прочтения включены"
                })
                .small()
                .color(MUTED),
            );
            ui.add_space(5.0);
        });
        egui::TopBottomPanel::bottom("composer").show(context, |ui| {
            ui.add_space(6.0);
            let mut send = false;
            {
                let draft = self.drafts.entry(chat).or_default();
                let response = ui.add(
                    egui::TextEdit::multiline(&mut draft.text)
                        .hint_text("Написать сообщение…")
                        .desired_rows(2)
                        .desired_width(f32::INFINITY)
                        .char_limit(4096),
                );
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !draft.pending() && !draft.text.trim().is_empty(),
                            egui::Button::new("Отправить"),
                        )
                        .clicked()
                    {
                        send = true;
                    }
                    ui.label(RichText::new("Ctrl+Enter — отправить").small().color(MUTED));
                    if draft.pending() {
                        ui.label("Отправка…");
                    }
                });
                send |= response.has_focus()
                    && ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter));
            }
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
            ui.add_space(4.0);
        });
        egui::CentralPanel::default().frame(egui::Frame::central_panel(&context.style()).fill(Color32::from_rgb(15,25,35))).show(context,|ui| {
            let mut older = None;
            let mut edits = None;
            egui::ScrollArea::vertical().id_salt(("history",chat,self.request)).stick_to_bottom(true).show(ui,|ui| {
                ui.horizontal(|ui| {
                    if ui.add_enabled(self.busy == 0 && self.next_before.is_some(),egui::Button::new("Более ранние")).clicked() { older = self.next_before; }
                    if ui.add_enabled(self.busy == 0,egui::Button::new("К последним")).clicked() { older = Some(0); }
                    if self.busy > 0 { ui.label(RichText::new("Загрузка…").color(MUTED)); }
                });
                if self.messages.0.is_empty() && self.busy == 0 { ui.label("В этой части истории пока нет сохранённых сообщений"); }
                for message in &self.messages.0 {
                    ui.push_id(message.id,|ui| {
                        let fill = if message.outgoing { Color32::from_rgb(35,69,89) } else { Color32::from_rgb(29,44,59) };
                        ui.with_layout(egui::Layout::top_down(if message.outgoing {egui::Align::RIGHT} else {egui::Align::LEFT}),|ui| {
                            egui::Frame::new().fill(fill).corner_radius(8).inner_margin(12).show(ui,|ui| {
                                ui.set_max_width((ui.available_width()*0.85).clamp(180.0,740.0));
                                ui.label(RichText::new(if message.outgoing {"Вы"} else {"Входящее сообщение"}).small().color(ACCENT));
                                ui.add(egui::Label::new(&message.text).wrap().selectable(true));
                                ui.horizontal_wrapped(|ui| {
                                    let seconds = message.timestamp.rem_euclid(86400);
                                    ui.label(RichText::new(format!("{:02}:{:02} UTC",seconds/3600,(seconds/60)%60)).small().color(MUTED));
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
        egui::TopBottomPanel::bottom("status").show(context, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "AyuLite Rust {} · экспериментальная сборка",
                        env!("CARGO_PKG_VERSION")
                    ))
                    .small()
                    .color(MUTED),
                );
                if !self.status.is_empty() {
                    ui.label(
                        RichText::new(&self.status)
                            .small()
                            .color(Color32::from_rgb(255, 190, 126)),
                    );
                }
                if self.stage != Stage::Ready && ui.small_button("Настройки").clicked() {
                    self.settings_panel.page = crate::settings::Page::Main;
                    self.settings_open = true;
                }
            });
        });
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

#[cfg(test)]
mod tests {
    use super::*;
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
