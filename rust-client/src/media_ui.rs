use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use ayulite_rust::{
    media::{CatalogKind, DecodedImage, MediaItem, MediaKind, StickerSetInfo},
    theme::{colors, motion},
};
use eframe::egui::{self, Color32};

const MAX_TEXTURE_BYTES: usize = 16 * 1024 * 1024;
const MAX_TEXTURES: usize = 96;
const MAX_PENDING: usize = 2;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const RETRY_DELAY: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct TextureKey {
    pub id: i64,
    pub photo: bool,
    pub full: bool,
}

impl TextureKey {
    pub fn thumbnail(item: &MediaItem) -> Self {
        Self {
            id: item.id,
            photo: item.kind == MediaKind::Photo,
            full: false,
        }
    }

    pub fn full(item: &MediaItem) -> Self {
        Self {
            full: true,
            ..Self::thumbnail(item)
        }
    }
}

struct Texture {
    handle: egui::TextureHandle,
    used: Instant,
    bytes: usize,
}

pub struct TextureCache {
    textures: HashMap<TextureKey, Texture>,
    pending: HashMap<TextureKey, (u64, Instant)>,
    failures: HashMap<TextureKey, Instant>,
    next_request: u64,
    bytes: usize,
    budget: usize,
}

impl Default for TextureCache {
    fn default() -> Self {
        Self {
            textures: HashMap::new(),
            pending: HashMap::new(),
            failures: HashMap::new(),
            next_request: 0,
            bytes: 0,
            budget: MAX_TEXTURE_BYTES,
        }
    }
}

impl TextureCache {
    pub fn request(&mut self, key: TextureKey, now: Instant) -> Option<u64> {
        self.pending.retain(|key, (_, at)| {
            now.saturating_duration_since(*at)
                < if key.full {
                    Duration::from_secs(70)
                } else {
                    REQUEST_TIMEOUT
                }
        });
        self.failures
            .retain(|_, at| now.saturating_duration_since(*at) < RETRY_DELAY);
        if self.textures.contains_key(&key)
            || self.pending.contains_key(&key)
            || self.failures.contains_key(&key)
            || self.pending.len() >= MAX_PENDING
        {
            return None;
        }
        self.next_request = self.next_request.checked_add(1)?;
        self.pending.insert(key, (self.next_request, now));
        Some(self.next_request)
    }

    pub fn finish(
        &mut self,
        context: &egui::Context,
        key: TextureKey,
        request: u64,
        image: Option<DecodedImage>,
        now: Instant,
    ) {
        if self.pending.get(&key).map(|p| p.0) != Some(request) {
            return;
        }
        self.pending.remove(&key);
        let Some(image) = image.filter(|image| {
            image.width > 0
                && image.height > 0
                && image.width <= 1600
                && image.height <= 1600
                && image
                    .width
                    .checked_mul(image.height)
                    .and_then(|v| v.checked_mul(4))
                    == Some(image.rgba.len())
                && image.rgba.len() <= self.budget
        }) else {
            if self.failures.len() >= MAX_TEXTURES {
                self.failures.clear();
            }
            self.failures.insert(key, now);
            return;
        };
        let bytes = image.rgba.len();
        while self.bytes + bytes > self.budget || self.textures.len() >= MAX_TEXTURES {
            let Some(oldest) = self
                .textures
                .iter()
                .min_by_key(|(_, t)| t.used)
                .map(|(key, _)| *key)
            else {
                break;
            };
            self.remove(oldest);
        }
        let pixels =
            egui::ColorImage::from_rgba_unmultiplied([image.width, image.height], &image.rgba);
        drop(image);
        self.textures.insert(
            key,
            Texture {
                handle: context.load_texture(
                    "telegram-media",
                    pixels,
                    egui::TextureOptions::LINEAR,
                ),
                used: now,
                bytes,
            },
        );
        self.bytes += bytes;
        self.failures.remove(&key);
    }

    pub fn get(&mut self, key: TextureKey, now: Instant) -> Option<(egui::TextureId, egui::Vec2)> {
        let texture = self.textures.get_mut(&key)?;
        texture.used = now;
        Some((texture.handle.id(), texture.handle.size_vec2()))
    }

    pub fn failed(&self, key: TextureKey) -> bool {
        self.failures.contains_key(&key)
    }

    pub fn retry(&mut self, key: TextureKey) {
        self.failures.remove(&key);
        self.pending.remove(&key);
    }

    pub fn clear(&mut self) {
        self.textures.clear();
        self.pending.clear();
        self.failures.clear();
        self.bytes = 0;
    }

    fn remove(&mut self, key: TextureKey) {
        if let Some(texture) = self.textures.remove(&key) {
            self.bytes -= texture.bytes;
        }
    }

    pub fn clear_full(&mut self) {
        self.textures.retain(|key, texture| {
            if key.full {
                self.bytes -= texture.bytes;
            }
            !key.full
        });
        self.pending.retain(|key, _| !key.full);
        self.failures.retain(|key, _| !key.full);
    }
}

#[derive(Default)]
pub enum CatalogState {
    #[default]
    Idle,
    Loading,
    Ready(Vec<MediaItem>),
    Failed(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
pub enum PickerTab {
    #[default]
    Emoji,
    Stickers,
    Gifs,
}

#[derive(Debug)]
pub enum PickerAction {
    InsertEmoji(&'static str),
    Load(CatalogKind),
    RefreshSets,
    Thumbnail { item: MediaItem, nonce: u64 },
    Send { catalog: CatalogKind, id: i64 },
}

pub struct Picker {
    pub open: bool,
    pub tab: PickerTab,
    pub catalog: CatalogKind,
    emoji_textures: HashMap<&'static str, egui::TextureHandle>,
}

impl Default for Picker {
    fn default() -> Self {
        Self {
            open: false,
            tab: PickerTab::Emoji,
            catalog: CatalogKind::Favorites,
            emoji_textures: HashMap::new(),
        }
    }
}

const EMOJI: &[&str] = &[
    "😀", "😃", "😄", "😁", "😆", "😅", "😂", "🤣", "😊", "🙂", "😉", "😍", "🥰", "😘", "😎", "🤩",
    "🤔", "🤨", "😐", "🙄", "😏", "😔", "😢", "😭", "😤", "😡", "🤯", "😱", "🥺", "😴", "🤗", "🫡",
    "👍", "👎", "👏", "🙌", "🤝", "🙏", "💪", "👋", "❤️", "🧡", "💛", "💚", "💙", "💜", "🖤", "🤍",
    "🔥", "✨", "💯", "🎉", "🎂", "🎁", "☀️", "🌙", "🐱", "🐶", "🌸", "☕", "🍕", "⚽", "🎮", "🚀",
];

impl Picker {
    fn emoji_texture(
        &mut self,
        context: &egui::Context,
        emoji: &'static str,
    ) -> Option<egui::TextureId> {
        if let Some(texture) = self.emoji_textures.get(emoji) {
            return Some(texture.id());
        }
        use std::io::{Cursor, Read};
        let name = emoji
            .chars()
            .filter(|c| *c != '\u{fe0f}')
            .map(|c| format!("{:x}", c as u32))
            .collect::<Vec<_>>()
            .join("-")
            + ".png";
        let mut archive = zip::ZipArchive::new(Cursor::new(
            include_bytes!("../assets/emoji.zip").as_slice(),
        ))
        .ok()?;
        let mut file = archive.by_name(&name).ok()?;
        if file.size() > 32768 {
            return None;
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).ok()?;
        let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
            .ok()?
            .into_rgba8();
        if image.dimensions() != (72, 72) {
            return None;
        }
        let image = egui::ColorImage::from_rgba_unmultiplied([72, 72], image.as_raw());
        let texture = context.load_texture("picker-emoji", image, egui::TextureOptions::LINEAR);
        let id = texture.id();
        self.emoji_textures.insert(emoji, texture);
        Some(id)
    }

    pub fn show(
        &mut self,
        context: &egui::Context,
        anchor: egui::Rect,
        catalogs: &HashMap<CatalogKind, CatalogState>,
        sets: &[StickerSetInfo],
        cache: &mut TextureCache,
    ) -> Vec<PickerAction> {
        let mut actions = Vec::new();
        if !self.open {
            return actions;
        }
        let mut open = self.open;
        let c = colors(context);
        egui::Popup::new(
            egui::Id::new("emoji-sticker-gif-picker"),
            context.clone(),
            anchor,
            egui::LayerId::background(),
        )
        .open_bool(&mut open)
        .align(egui::RectAlign::TOP_END)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .gap(6.0)
        .frame(
            egui::Frame::popup(&context.style())
                .fill(c.panel)
                .inner_margin(10),
        )
        .show(|ui| self.contents(ui, catalogs, sets, cache, &mut actions));
        self.open = open;
        actions
    }

    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        catalogs: &HashMap<CatalogKind, CatalogState>,
        sets: &[StickerSetInfo],
        cache: &mut TextureCache,
        actions: &mut Vec<PickerAction>,
    ) {
        let c = colors(ui.ctx());
        ui.set_width(328.0_f32.min(ui.ctx().content_rect().width() - 40.0));
        let height = (ui.ctx().content_rect().height() - 150.0).clamp(180.0, 360.0);
        ui.horizontal(|ui| {
            for (tab, title) in [
                (PickerTab::Emoji, "Эмодзи"),
                (PickerTab::Stickers, "Стикеры"),
                (PickerTab::Gifs, "GIF"),
            ] {
                if crate::chat_ui::folder_tab(ui, title, self.tab == tab, 0).clicked() {
                    self.tab = tab;
                    match tab {
                        PickerTab::Stickers if self.catalog == CatalogKind::SavedGifs => {
                            self.catalog = CatalogKind::Favorites
                        }
                        PickerTab::Gifs => self.catalog = CatalogKind::SavedGifs,
                        _ => {}
                    }
                }
            }
        });
        ui.separator();
        if self.tab == PickerTab::Emoji {
            egui::ScrollArea::vertical()
                .id_salt("emoji-grid")
                .max_height(height)
                .show(ui, |ui| {
                    egui::Grid::new("emoji-buttons")
                        .spacing(egui::vec2(2.0, 2.0))
                        .show(ui, |ui| {
                            for (index, emoji) in EMOJI.iter().enumerate() {
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(38.0, 38.0),
                                    egui::Sense::hover(),
                                );
                                let response = ui.interact(
                                    rect,
                                    egui::Id::new(("picker-emoji", *emoji)),
                                    egui::Sense::click(),
                                );
                                response.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::WidgetType::Button,
                                        ui.is_enabled(),
                                        *emoji,
                                    )
                                });
                                if response.hovered() || response.has_focus() {
                                    ui.painter().rect_filled(rect, 5, c.hover);
                                }
                                if ui.is_rect_visible(rect) {
                                    if let Some(id) = self.emoji_texture(ui.ctx(), emoji) {
                                        ui.painter().image(
                                            id,
                                            rect.shrink(5.0),
                                            egui::Rect::from_min_max(
                                                egui::Pos2::ZERO,
                                                egui::pos2(1.0, 1.0),
                                            ),
                                            Color32::WHITE,
                                        );
                                    } else {
                                        ui.painter().text(
                                            rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            *emoji,
                                            egui::FontId::proportional(24.0),
                                            c.text,
                                        );
                                    }
                                }
                                if response.clicked() {
                                    actions.push(PickerAction::InsertEmoji(emoji));
                                }
                                if index % 8 == 7 {
                                    ui.end_row();
                                }
                            }
                        });
                });
            return;
        }
        if self.tab == PickerTab::Stickers {
            if ui.small_button("Обновить стикеры").clicked() {
                actions.push(PickerAction::RefreshSets);
                actions.push(PickerAction::Load(self.catalog));
            }
            egui::ScrollArea::horizontal()
                .id_salt("sticker-sets")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (kind, title) in [
                            (CatalogKind::Favorites, "Избранные"),
                            (CatalogKind::Recent, "Недавние"),
                        ] {
                            ui.selectable_value(&mut self.catalog, kind, title);
                        }
                        for set in sets {
                            ui.selectable_value(
                                &mut self.catalog,
                                CatalogKind::StickerSet(set.id),
                                &set.title,
                            );
                        }
                    });
                });
        } else {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Сохранённые GIF")
                        .color(c.secondary)
                        .size(13.0),
                );
                if ui.small_button("Обновить").clicked() {
                    actions.push(PickerAction::Load(self.catalog));
                }
            });
        }
        let state = catalogs.get(&self.catalog).unwrap_or(&CatalogState::Idle);
        match state {
            CatalogState::Idle => {
                actions.push(PickerAction::Load(self.catalog));
                placeholder(ui, height, "Загрузка…");
            }
            CatalogState::Loading => placeholder(ui, height, "Загрузка…"),
            CatalogState::Failed(message) => {
                ui.add_space(16.0);
                ui.label(message);
                if ui.button("Повторить").clicked() {
                    actions.push(PickerAction::Load(self.catalog));
                }
                ui.add_space((height - 70.0).max(0.0));
            }
            CatalogState::Ready(items) if items.is_empty() => {
                placeholder(
                    ui,
                    height,
                    match self.catalog {
                        CatalogKind::SavedGifs => "У вас пока нет сохранённых GIF",
                        CatalogKind::Favorites => "В избранном пока нет стикеров",
                        CatalogKind::Recent => "Недавних стикеров пока нет",
                        CatalogKind::StickerSet(_) => "В этом наборе нет стикеров",
                    },
                );
            }
            CatalogState::Ready(items) => {
                let columns = if self.tab == PickerTab::Gifs { 3 } else { 4 };
                let cell = (ui.available_width()
                    - ui.spacing().item_spacing.x * (columns - 1) as f32)
                    / columns as f32;
                let rows = items.len().div_ceil(columns);
                egui::ScrollArea::vertical()
                    .id_salt(("catalog", self.catalog))
                    .max_height(height)
                    .show_rows(ui, cell, rows, |ui, row_range| {
                        for row in row_range {
                            ui.horizontal(|ui| {
                                for item in items.iter().skip(row * columns).take(columns) {
                                    let (rect, response) = ui.allocate_exact_size(
                                        egui::Vec2::splat(cell),
                                        egui::Sense::click(),
                                    );
                                    response.widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::WidgetType::Button,
                                            ui.is_enabled(),
                                            format!(
                                                "Отправить {} {}",
                                                item.kind.label(),
                                                item.emoji
                                            ),
                                        )
                                    });
                                    let hover = ui.ctx().animate_bool_with_time(
                                        response.id,
                                        response.hovered(),
                                        motion(ui.ctx()).seconds(),
                                    );
                                    ui.painter().rect_filled(
                                        rect,
                                        6,
                                        c.hover.gamma_multiply(hover),
                                    );
                                    if ui.is_rect_visible(rect) {
                                        let key = TextureKey::thumbnail(item);
                                        if let Some((id, size)) = cache.get(key, Instant::now()) {
                                            paint_fit(ui.painter(), id, size, rect.shrink(5.0));
                                        } else {
                                            let label = if item.emoji.is_empty() {
                                                item.kind.label()
                                            } else {
                                                &item.emoji
                                            };
                                            ui.painter().text(
                                                rect.center(),
                                                egui::Align2::CENTER_CENTER,
                                                label,
                                                egui::FontId::proportional(20.0),
                                                c.secondary,
                                            );
                                            if !item.spoiler
                                                && let Some(nonce) =
                                                    cache.request(key, Instant::now())
                                            {
                                                actions.push(PickerAction::Thumbnail {
                                                    item: item.clone(),
                                                    nonce,
                                                });
                                            }
                                        }
                                    }
                                    if response.clicked() {
                                        actions.push(PickerAction::Send {
                                            catalog: self.catalog,
                                            id: item.id,
                                        });
                                    }
                                }
                            });
                        }
                    });
            }
        }
    }
}

fn placeholder(ui: &mut egui::Ui, height: f32, text: &str) {
    let c = colors(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::hover(),
    );
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(13.0),
        c.secondary,
    );
}

pub fn fit_size(source: egui::Vec2, available: egui::Vec2) -> egui::Vec2 {
    if source.x <= 0.0 || source.y <= 0.0 || !source.is_finite() || !available.is_finite() {
        return egui::Vec2::ZERO;
    }
    let scale = (available.x.max(0.0) / source.x)
        .min(available.y.max(0.0) / source.y)
        .min(1.0);
    source * scale
}

pub fn paint_fit(painter: &egui::Painter, id: egui::TextureId, size: egui::Vec2, rect: egui::Rect) {
    let target = egui::Rect::from_center_size(rect.center(), fit_size(size, rect.size()));
    painter.image(
        id,
        target,
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

#[derive(Debug)]
pub enum ViewerAction {
    Load { item: MediaItem, nonce: u64 },
    OpenExternal(MediaItem),
}

#[derive(Default)]
pub struct Viewer {
    pub item: Option<MediaItem>,
}

impl Viewer {
    pub fn show(&mut self, context: &egui::Context, cache: &mut TextureCache) -> Vec<ViewerAction> {
        let mut actions = Vec::new();
        let Some(item) = &self.item else {
            return actions;
        };
        let c = colors(context);
        let mut close = false;
        let response = egui::Modal::new(egui::Id::new("media-viewer"))
            .backdrop_color(Color32::from_black_alpha(230))
            .frame(
                egui::Frame::new()
                    .fill(c.panel)
                    .inner_margin(16)
                    .corner_radius(8),
            )
            .show(context, |ui| {
                let width = (context.content_rect().width() - 64.0).clamp(160.0, 1100.0);
                let height = (context.content_rect().height() - 140.0).max(80.0);
                ui.set_width(width);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(if item.name.is_empty() {
                            item.kind.label()
                        } else {
                            &item.name
                        })
                        .size(15.0)
                        .color(c.text),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = ui.button("Закрыть").clicked();
                    });
                });
                ui.separator();
                let key = TextureKey::full(item);
                if item.is_image() {
                    if let Some((id, size)) = cache.get(key, Instant::now()) {
                        let size = fit_size(size, egui::vec2(width, height));
                        ui.allocate_ui_with_layout(
                            egui::vec2(width, size.y),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                ui.add(egui::Image::new((id, size)));
                            },
                        );
                    } else if cache.failed(key) {
                        ui.label("Не удалось загрузить изображение");
                        if ui.button("Повторить").clicked() {
                            cache.retry(key);
                        }
                    } else {
                        placeholder(ui, height.min(420.0), "Загрузка изображения…");
                        if let Some(nonce) = cache.request(key, Instant::now()) {
                            actions.push(ViewerAction::Load {
                                item: item.clone(),
                                nonce,
                            });
                        }
                    }
                } else {
                    if let Some((id, size)) = cache.get(TextureKey::thumbnail(item), Instant::now())
                    {
                        let size = fit_size(size, egui::vec2(width, height.min(360.0)));
                        ui.add(egui::Image::new((id, size)));
                    }
                    ui.label(item.kind.label());
                    if item.playback_extension().is_some()
                        && ui
                            .button(if item.kind == ayulite_rust::media::MediaKind::Voice {
                                "Слушать в клиенте"
                            } else {
                                "Открыть в приложении Windows"
                            })
                            .clicked()
                    {
                        actions.push(ViewerAction::OpenExternal(item.clone()));
                    }
                    if item.playback_extension().is_none() {
                        ui.label("Для этого формата доступен только предпросмотр");
                    }
                }
            });
        if close || response.should_close() {
            self.item = None;
            cache.clear_full();
        }
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_color_emoji_are_small_complete_pngs_and_load_without_network() {
        let context = egui::Context::default();
        let mut picker = Picker::default();
        for emoji in EMOJI {
            assert!(
                picker.emoji_texture(&context, emoji).is_some(),
                "missing emoji {emoji}"
            );
        }
        assert_eq!(picker.emoji_textures.len(), 64);
        assert!(
            picker
                .emoji_textures
                .values()
                .all(|texture| texture.size() == [72, 72])
        );
        let mut archive =
            zip::ZipArchive::new(std::io::Cursor::new(include_bytes!("../assets/emoji.zip")))
                .unwrap();
        assert_eq!(archive.len(), 64);
        use std::io::Read;
        let mut bytes = Vec::new();
        archive
            .by_name("1f600.png")
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
            .unwrap()
            .into_rgba8();
        assert!(
            image
                .pixels()
                .any(|pixel| pixel[0] > 200 && pixel[1] > 100 && pixel[2] < 80),
            "the panel must use color artwork, not monochrome font outlines"
        );
    }

    fn key(id: i64) -> TextureKey {
        TextureKey {
            id,
            photo: true,
            full: false,
        }
    }
    fn image(side: usize) -> DecodedImage {
        DecodedImage {
            width: side,
            height: side,
            rgba: vec![255; side * side * 4],
        }
    }

    #[test]
    fn texture_budget_evicts_lru_and_rejects_malformed_or_oversized_pixels() {
        let context = egui::Context::default();
        let now = Instant::now();
        let mut cache = TextureCache {
            budget: 2 * 8 * 8 * 4,
            ..Default::default()
        };
        for id in 1..=2 {
            let nonce = cache.request(key(id), now).unwrap();
            cache.finish(
                &context,
                key(id),
                nonce,
                Some(image(8)),
                now + Duration::from_secs(id as u64),
            );
        }
        assert!(cache.get(key(1), now + Duration::from_secs(3)).is_some());
        let nonce = cache.request(key(3), now).unwrap();
        cache.finish(
            &context,
            key(3),
            nonce,
            Some(image(8)),
            now + Duration::from_secs(4),
        );
        assert_eq!(cache.bytes, 512);
        assert!(cache.get(key(2), now).is_none());
        assert!(cache.get(key(1), now).is_some());
        let nonce = cache.request(key(4), now).unwrap();
        cache.finish(&context, key(4), nonce, Some(image(16)), now);
        assert!(cache.get(key(4), now).is_none());
        assert!(cache.failed(key(4)));
        let nonce = cache.request(key(5), now).unwrap();
        let mut bad = image(8);
        bad.rgba.pop();
        cache.finish(&context, key(5), nonce, Some(bad), now);
        assert!(cache.get(key(5), now).is_none());
        assert!(cache.bytes <= cache.budget);
    }

    #[test]
    fn requests_are_bounded_and_stale_results_cannot_replace_new_requests() {
        let context = egui::Context::default();
        let now = Instant::now();
        let mut cache = TextureCache::default();
        let old = cache.request(key(1), now).unwrap();
        assert!(cache.request(key(1), now).is_none());
        assert!(cache.request(key(2), now).is_some());
        assert!(cache.request(key(3), now).is_none());
        cache.clear();
        let current = cache.request(key(1), now).unwrap();
        cache.finish(&context, key(1), old, Some(image(8)), now);
        assert!(cache.get(key(1), now).is_none());
        assert_eq!(cache.pending[&key(1)].0, current);
        cache.finish(&context, key(1), current, Some(image(8)), now);
        assert!(cache.get(key(1), now).is_some());
        assert_eq!(cache.bytes, 256);
    }

    #[test]
    fn viewer_images_keep_aspect_ratio_and_do_not_upscale() {
        assert_eq!(
            fit_size(egui::vec2(1600.0, 800.0), egui::vec2(800.0, 300.0)),
            egui::vec2(600.0, 300.0)
        );
        assert_eq!(
            fit_size(egui::vec2(40.0, 20.0), egui::vec2(800.0, 300.0)),
            egui::vec2(40.0, 20.0)
        );
        assert_eq!(
            fit_size(egui::Vec2::ZERO, egui::Vec2::splat(100.0)),
            egui::Vec2::ZERO
        );
    }

    fn frame(
        picker: &mut Picker,
        context: &egui::Context,
        cache: &mut TextureCache,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Vec<PickerAction>) {
        let mut actions = Vec::new();
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    picker.contents(ui, &HashMap::new(), &[], cache, &mut actions)
                });
            },
        );
        (output, actions)
    }

    fn text_position(output: &egui::FullOutput, value: &str) -> egui::Pos2 {
        output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == value => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Text {value} absent"))
    }

    fn click(
        picker: &mut Picker,
        context: &egui::Context,
        cache: &mut TextureCache,
        pos: egui::Pos2,
    ) -> Vec<PickerAction> {
        let mut all = Vec::new();
        for pressed in [true, false] {
            all.extend(
                frame(
                    picker,
                    context,
                    cache,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                )
                .1,
            );
        }
        all
    }

    #[test]
    fn emoji_click_inserts_text_and_tabs_load_real_cloud_catalogs() {
        let context = egui::Context::default();
        let mut picker = Picker::default();
        let mut cache = TextureCache::default();
        for _ in 0..2 {
            frame(&mut picker, &context, &mut cache, vec![]);
        }
        let (output, _) = frame(&mut picker, &context, &mut cache, vec![]);
        let pos = context
            .read_response(egui::Id::new(("picker-emoji", "😀")))
            .unwrap()
            .rect
            .center();
        let actions = click(&mut picker, &context, &mut cache, pos);
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, PickerAction::InsertEmoji("😀")))
        );
        let pos = text_position(&output, "Стикеры");
        let actions = click(&mut picker, &context, &mut cache, pos);
        assert_eq!(picker.tab, PickerTab::Stickers);
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, PickerAction::Load(CatalogKind::Favorites)))
        );
        let pos = text_position(&output, "GIF");
        let actions = click(&mut picker, &context, &mut cache, pos);
        assert_eq!(picker.tab, PickerTab::Gifs);
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, PickerAction::Load(CatalogKind::SavedGifs)))
        );
    }
}
