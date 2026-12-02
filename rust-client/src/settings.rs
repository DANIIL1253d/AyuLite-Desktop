use ayulite_rust::theme::{Appearance, Motion, colors, motion};
use ayulite_rust::{backend::Stage, network::ConnectionMode, policy::Settings};
use eframe::egui::{self, Color32, RichText};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Main,
    AyuLite,
    Privacy,
    Advanced,
    Connection,
    About,
    Appearance,
}

#[derive(Default)]
pub struct Actions {
    pub close: bool,
    pub login: bool,
    pub reconnect: bool,
    pub folders: bool,
    pub import_theme: bool,
    pub theme_preset: Option<u8>,
}

pub struct Panel {
    pub page: Page,
    icons: Vec<egui::TextureHandle>,
    logo: egui::TextureHandle,
}

impl Panel {
    pub fn new(context: &egui::Context, logo: &egui::TextureHandle) -> Self {
        let files: &[(&str, &[u8])] = &[
            ("profile", include_bytes!("../assets/settings/profile.png")),
            (
                "notifications",
                include_bytes!("../assets/settings/info_notifications.png"),
            ),
            ("privacy", include_bytes!("../assets/settings/lock.png")),
            (
                "chats",
                include_bytes!("../assets/settings/chat_bubble.png"),
            ),
            (
                "folders",
                include_bytes!("../assets/settings/show_in_folder.png"),
            ),
            ("advanced", include_bytes!("../assets/settings/manage.png")),
            ("devices", include_bytes!("../assets/settings/unmute.png")),
            (
                "power",
                include_bytes!("../assets/settings/power_usage.png"),
            ),
            (
                "language",
                include_bytes!("../assets/settings/translate.png"),
            ),
        ];
        let icons = files
            .iter()
            .map(|(name, data)| {
                let image = eframe::icon_data::from_png_bytes(data).expect("Bundled Telegram icon");
                // Telegram's raster icon assets encode their mask in grayscale.
                let pixels = image
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| Color32::from_white_alpha(p[0]))
                    .collect();
                context.load_texture(
                    *name,
                    egui::ColorImage::new([image.width as usize, image.height as usize], pixels),
                    Default::default(),
                )
            })
            .collect();
        #[cfg(not(feature = "ui-preview"))]
        let page = Page::Main;
        #[cfg(feature = "ui-preview")]
        let page = match std::env::var("AYULITE_PREVIEW_PAGE").as_deref() {
            Ok("ayulite") => Page::AyuLite,
            Ok("connection") => Page::Connection,
            Ok("appearance") => Page::Appearance,
            _ => Page::Main,
        };
        Self {
            page,
            icons,
            logo: logo.clone(),
        }
    }

    pub fn show(
        &mut self,
        context: &egui::Context,
        settings: &mut Settings,
        appearance: &mut Appearance,
        stage: Stage,
        editable: bool,
        connection: (&str, Option<&str>),
    ) -> Actions {
        let (route, error) = connection;
        let c = colors(context);
        let mut actions = Actions::default();
        let screen = context.content_rect();
        let width = 440.0_f32.min(screen.width() - 32.0);
        let height = 680.0_f32.min(screen.height() - 48.0);
        let response = egui::Modal::new(egui::Id::new("telegram-settings"))
            .area(egui::Modal::default_area(egui::Id::new("telegram-settings")).fade_in(appearance.motion!=Motion::Off))
            .frame(egui::Frame::new().fill(c.box_bg).corner_radius(8))
            .show(context, |ui| {
                ui.set_width(width);
                ui.set_height(height);
                ui.style_mut().spacing.item_spacing = egui::vec2(0.0, 0.0);
                ui.style_mut().visuals.override_text_color = Some(c.text);
                egui::Frame::new().inner_margin(12).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if self.page != Page::Main && ui.add_sized([32.0, 32.0], egui::Button::new(RichText::new("←").size(23.0)).frame(false)).on_hover_text("Назад").clicked() {
                            self.page = if self.page == Page::Connection { Page::Advanced } else { Page::Main };
                        }
                        ui.add_space(12.0);
                        ui.label(RichText::new(self.title()).size(20.0));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            actions.close |= ui.add_sized([32.0, 32.0], egui::Button::new(RichText::new("×").size(26.0).color(c.secondary)).frame(false)).on_hover_text("Закрыть настройки").clicked();
                        });
                    });
                });
                ui.separator();
                egui::ScrollArea::vertical().id_salt(("settings-page", self.page as u8)).max_height(height - 72.0).auto_shrink([false, false]).show(ui, |ui| {
                    match self.page {
                        Page::Appearance => {
                            heading(ui,"Цветовая тема");
                            egui::Frame::new().inner_margin(egui::Margin::symmetric(24,12)).show(ui,|ui| {
                                ui.label(RichText::new(&appearance.theme.name).size(16.0));
                                ui.add_space(12.0);
                                ui.horizontal(|ui| {
                                    for (id,label) in [(0,"Графит"),(1,"Ночная"),(2,"Дневная")] {
                                        if ui.button(label).clicked() {actions.theme_preset=Some(id);}
                                    }
                                });
                                ui.add_space(12.0);
                                actions.import_theme |= ui.button("Выбрать тему из файла…").clicked();
                            });
                            note(ui,"Поддерживаются .tdesktop-theme и .tdesktop-palette из Telegram Desktop: цвета, прозрачность, ссылки на цвета и фон темы");
                            divider(ui);
                            heading(ui,"Анимации интерфейса");
                            egui::Frame::new().inner_margin(egui::Margin::symmetric(24,12)).show(ui,|ui| {
                                for (value,label) in [(Motion::Off,"Выключены"),(Motion::Normal,"Обычные"),(Motion::Smooth,"Плавные")] {
                                    ui.add_space(8.0);
                                    ui.radio_value(&mut appearance.motion,value,RichText::new(label).size(15.0));
                                }
                            });
                            note(ui,"Переходы между чатами и папками, подсветка, переключатели и открытие панели информации. Выключение анимаций действует сразу");
                        }
                        Page::Main => self.main(ui, stage, &mut actions),
                        Page::AyuLite => {
                            heading(ui, "Приватность");
                            ui.add_enabled_ui(editable, |ui| switch_row(ui, &mut settings.ghost, "Ghost Mode", "Не отправлять отметки прочтения и статус онлайн"));
                            note(ui, "Отправленное сообщение всё равно видно собеседнику");
                            divider(ui);
                            heading(ui, "История сообщений");
                            ui.add_enabled_ui(editable, |ui| {
                                switch_row(ui, &mut settings.keep_deleted, "Сохранять удалённые тексты", "Оставлять полученные сообщения после удаления");
                                switch_row(ui, &mut settings.keep_edits, "История правок", "Сохранять предыдущие версии текста");
                            });
                            note(ui, "Сохраняются только тексты, полученные этим клиентом. Старые удалённые сообщения восстановить нельзя. Изменения настроек действуют на новые события");
                        }
                        Page::Privacy => {
                            heading(ui, "Локальная защита");
                            note(ui, "Сессия и тексты зашифрованы Windows DPAPI. Профиль доступен только текущему пользователю Windows");
                            divider(ui);
                            if self.row(ui, 2, "Ghost Mode", "В настройках AyuLite", true).clicked() { self.page = Page::AyuLite; }
                            note(ui, "Настройки видимости номера, последнего посещения и блокировки пользователей в Telegram пока не перенесены");
                        }
                        Page::Advanced => {
                            heading(ui, "Сеть");
                            if self.row(ui, 5, "Тип соединения", if settings.connection == ConnectionMode::Automatic { "Автоматически" } else { "Напрямую" }, true).clicked() { self.page = Page::Connection; }
                            note(ui, route);
                            divider(ui);
                            heading(ui, "Локальное хранилище");
                            note(ui, "История хранится в SQLite. В окне загружается до 300 сообщений; медиа заранее не скачиваются");
                            if self.row(ui, 4, "Хранение сообщений", "Настройки AyuLite", true).clicked() { self.page = Page::AyuLite; }
                        }
                        Page::Connection => {
                            heading(ui, "Тип соединения");
                            egui::Frame::new().inner_margin(egui::Margin::symmetric(24, 8)).show(ui, |ui| {
                                ui.add_enabled_ui(editable, |ui| {
                                    for (mode, label) in [(ConnectionMode::Automatic, "Автоматически — прокси Windows"), (ConnectionMode::Direct, "Прямое соединение")] {
                                        ui.horizontal(|ui| {
                                            ui.set_min_height(40.0);
                                            ui.radio_value(&mut settings.connection, mode, RichText::new(label).size(15.0));
                                        });
                                    }
                                });
                            });
                            note(ui, "Автоматический режим использует статический HTTP-прокси Windows, который включают Happ и другие VPN. Без прокси действует обычный сетевой маршрут, включая TUN");
                            divider(ui);
                            heading(ui, "Состояние соединения");
                            note(ui, route);
                            if let Some(error) = error { note(ui, error); }
                            egui::Frame::new().inner_margin(24).show(ui, |ui| {
                                actions.reconnect |= ui.add_enabled(editable, egui::Button::new("Переподключиться").min_size(egui::vec2(180.0, 40.0))).clicked();
                            });
                            note(ui, "Прокси с паролем, PAC и MTProto-прокси пока не поддерживаются");
                        }
                        Page::About => {
                            heading(ui, "AyuLite Rust");
                            note(ui, &format!("Версия {} · экспериментальная сборка", env!("CARGO_PKG_VERSION")));
                            note(ui, "Нативный клиент на Rust. Текстовые диалоги, локальный архив удалённых сообщений и история правок. Медиа и звонки ещё не перенесены");
                            egui::Frame::new().inner_margin(24).show(ui, |ui| { ui.hyperlink_to("Исходники проекта", "https://github.com/DANIIL1253d/AyuLite-Desktop/tree/main/rust-client"); });
                        }
                    }
                });
            });
        actions.close |= response.should_close();
        actions
    }

    fn title(&self) -> &'static str {
        match self.page {
            Page::Main => "Настройки",
            Page::AyuLite => "Настройки AyuLite",
            Page::Privacy => "Конфиденциальность",
            Page::Advanced => "Продвинутые настройки",
            Page::Connection => "Соединение",
            Page::About => "О приложении",
            Page::Appearance => "Настройки чатов",
        }
    }

    fn main(&mut self, ui: &mut egui::Ui, stage: Stage, actions: &mut Actions) {
        let c = colors(ui.ctx());
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(24, 16))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.image((self.logo.id(), egui::vec2(64.0, 64.0)));
                    ui.add_space(20.0);
                    ui.vertical(|ui| {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(if stage == Stage::Ready {
                                "Аккаунт Telegram"
                            } else {
                                "AyuLite Rust"
                            })
                            .size(18.0),
                        );
                        ui.add_space(4.0);
                        if stage == Stage::Ready {
                            ui.label(RichText::new("Подключён").color(c.accent));
                        } else if stage == Stage::Connecting {
                            ui.label(RichText::new("Подключение к Telegram…").color(c.secondary));
                        } else {
                            actions.login |= ui.link("Войти в Telegram").clicked();
                        }
                    });
                });
            });
        divider(ui);
        if self.row(ui, 5, "Настройки AyuLite", "", true).clicked() {
            self.page = Page::AyuLite;
        }
        divider(ui);
        self.row(ui, 0, "Мой аккаунт", "Недоступно", false);
        self.row(ui, 1, "Уведомления и звуки", "Недоступно", false);
        if self.row(ui, 2, "Конфиденциальность", "", true).clicked() {
            self.page = Page::Privacy;
        }
        if self.row(ui, 3, "Настройки чатов", "", true).clicked() {
            self.page = Page::Appearance;
        }
        actions.folders |= self
            .row(ui, 4, "Папки с чатами", "", stage == Stage::Ready)
            .clicked();
        if self.row(ui, 5, "Продвинутые настройки", "", true).clicked() {
            self.page = Page::Advanced;
        }
        self.row(ui, 6, "Настройки звонков", "Недоступно", false);
        self.row(ui, 7, "Энергосбережение", "Недоступно", false);
        self.row(ui, 8, "Язык", "Русский", false);
        divider(ui);
        if self
            .row(ui, 0, "О приложении", env!("CARGO_PKG_VERSION"), true)
            .clicked()
        {
            self.page = Page::About;
        }
    }

    fn row(
        &self,
        ui: &mut egui::Ui,
        icon: usize,
        title: &str,
        value: &str,
        enabled: bool,
    ) -> egui::Response {
        let c = colors(ui.ctx());
        let button = egui::Button::new("")
            .frame(false)
            .sense(egui::Sense::click());
        let response = ui.add_enabled(
            enabled,
            button.min_size(egui::vec2(ui.available_width(), 44.0)),
        );
        let rect = response.rect;
        if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, 0, c.hover);
        }
        ui.painter().image(
            self.icons[icon].id(),
            egui::Rect::from_center_size(
                egui::pos2(rect.left() + 36.0, rect.center().y),
                egui::vec2(24.0, 24.0),
            ),
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            if enabled {
                c.secondary
            } else {
                c.secondary.gamma_multiply(0.6)
            },
        );
        ui.painter().text(
            egui::pos2(rect.left() + 72.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            title,
            egui::FontId::proportional(15.0),
            if enabled { c.text } else { c.secondary },
        );
        ui.painter().text(
            egui::pos2(rect.right() - 24.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            value,
            egui::FontId::proportional(13.0),
            c.secondary,
        );
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, title));
        response
    }
}

fn heading(ui: &mut egui::Ui, title: &str) {
    let c = colors(ui.ctx());
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 24,
            right: 24,
            top: 24,
            bottom: 8,
        })
        .show(ui, |ui| {
            ui.label(RichText::new(title).color(c.accent).size(15.0));
        });
}

fn note(ui: &mut egui::Ui, text: &str) {
    let c = colors(ui.ctx());
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(24, 12))
        .show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(text).size(13.0).color(c.secondary)).wrap());
        });
}

fn divider(ui: &mut egui::Ui) {
    let c = colors(ui.ctx());
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 8.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0, c.history);
}

fn switch_row(ui: &mut egui::Ui, value: &mut bool, title: &str, description: &str) {
    let c = colors(ui.ctx());
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(24, 12))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 56.0).max(100.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(width, 44.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_min_width(width);
                        ui.add(egui::Label::new(RichText::new(title).size(15.0)).wrap());
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(description).size(13.0).color(c.secondary),
                            )
                            .wrap(),
                        );
                    },
                );
                ui.add_space(8.0);
                let (rect, mut response) =
                    ui.allocate_exact_size(egui::vec2(48.0, 40.0), egui::Sense::click());
                if response.clicked() {
                    *value = !*value;
                    response.mark_changed();
                }
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::Checkbox,
                        ui.is_enabled(),
                        *value,
                        title,
                    )
                });
                let t = ui.ctx().animate_bool_with_time(
                    response.id,
                    *value,
                    motion(ui.ctx()).seconds(),
                );
                let track = egui::Rect::from_center_size(rect.center(), egui::vec2(32.0, 14.0));
                ui.painter().rect_filled(
                    track,
                    7,
                    if *value {
                        c.accent.gamma_multiply(0.65)
                    } else {
                        c.secondary.gamma_multiply(0.45)
                    },
                );
                ui.painter().circle_filled(
                    egui::pos2(track.left() + 7.0 + 18.0 * t, track.center().y),
                    9.0,
                    if *value { c.accent } else { c.secondary },
                );
                if response.has_focus() {
                    ui.painter().rect_stroke(
                        rect,
                        4,
                        egui::Stroke::new(1.0_f32, c.accent),
                        egui::StrokeKind::Inside,
                    );
                }
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn knob(context: &egui::Context, time: f64, value: bool) -> f32 {
        let mut value = value;
        let output = context.run(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(440.0, 300.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    switch_row(ui, &mut value, "Fixture switch", "Animation check")
                });
            },
        );
        fn find(shape: &egui::Shape) -> Option<f32> {
            match shape {
                egui::Shape::Circle(c) if (c.radius - 9.0).abs() < 0.1 => Some(c.center.x),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(find),
                _ => None,
            }
        }
        output.shapes.iter().find_map(|s| find(&s.shape)).unwrap()
    }
    #[test]
    fn smooth_switch_moves_between_frames_and_off_switch_is_immediate() {
        let context = egui::Context::default();
        let mut appearance = Appearance::default();
        appearance.install(&context);
        let start = knob(&context, 0.0, false);
        knob(&context, 0.01, true);
        let middle = knob(&context, 0.07, true);
        let end = knob(&context, 0.5, true);
        assert!(middle > start && middle < end, "{start} {middle} {end}");
        assert!((end - start - 18.0).abs() < 0.1);
        appearance.motion = Motion::Off;
        appearance.install(&context);
        assert!((knob(&context, 0.6, false) - start).abs() < 0.1);
    }
}
