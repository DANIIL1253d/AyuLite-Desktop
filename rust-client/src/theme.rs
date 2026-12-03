use eframe::egui::{self, Color32};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Cursor, Read},
    path::Path,
    time::Duration,
};
use zeroize::Zeroizing;

const MAX_FILE: usize = 8 * 1024 * 1024;
const MAX_PALETTE: usize = 512 * 1024;
const MAX_BACKGROUND: usize = 4 * 1024 * 1024;
const DEFAULT_PALETTE: &str = include_str!("../assets/themes/default.tdesktop-palette");

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn definitions(text: &str) -> io::Result<BTreeMap<String, String>> {
    if text.len() > MAX_PALETTE {
        return Err(invalid("Слишком большая палитра"));
    }
    let bytes = text.trim_start_matches('\u{feff}').as_bytes();
    let mut clean = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"//") {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if bytes[i..].starts_with(b"/*") {
            i += 2;
            while i + 1 < bytes.len() && !bytes[i..].starts_with(b"*/") {
                i += 1;
            }
            if i + 1 >= bytes.len() {
                return Err(invalid("Незавершённый комментарий"));
            }
            i += 2;
            clean.push(b' ');
        } else {
            clean.push(bytes[i]);
            i += 1;
        }
    }
    let clean = String::from_utf8(clean).map_err(|_| invalid("Нужен файл палитры UTF-8"))?;
    if !clean.trim().is_empty() && !clean.trim_end().ends_with(';') {
        return Err(invalid("В палитре пропущен знак ;"));
    }
    let mut result = BTreeMap::new();
    for line in clean.split(';').filter(|s| !s.trim().is_empty()) {
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| invalid("Неверная строка палитры"))?;
        let key = key.trim();
        let value = value.split('|').next().unwrap_or_default().trim();
        if key.is_empty()
            || key.len() > 128
            || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || value.is_empty()
            || value.len() > 128
        {
            return Err(invalid("Неверное имя или значение цвета"));
        }
        result.insert(key.to_owned(), value.to_owned());
        if result.len() > 2048 {
            return Err(invalid("Слишком много цветов"));
        }
    }
    Ok(result)
}

pub fn parse_palette(text: &str) -> io::Result<BTreeMap<String, [u8; 4]>> {
    let overrides = definitions(text)?;
    if overrides.is_empty() {
        return Err(invalid("В файле нет цветов"));
    }
    let mut raw = definitions(DEFAULT_PALETTE)?;
    raw.extend(overrides);
    if raw.len() > 2048 {
        return Err(invalid("Слишком много цветов с учётом стандартной палитры"));
    }
    let mut result = BTreeMap::new();
    for key in raw.keys() {
        let mut current = key.as_str();
        let mut resolved = None;
        for _ in 0..64 {
            let value = raw
                .get(current)
                .ok_or_else(|| invalid("Ссылка на неизвестный цвет"))?;
            if let Some(hex) = value.strip_prefix('#') {
                if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                    return Err(invalid("Цвет должен иметь вид #RRGGBB или #RRGGBBAA"));
                }
                let mut rgba = [255; 4];
                for (i, c) in rgba.iter_mut().enumerate().take(hex.len() / 2) {
                    *c =
                        u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(io::Error::other)?;
                }
                resolved = Some(rgba);
                break;
            }
            current = value;
        }
        result.insert(
            key.clone(),
            resolved.ok_or_else(|| invalid("Циклическая или слишком длинная ссылка цвета"))?,
        );
    }
    Ok(result)
}

pub fn decode_image(data: &[u8], side: u32) -> io::Result<image::RgbaImage> {
    if data.is_empty() || data.len() > MAX_FILE || side == 0 || side > 2048 {
        return Err(invalid("Недопустимый размер изображения"));
    }
    let mut reader = image::ImageReader::new(Cursor::new(data)).with_guessed_format()?;
    if !matches!(
        reader.format(),
        Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)
    ) {
        return Err(invalid("Поддерживаются только PNG и JPEG"));
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(io::Error::other)?;
    Ok(image.thumbnail(side, side).into_rgba8())
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Motion {
    Off,
    Normal,
    #[default]
    Smooth,
}
impl Motion {
    pub fn seconds(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Normal => 0.12,
            Self::Smooth => 0.25,
        }
    }
    pub fn progress(self, elapsed: Duration) -> f32 {
        if self == Self::Off {
            return 1.0;
        }
        let t = (elapsed.as_secs_f32() / self.seconds()).clamp(0.0, 1.0);
        1.0 - (1.0 - t).powi(3)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Theme {
    pub name: String,
    pub palette: BTreeMap<String, [u8; 4]>,
    #[serde(with = "wallpaper_bytes")]
    pub wallpaper: Vec<u8>,
    pub tiled: bool,
}
impl Theme {
    pub fn from_bytes(data: &[u8], name: &str) -> io::Result<Self> {
        if data.len() > MAX_FILE {
            return Err(invalid("Тема должна быть меньше 8 МиБ"));
        }
        let mut wallpaper = Vec::new();
        let mut tiled = false;
        let palette = if data.starts_with(b"PK") {
            check_zip_directory(data)?;
            let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(io::Error::other)?;
            let mut palette = None;
            let mut palette_rank = usize::MAX;
            let mut names = std::collections::HashSet::new();
            let mut background_rank = usize::MAX;
            let mut total = 0u64;
            for i in 0..archive.len() {
                let file = archive.by_index(i).map_err(io::Error::other)?;
                let filename = file.name().map_err(io::Error::other)?.to_ascii_lowercase();
                if !names.insert(filename.clone()) {
                    return Err(invalid("В теме повторяются имена файлов"));
                }
                if filename.contains(['/', '\\', ':']) || file.is_symlink() || file.encrypted() {
                    return Err(invalid("В теме недопустимые пути или защищённые файлы"));
                }
                total = total
                    .checked_add(file.size())
                    .ok_or_else(|| invalid("Слишком большая тема"))?;
                if total > (MAX_FILE * 2) as u64 {
                    return Err(invalid("Слишком большая распакованная тема"));
                }
                let scheme_rank = ["colors.tdesktop-theme", "colors.tdesktop-palette"]
                    .iter()
                    .position(|name| *name == filename);
                let is_palette = scheme_rank.is_some();
                let rank = ["background.jpg", "background.png", "tiled.jpg", "tiled.png"]
                    .iter()
                    .position(|n| *n == filename);
                let limit = if is_palette {
                    MAX_PALETTE
                } else {
                    MAX_BACKGROUND
                };
                if file.size() > limit as u64 {
                    return Err(invalid("Слишком большой файл внутри темы"));
                }
                if scheme_rank.is_some_and(|r| r < palette_rank)
                    || rank.is_some_and(|r| r < background_rank)
                {
                    let mut bytes = Vec::new();
                    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
                    if bytes.len() > limit {
                        return Err(invalid("Файл темы превышает лимит"));
                    }
                    if is_palette {
                        palette_rank = scheme_rank.unwrap();
                        palette = Some(parse_palette(
                            std::str::from_utf8(&bytes)
                                .map_err(|_| invalid("Нужна палитра UTF-8"))?,
                        )?);
                    } else {
                        background_rank = rank.unwrap();
                        tiled = background_rank >= 2;
                        decode_image(&bytes, 2048)?;
                        wallpaper = bytes;
                    }
                }
            }
            palette.ok_or_else(|| {
                invalid("В теме нет colors.tdesktop-theme или colors.tdesktop-palette")
            })?
        } else {
            parse_palette(
                std::str::from_utf8(data)
                    .map_err(|_| invalid("Нужна палитра UTF-8 или тема Telegram Desktop"))?,
            )?
        };
        Ok(Self {
            name: name.chars().take(80).collect(),
            palette,
            wallpaper,
            tiled,
        })
    }
    pub fn read(path: &Path) -> io::Result<Self> {
        let mut data = Vec::new();
        File::open(path)?
            .take(MAX_FILE as u64 + 1)
            .read_to_end(&mut data)?;
        Self::from_bytes(
            &data,
            path.file_stem()
                .and_then(|n| n.to_str())
                .unwrap_or("Тема Telegram"),
        )
    }
    pub fn light() -> Self {
        Self::from_bytes(DEFAULT_PALETTE.as_bytes(), "Дневная").expect("Bundled palette")
    }
    pub fn night() -> Self {
        Self::from_bytes(
            include_bytes!("../assets/themes/night.tdesktop-theme"),
            "Ночная",
        )
        .expect("Bundled theme")
    }
    pub fn color(&self, key: &str) -> Color32 {
        let c = self.palette.get(key).copied().unwrap_or([0, 0, 0, 255]);
        Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
    }
}
impl Theme {
    pub fn graphite() -> Self {
        let mut theme = Self::night();
        theme.name = "Графит".into();
        theme.wallpaper.clear();
        for (key, rgba) in [
            ("windowBg", [26, 26, 26, 255]),
            ("windowFg", [245, 245, 245, 255]),
            ("windowSubTextFg", [131, 131, 131, 255]),
            ("windowBgOver", [37, 37, 37, 255]),
            ("windowActiveTextFg", [201, 166, 107, 255]),
            ("windowBgActive", [175, 143, 90, 255]),
            ("dialogsBg", [26, 26, 26, 255]),
            ("dialogsBgActive", [44, 44, 44, 255]),
            ("dialogsBgOver", [34, 34, 34, 255]),
            ("dialogsNameFg", [245, 245, 245, 255]),
            ("dialogsTextFg", [133, 133, 133, 255]),
            ("dialogsDateFg", [133, 133, 133, 255]),
            ("dialogsTextFgActive", [160, 160, 160, 255]),
            ("dialogsUnreadBg", [175, 143, 90, 255]),
            ("dialogsUnreadBgMuted", [72, 72, 72, 255]),
            ("dialogsUnreadFg", [255, 255, 255, 255]),
            ("filterInputInactiveBg", [32, 32, 32, 255]),
            ("historyBg", [20, 20, 20, 255]),
            ("historyTextInFg", [255, 255, 255, 255]),
            ("historyTextOutFg", [255, 255, 255, 255]),
            ("msgInBg", [33, 33, 33, 255]),
            ("msgOutBg", [175, 143, 90, 255]),
            ("msgInDateFg", [133, 133, 133, 255]),
            ("msgOutDateFg", [231, 219, 199, 255]),
            ("historyComposeAreaBg", [30, 30, 30, 255]),
            ("historyOutIconFg", [255, 255, 255, 255]),
            ("activeButtonBg", [175, 143, 90, 255]),
            ("activeButtonBgOver", [188, 156, 101, 255]),
            ("activeButtonFg", [255, 255, 255, 255]),
            ("boxBg", [30, 30, 30, 255]),
        ] {
            theme.palette.insert(key.into(), rgba);
        }
        theme
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::night()
    }
}

// Validate the small standard central directory before the ZIP reader allocates its index.
fn check_zip_directory(data: &[u8]) -> io::Result<()> {
    let eocd = data
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .ok_or_else(|| invalid("Повреждён ZIP темы"))?;
    let read16 = |p: usize| -> io::Result<usize> {
        Ok(u16::from_le_bytes(
            data.get(p..p + 2)
                .ok_or_else(|| invalid("Повреждён ZIP темы"))?
                .try_into()
                .unwrap(),
        ) as usize)
    };
    let read32 = |p: usize| -> io::Result<usize> {
        Ok(u32::from_le_bytes(
            data.get(p..p + 4)
                .ok_or_else(|| invalid("Повреждён ZIP темы"))?
                .try_into()
                .unwrap(),
        ) as usize)
    };
    let count = read16(eocd + 10)?;
    let mut pos = read32(eocd + 16)?;
    if read16(eocd + 4)? != 0
        || read16(eocd + 6)? != 0
        || read16(eocd + 8)? != count
        || count > 64
        || pos.checked_add(read32(eocd + 12)?) != Some(eocd)
        || eocd + 22 + read16(eocd + 20)? != data.len()
    {
        return Err(invalid("Нужен обычный ZIP темы с числом файлов до 64"));
    }
    for _ in 0..count {
        if data.get(pos..pos + 4) != Some(b"PK\x01\x02") {
            return Err(invalid("Повреждён каталог ZIP"));
        }
        pos = pos
            .checked_add(46 + read16(pos + 28)? + read16(pos + 30)? + read16(pos + 32)?)
            .ok_or_else(|| invalid("Повреждён каталог ZIP"))?;
        if pos > eocd {
            return Err(invalid("Повреждён каталог ZIP"));
        }
    }
    if pos != eocd {
        return Err(invalid("Повреждён каталог ZIP"));
    }
    Ok(())
}

mod wallpaper_bytes {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        if text.len() > super::MAX_BACKGROUND.div_ceil(3) * 4 {
            return Err(D::Error::custom("Oversized wallpaper"));
        }
        STANDARD.decode(text).map_err(D::Error::custom)
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Appearance {
    pub theme: Theme,
    pub motion: Motion,
}
impl Appearance {
    pub fn load(root: &Path) -> io::Result<Self> {
        let file = match File::open(root.join("appearance.dat")) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let mut data = Vec::new();
        file.take(crate::protect::MAX_BLOB as u64 + 1)
            .read_to_end(&mut data)?;
        let plain = Zeroizing::new(crate::protect::open(&data)?);
        let appearance: Self = serde_json::from_slice(&plain).map_err(io::Error::other)?;
        if appearance.theme.palette.len() > 2048 || appearance.theme.name.len() > 320 {
            return Err(invalid("Повреждены настройки оформления"));
        }
        if !appearance.theme.wallpaper.is_empty() {
            decode_image(&appearance.theme.wallpaper, 2048)?;
        }
        Ok(appearance)
    }
    pub fn save(&self, root: &Path) -> io::Result<()> {
        let plain = Zeroizing::new(serde_json::to_vec(self).map_err(io::Error::other)?);
        crate::protect::store(&root.join("appearance.dat"), &plain)
    }
    pub fn install(&self, context: &egui::Context) {
        let c = Colors::new(&self.theme);
        let mut style = (*context.style()).clone();
        style.visuals = if self.theme.color("windowBg").r() < 128 {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        style.visuals.panel_fill = c.panel;
        style.visuals.window_fill = c.box_bg;
        style.visuals.extreme_bg_color = c.search;
        style.visuals.override_text_color = Some(c.text);
        style.visuals.selection.bg_fill = c.accent.gamma_multiply(0.5);
        style.visuals.selection.stroke.color = c.text;
        style.visuals.hyperlink_color = c.accent;
        style.visuals.widgets.noninteractive.bg_stroke = egui::Stroke::NONE;
        for widget in [
            &mut style.visuals.widgets.inactive,
            &mut style.visuals.widgets.hovered,
            &mut style.visuals.widgets.active,
        ] {
            widget.fg_stroke.color = c.text;
            widget.bg_stroke = egui::Stroke::NONE;
        }
        style.visuals.widgets.inactive.weak_bg_fill = c.search;
        style.visuals.widgets.hovered.weak_bg_fill = c.hover;
        style.visuals.widgets.active.weak_bg_fill = c.active;
        style.spacing.item_spacing = egui::vec2(6.0, 4.0);
        style.spacing.button_padding = egui::vec2(10.0, 6.0);
        for text_style in [egui::TextStyle::Body, egui::TextStyle::Button] {
            style
                .text_styles
                .insert(text_style, egui::FontId::proportional(14.0));
        }
        style
            .text_styles
            .insert(egui::TextStyle::Small, egui::FontId::proportional(11.0));
        style.animation_time = self.motion.seconds();
        style.scroll_animation = if self.motion == Motion::Off {
            egui::style::ScrollAnimation::none()
        } else {
            egui::style::ScrollAnimation::duration(self.motion.seconds())
        };
        context.set_style(style);
        context.data_mut(|d| {
            d.insert_temp(egui::Id::new("appearance-colors"), c);
            d.insert_temp(egui::Id::new("appearance-motion"), self.motion);
        });
    }
}

#[derive(Clone, Copy)]
pub struct Colors {
    pub panel: Color32,
    pub box_bg: Color32,
    pub text: Color32,
    pub secondary: Color32,
    pub accent: Color32,
    pub active: Color32,
    pub hover: Color32,
    pub search: Color32,
    pub history: Color32,
    pub in_bg: Color32,
    pub out_bg: Color32,
    pub in_fg: Color32,
    pub out_fg: Color32,
    pub in_time: Color32,
    pub out_time: Color32,
    pub out_icon: Color32,
    pub name: Color32,
    pub active_name: Color32,
    pub preview: Color32,
    pub active_preview: Color32,
    pub date: Color32,
    pub active_date: Color32,
    pub badge: Color32,
    pub muted_badge: Color32,
    pub badge_text: Color32,
    pub composer: Color32,
}
impl Colors {
    pub fn new(theme: &Theme) -> Self {
        let get = |key| theme.color(key);
        Self {
            panel: get("dialogsBg"),
            box_bg: get("boxBg"),
            text: get("windowFg"),
            secondary: get("windowSubTextFg"),
            accent: get("windowActiveTextFg"),
            active: get("dialogsBgActive"),
            hover: get("dialogsBgOver"),
            search: get("filterInputInactiveBg"),
            history: theme
                .palette
                .get("historyBg")
                .map(|_| get("historyBg"))
                .unwrap_or_else(|| {
                    if get("windowBg").r() < 128 {
                        get("windowBg").gamma_multiply(0.65).to_opaque()
                    } else {
                        Color32::from_rgb(220, 227, 233)
                    }
                }),
            in_bg: get("msgInBg"),
            out_bg: get("msgOutBg"),
            in_fg: get("historyTextInFg"),
            out_fg: get("historyTextOutFg"),
            in_time: get("msgInDateFg"),
            out_time: get("msgOutDateFg"),
            out_icon: get("historyOutIconFg"),
            name: get("dialogsNameFg"),
            active_name: get("dialogsNameFgActive"),
            preview: get("dialogsTextFg"),
            active_preview: get("dialogsTextFgActive"),
            date: get("dialogsDateFg"),
            active_date: get("dialogsDateFgActive"),
            badge: get("dialogsUnreadBg"),
            muted_badge: get("dialogsUnreadBgMuted"),
            badge_text: get("dialogsUnreadFg"),
            composer: get("historyComposeAreaBg"),
        }
    }
}
pub fn colors(context: &egui::Context) -> Colors {
    context
        .data(|d| d.get_temp::<Colors>(egui::Id::new("appearance-colors")))
        .unwrap_or_else(|| Colors::new(&Theme::default()))
}
pub fn motion(context: &egui::Context) -> Motion {
    context
        .data(|d| d.get_temp::<Motion>(egui::Id::new("appearance-motion")))
        .unwrap_or_default()
}

#[cfg(windows)]
pub fn choose_theme_file() -> io::Result<Option<std::path::PathBuf>> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Controls::Dialogs::{
        CommDlgExtendedError, GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
        OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    let mut buffer = vec![0u16; 32768];
    let filter: Vec<u16> =
        "Темы Telegram Desktop\0*.tdesktop-theme;*.tdesktop-palette\0Все файлы\0*.*\0\0"
            .encode_utf16()
            .collect();
    let title: Vec<u16> = "Выбрать тему Telegram Desktop\0".encode_utf16().collect();
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        lpstrTitle: title.as_ptr(),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_EXPLORER | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    // SAFETY: all dialog buffers stay alive and writable for this synchronous call.
    if unsafe { GetOpenFileNameW(&mut dialog) } != 0 {
        let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
        Ok(Some(std::ffi::OsString::from_wide(&buffer[..end]).into()))
    } else {
        // SAFETY: this reads the calling thread's last common-dialog error.
        let error = unsafe { CommDlgExtendedError() };
        if error == 0 {
            Ok(None)
        } else {
            Err(io::Error::other(format!(
                "Не удалось открыть выбор файла: {error}"
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telegram_palette_resolves_forward_aliases_comments_and_alpha() {
        let p = parse_palette("\u{feff}// theme\nmsgOutBg: accent; /* comment */ accent: #ad8d58cc;\nwindowBg: #141414;").unwrap();
        assert_eq!(p["msgOutBg"], [173, 141, 88, 204]);
        assert_eq!(p["windowBg"], [20, 20, 20, 255]);
        assert_eq!(p["windowFg"], [0, 0, 0, 255]);
    }

    #[test]
    fn invalid_palette_cannot_replace_the_current_theme() {
        for bad in [
            "a: b; b: a;",
            "windowBg: missing;",
            "windowBg:#12345;",
            "/* unterminated",
            "windowBg #ffffff;",
            "windowBg: #ffffff",
        ] {
            assert!(parse_palette(bad).is_err(), "{bad}");
        }
        assert!(parse_palette(&"a".repeat(524_289)).is_err());
        let many = (0..1600)
            .map(|id| format!("custom{id}:#112233;"))
            .collect::<String>();
        assert!(parse_palette(&many).is_err());
    }

    #[test]
    fn downloaded_images_are_validated_and_resized_before_becoming_textures() {
        assert!(decode_image(b"not an image", 96).is_err());
        let image = image::RgbaImage::from_pixel(240, 120, image::Rgba([90, 150, 180, 255]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        assert_eq!(
            decode_image(bytes.get_ref(), 96).unwrap().dimensions(),
            (96, 48)
        );
        assert!(decode_image(&vec![0; 8 * 1024 * 1024 + 1], 96).is_err());
    }

    #[test]
    fn motion_finishes_and_off_is_immediate() {
        assert_eq!(Motion::Off.progress(Duration::ZERO), 1.0);
        assert_eq!(Motion::Smooth.progress(Duration::ZERO), 0.0);
        assert!(Motion::Smooth.progress(Duration::from_millis(100)) > 0.0);
        assert!(
            Motion::Smooth.progress(Duration::from_millis(100))
                < Motion::Normal.progress(Duration::from_millis(100))
        );
        assert_eq!(Motion::Smooth.progress(Duration::from_secs(1)), 1.0);
    }

    fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write;
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn desktop_zip_reads_palette_and_tiled_background_without_extracting() {
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(8, 8)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let archive = zip(&[
            ("COLORS.TDESKTOP-PALETTE", b"msgOutBg: #aabbcc;"),
            ("tiled.png", bytes.get_ref()),
        ]);
        let theme = Theme::from_bytes(&archive, "Test").unwrap();
        assert_eq!(theme.palette["msgOutBg"], [170, 187, 204, 255]);
        assert!(theme.tiled);
        assert_eq!(theme.wallpaper, *bytes.get_ref());
        assert!(
            Theme::from_bytes(
                include_bytes!("../assets/themes/night.tdesktop-theme"),
                "Night"
            )
            .is_ok()
        );
    }

    #[test]
    fn bad_or_oversized_theme_archives_are_rejected() {
        for archive in [
            zip(&[("../colors.tdesktop-theme", b"windowBg: #ffffff;")]),
            zip(&[
                ("colors.tdesktop-theme", b"windowBg: #ffffff;"),
                ("background.png", b"invalid image"),
            ]),
            zip(&[("colors.tdesktop-theme", &vec![b' '; MAX_PALETTE + 1])]),
        ] {
            assert!(Theme::from_bytes(&archive, "Bad").is_err());
        }
        assert!(Theme::from_bytes(b"PK\x03\x04broken", "Bad").is_err());
        let archive = zip(&[("colors.tdesktop-theme", b"windowBg:#ffffff;")]);
        for end in (0..archive.len()).step_by(7) {
            assert!(Theme::from_bytes(&archive[..end], "Truncated").is_err());
        }
    }

    #[test]
    fn theme_color_file_has_priority_over_an_optional_palette_file() {
        let archive = zip(&[
            ("colors.tdesktop-palette", b"msgOutBg:#112233;"),
            ("colors.tdesktop-theme", b"msgOutBg:#aabbcc;"),
        ]);
        assert_eq!(
            Theme::from_bytes(&archive, "Both").unwrap().palette["msgOutBg"],
            [170, 187, 204, 255]
        );
    }

    #[test]
    #[cfg(windows)]
    fn appearance_is_encrypted_and_old_profiles_gain_defaults() {
        let root = std::env::temp_dir().join(format!(
            "ayulite-appearance-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let mut appearance = Appearance::load(&root).unwrap();
        appearance.theme =
            Theme::from_bytes(b"windowBg: #f0e0d0;", "PUBLIC-THEME-FIXTURE").unwrap();
        appearance.motion = Motion::Off;
        appearance.save(&root).unwrap();
        let bytes = std::fs::read(root.join("appearance.dat")).unwrap();
        assert!(!bytes.windows(20).any(|s| s == b"PUBLIC-THEME-FIXTURE"));
        let loaded = Appearance::load(&root).unwrap();
        assert!(loaded == appearance);
        appearance.motion = Motion::Smooth;
        appearance.save(&root).unwrap();
        assert!(Appearance::load(&root).unwrap() == appearance);
        std::fs::write(root.join("appearance.dat"), b"corrupt").unwrap();
        assert!(Appearance::load(&root).is_err());
        assert_eq!(
            std::fs::read(root.join("appearance.dat")).unwrap(),
            b"corrupt"
        );
    }
}
