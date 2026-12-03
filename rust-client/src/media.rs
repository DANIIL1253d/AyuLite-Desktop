use grammers_client::{
    Client,
    media::{Document, Downloadable, Media, PhotoSize},
    message::{InputMessage, Message},
    tl,
};
use image::ImageDecoder;
use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum MediaKind {
    Photo,
    Image,
    Video,
    Animation,
    Sticker,
    Audio,
    Voice,
    File,
}

impl MediaKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Photo | Self::Image => "Фотография",
            Self::Video => "Видео",
            Self::Animation => "GIF",
            Self::Sticker => "Стикер",
            Self::Audio => "Аудио",
            Self::Voice => "Голосовое сообщение",
            Self::File => "Файл",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum CatalogKind {
    Favorites,
    Recent,
    SavedGifs,
    StickerSet(i64),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StickerSetInfo {
    pub id: i64,
    pub title: String,
    pub access_hash: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaItem {
    pub id: i64,
    pub kind: MediaKind,
    pub name: String,
    pub mime_type: String,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    pub duration_seconds: Option<f64>,
    pub emoji: String,
    pub spoiler: bool,
}

#[derive(Clone, Debug)]
pub struct MediaSource {
    raw: Media,
    item: MediaItem,
}

#[derive(Debug)]
pub struct DecodedImage {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

pub const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_THUMBNAIL_BYTES: usize = 1024 * 1024;
pub const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_CATALOG_ITEMS: usize = 4096;
const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;
const THUMBNAIL_SIDE: u32 = 320;
const IMAGE_SIDE: u32 = 1600;

impl MediaItem {
    pub fn is_image(&self) -> bool {
        matches!(self.kind, MediaKind::Photo | MediaKind::Image)
            || (self.kind == MediaKind::Sticker
                && matches!(
                    self.mime_type.as_str(),
                    "image/webp" | "image/png" | "image/jpeg"
                ))
    }

    pub fn playback_extension(&self) -> Option<&'static str> {
        if !matches!(
            self.kind,
            MediaKind::Video | MediaKind::Animation | MediaKind::Audio | MediaKind::Voice
        ) {
            return None;
        }
        match self.mime_type.as_str() {
            "video/mp4" => Some("mp4"),
            "video/webm" => Some("webm"),
            "video/quicktime" => Some("mov"),
            "image/gif" => Some("gif"),
            "audio/mpeg" | "audio/mp3" => Some("mp3"),
            "audio/ogg" => Some("ogg"),
            "audio/opus" => Some("opus"),
            "audio/mp4" | "audio/x-m4a" => Some("m4a"),
            "audio/wav" | "audio/x-wav" => Some("wav"),
            "audio/flac" => Some("flac"),
            _ => None,
        }
    }
}

impl MediaSource {
    fn from_raw(raw: Media) -> Option<Self> {
        let item = match &raw {
            Media::Photo(photo) => {
                if photo.ttl_seconds().is_some() {
                    return None;
                }
                let Some(tl::enums::Photo::Photo(details)) = photo.raw.photo.as_ref() else {
                    return None;
                };
                let (width, height) = photo
                    .thumbs()
                    .iter()
                    .filter_map(thumbnail_dimensions)
                    .max_by_key(|(w, h)| u64::from(*w) * u64::from(*h))
                    .unwrap_or_default();
                MediaItem {
                    id: details.id,
                    kind: MediaKind::Photo,
                    name: "Фотография".into(),
                    mime_type: "image/jpeg".into(),
                    size: photo.size().unwrap_or_default() as u64,
                    width,
                    height,
                    duration_seconds: None,
                    emoji: String::new(),
                    spoiler: photo.is_spoiler(),
                }
            }
            Media::Document(doc) => document_item(doc)?,
            Media::Sticker(sticker) => document_item(&sticker.document)?,
            _ => return None,
        };
        Some(Self { raw, item })
    }
    pub fn item(&self) -> MediaItem {
        self.item.clone()
    }
    pub fn playback_extension(&self) -> Option<&'static str> {
        self.item.playback_extension()
    }
    pub fn input_message(&self) -> InputMessage {
        InputMessage::new().copy_media(&self.raw)
    }
    fn thumbs(&self) -> Vec<PhotoSize> {
        match &self.raw {
            Media::Photo(p) => p.thumbs(),
            Media::Document(d) => d.thumbs(),
            Media::Sticker(s) => s.document.thumbs(),
            _ => vec![],
        }
    }
}

pub fn from_message(message: &Message) -> Option<MediaSource> {
    MediaSource::from_raw(message.media()?)
}

fn document_item(document: &Document) -> Option<MediaItem> {
    if document.raw.ttl_seconds.is_some() {
        return None;
    }
    let Some(tl::enums::Document::Document(raw)) = &document.raw.document else {
        return None;
    };
    let size = u64::try_from(raw.size).ok()?;
    let sticker = raw.attributes.iter().find_map(|a| match a {
        tl::enums::DocumentAttribute::Sticker(s) => Some(s),
        _ => None,
    });
    let voice = raw
        .attributes
        .iter()
        .any(|a| matches!(a,tl::enums::DocumentAttribute::Audio(a) if a.voice));
    let kind = if sticker.is_some() {
        MediaKind::Sticker
    } else if document.is_animated() || raw.mime_type == "image/gif" {
        MediaKind::Animation
    } else if voice {
        MediaKind::Voice
    } else if raw.mime_type.starts_with("video/") {
        MediaKind::Video
    } else if raw.mime_type.starts_with("audio/") {
        MediaKind::Audio
    } else if matches!(
        raw.mime_type.as_str(),
        "image/png" | "image/jpeg" | "image/webp"
    ) {
        MediaKind::Image
    } else {
        MediaKind::File
    };
    let (width, height) = document
        .resolution()
        .filter(|(w, h)| *w > 0 && *h > 0)
        .map(|(w, h)| (w as u32, h as u32))
        .unwrap_or_default();
    let name = display_text(
        document
            .name()
            .filter(|name| !name.is_empty())
            .unwrap_or(kind.label()),
        256,
    );
    Some(MediaItem {
        id: raw.id,
        kind,
        name,
        mime_type: raw.mime_type.clone(),
        size,
        width,
        height,
        duration_seconds: document.duration().filter(|d| d.is_finite() && *d >= 0.0),
        emoji: sticker
            .map(|s| display_text(&s.alt, 32))
            .unwrap_or_default(),
        spoiler: document.is_spoiler(),
    })
}

fn display_text(text: &str, max_chars: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect()
}

fn document_source(raw: tl::enums::Document) -> Option<MediaSource> {
    MediaSource::from_raw(Media::Document(Document::from_raw_media(
        tl::types::MessageMediaDocument {
            nopremium: false,
            spoiler: false,
            video: false,
            round: false,
            voice: false,
            document: Some(raw),
            alt_documents: None,
            video_cover: None,
            video_timestamp: None,
            ttl_seconds: None,
        },
    )))
}

fn thumbnail_dimensions(thumb: &PhotoSize) -> Option<(u32, u32)> {
    let (w, h) = match thumb {
        PhotoSize::Size(s) => (s.width, s.height),
        PhotoSize::Cached(s) => (s.width, s.height),
        PhotoSize::Progressive(s) => (s.width, s.height),
        _ => return None,
    };
    if w > 0 && h > 0 {
        Some((w as u32, h as u32))
    } else {
        None
    }
}

fn choose_thumbnail(thumbs: Vec<PhotoSize>, side: u32, max_bytes: usize) -> Option<PhotoSize> {
    thumbs
        .into_iter()
        .filter(|t| {
            !matches!(t, PhotoSize::Empty(_) | PhotoSize::Path(_))
                && t.size() > 0
                && t.size() <= max_bytes
        })
        .min_by_key(|t| {
            let (w, h) = thumbnail_dimensions(t).unwrap_or_default();
            let area = u64::from(w) * u64::from(h);
            if w.max(h) >= side {
                (0, area)
            } else {
                (1, u64::MAX - area)
            }
        })
}

// PhotoSize omits the media DC, so retain it when downloading cross-DC thumbnails.
struct Thumbnail {
    size: PhotoSize,
    dc: Option<i32>,
}
impl Downloadable for Thumbnail {
    fn to_raw_input_location(&self) -> Option<tl::enums::InputFileLocation> {
        self.size.to_raw_input_location()
    }
    fn to_data(&self) -> Option<Vec<u8>> {
        self.size.to_data()
    }
    fn size(&self) -> Option<usize> {
        Some(self.size.size())
    }
    fn dc_id(&self) -> Option<i32> {
        self.dc
    }
}

async fn download_bytes<D: Downloadable>(
    client: &Client,
    source: &D,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    if source.size().is_some_and(|size| size > max_bytes) {
        return Err("Файл слишком большой для просмотра".into());
    }
    let mut download = client.iter_download(source).chunk_size(64 * 1024);
    let mut bytes = Vec::new();
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(20), download.next())
        .await
        .map_err(|_| "Время загрузки медиа истекло")?
        .map_err(|_| "Не удалось загрузить медиа. Попробуйте ещё раз")?
    {
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err("Файл слишком большой для просмотра".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.is_empty() {
        Err("Медиа недоступно".into())
    } else {
        Ok(bytes)
    }
}

async fn decoded(bytes: Vec<u8>, side: u32) -> Result<DecodedImage, String> {
    tokio::task::spawn_blocking(move || decode_image(bytes, side))
        .await
        .map_err(|_| "Не удалось обработать изображение".to_string())?
}

pub async fn download_thumbnail(
    client: &Client,
    source: &MediaSource,
) -> Result<DecodedImage, String> {
    let task = async {
        let bytes = if let Some(size) =
            choose_thumbnail(source.thumbs(), THUMBNAIL_SIDE, MAX_THUMBNAIL_BYTES)
        {
            download_bytes(
                client,
                &Thumbnail {
                    size,
                    dc: source.raw.dc_id(),
                },
                MAX_THUMBNAIL_BYTES,
            )
            .await?
        } else if source.item.is_image() && source.item.size <= MAX_THUMBNAIL_BYTES as u64 {
            download_bytes(client, &source.raw, MAX_THUMBNAIL_BYTES).await?
        } else {
            return Err("Предпросмотр недоступен".into());
        };
        decoded(bytes, THUMBNAIL_SIDE).await
    };
    tokio::time::timeout(Duration::from_secs(30), task)
        .await
        .map_err(|_| "Время загрузки медиа истекло".to_string())?
}

pub async fn download_image(client: &Client, source: &MediaSource) -> Result<DecodedImage, String> {
    if !source.item.is_image() {
        return Err("Это медиа открывается в проигрывателе".into());
    }
    let task = async {
        let bytes = if matches!(source.raw, Media::Photo(_)) {
            let size = choose_thumbnail(source.thumbs(), IMAGE_SIDE, MAX_IMAGE_BYTES)
                .ok_or("Фотография недоступна")?;
            download_bytes(
                client,
                &Thumbnail {
                    size,
                    dc: source.raw.dc_id(),
                },
                MAX_IMAGE_BYTES,
            )
            .await?
        } else {
            download_bytes(client, &source.raw, MAX_IMAGE_BYTES).await?
        };
        decoded(bytes, IMAGE_SIDE).await
    };
    tokio::time::timeout(Duration::from_secs(60), task)
        .await
        .map_err(|_| "Время загрузки медиа истекло".to_string())?
}

fn decode_image(bytes: Vec<u8>, max_side: u32) -> Result<DecodedImage, String> {
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES || max_side == 0 || max_side > IMAGE_SIDE {
        return Err("Изображение превышает допустимый размер".into());
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| "Не удалось прочитать изображение")?;
    if !matches!(
        reader.format(),
        Some(
            image::ImageFormat::Png
                | image::ImageFormat::Jpeg
                | image::ImageFormat::WebP
                | image::ImageFormat::Gif
        )
    ) {
        return Err("Формат изображения не поддерживается".into());
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let decoder = reader
        .into_decoder()
        .map_err(|_| "Не удалось прочитать изображение")?;
    let (width, height) = decoder.dimensions();
    if width == 0
        || height == 0
        || decoder.total_bytes() > MAX_DECODE_BYTES
        || u64::from(width) * u64::from(height) * 4 > MAX_DECODE_BYTES
    {
        return Err("Изображение превышает допустимое разрешение".into());
    }
    let decoded = image::DynamicImage::from_decoder(decoder)
        .map_err(|_| "Не удалось декодировать изображение")?;
    let image = if width > max_side || height > max_side {
        decoded.resize(max_side, max_side, image::imageops::FilterType::Triangle)
    } else {
        decoded
    }
    .into_rgba8();
    Ok(DecodedImage {
        width: image.width() as usize,
        height: image.height() as usize,
        rgba: image.into_raw(),
    })
}

struct PartialFile {
    file: Option<File>,
    path: PathBuf,
    complete: bool,
}
impl Drop for PartialFile {
    fn drop(&mut self) {
        self.file.take();
        if !self.complete {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn valid_playback_header(extension: &str, bytes: &[u8]) -> bool {
    match extension {
        "mp4" | "m4a" | "mov" => {
            bytes.len() >= 12 && matches!(&bytes[4..8], b"ftyp" | b"moov" | b"mdat" | b"wide")
        }
        "webm" => bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]),
        "gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "ogg" | "opus" => bytes.starts_with(b"OggS"),
        "mp3" => {
            bytes.starts_with(b"ID3")
                || (bytes.len() >= 2 && bytes[0] == 0xff && bytes[1] & 0xe0 == 0xe0)
        }
        "wav" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE"),
        "flac" => bytes.starts_with(b"fLaC"),
        _ => false,
    }
}

/// Writes only a new file selected by an explicit playback action; cancellation removes partial data.
pub async fn download_file(
    client: &Client,
    source: &MediaSource,
    target: &Path,
) -> Result<(), String> {
    let extension = source
        .playback_extension()
        .ok_or("Этот тип файла нельзя открыть в проигрывателе")?;
    if target.extension().and_then(|s| s.to_str()) != Some(extension) {
        return Err("Некорректное расширение медиафайла".into());
    }
    if source.item.size == 0 || source.item.size > MAX_FILE_BYTES {
        return Err("Для просмотра доступны файлы до 256 МиБ".into());
    }
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(|_| "Не удалось создать временный медиафайл")?;
    let mut partial = PartialFile {
        file: Some(file),
        path: target.to_owned(),
        complete: false,
    };
    let task = async {
        let mut download = client.iter_download(&source.raw).chunk_size(128 * 1024);
        let mut total = 0_u64;
        while let Some(chunk) = tokio::time::timeout(Duration::from_secs(20), download.next())
            .await
            .map_err(|_| "Время загрузки медиа истекло")?
            .map_err(|_| "Не удалось загрузить медиа. Попробуйте ещё раз")?
        {
            total = total.saturating_add(chunk.len() as u64);
            if total == chunk.len() as u64 && !valid_playback_header(extension, &chunk) {
                return Err("Содержимое файла не соответствует формату медиа".into());
            }
            if total > MAX_FILE_BYTES || total > source.item.size {
                return Err("Размер медиафайла изменился".to_string());
            }
            partial
                .file
                .as_mut()
                .expect("file open during download")
                .write_all(&chunk)
                .map_err(|_| "Не удалось сохранить медиафайл")?;
        }
        if total != source.item.size {
            return Err("Медиафайл загружен не полностью".into());
        }
        partial
            .file
            .as_mut()
            .expect("file open during download")
            .flush()
            .map_err(|_| "Не удалось сохранить медиафайл")?;
        Ok(())
    };
    tokio::time::timeout(Duration::from_secs(180), task)
        .await
        .map_err(|_| "Время загрузки медиа истекло".to_string())??;
    partial.complete = true;
    Ok(())
}

pub async fn load_catalog(
    client: &Client,
    kind: CatalogKind,
    access_hash: Option<i64>,
) -> Result<Vec<MediaSource>, String> {
    let task = async {
        let documents = match kind {
            CatalogKind::Favorites => match client
                .invoke(&tl::functions::messages::GetFavedStickers { hash: 0 })
                .await
                .map_err(|_| "Не удалось загрузить избранные стикеры")?
            {
                tl::enums::messages::FavedStickers::Stickers(s) => s.stickers,
                _ => vec![],
            },
            CatalogKind::Recent => match client
                .invoke(&tl::functions::messages::GetRecentStickers {
                    attached: false,
                    hash: 0,
                })
                .await
                .map_err(|_| "Не удалось загрузить недавние стикеры")?
            {
                tl::enums::messages::RecentStickers::Stickers(s) => s.stickers,
                _ => vec![],
            },
            CatalogKind::SavedGifs => match client
                .invoke(&tl::functions::messages::GetSavedGifs { hash: 0 })
                .await
                .map_err(|_| "Не удалось загрузить сохранённые GIF")?
            {
                tl::enums::messages::SavedGifs::Gifs(g) => g.gifs,
                _ => vec![],
            },
            CatalogKind::StickerSet(id) => match client
                .invoke(&tl::functions::messages::GetStickerSet {
                    stickerset: tl::types::InputStickerSetId {
                        id,
                        access_hash: access_hash.ok_or("Набор стикеров недоступен")?,
                    }
                    .into(),
                    hash: 0,
                })
                .await
                .map_err(|_| "Не удалось загрузить набор стикеров")?
            {
                tl::enums::messages::StickerSet::Set(s) => s.documents,
                _ => vec![],
            },
        };
        if documents.len() > MAX_CATALOG_ITEMS {
            return Err("Слишком много элементов в наборе".to_string());
        }
        let mut seen = HashSet::new();
        Ok(documents
            .into_iter()
            .filter_map(document_source)
            .filter(|s| seen.insert(s.item.id))
            .collect())
    };
    tokio::time::timeout(Duration::from_secs(30), task)
        .await
        .map_err(|_| "Время загрузки набора истекло".to_string())?
}

pub async fn load_sticker_sets(client: &Client) -> Result<Vec<StickerSetInfo>, String> {
    let result = tokio::time::timeout(
        Duration::from_secs(30),
        client.invoke(&tl::functions::messages::GetAllStickers { hash: 0 }),
    )
    .await
    .map_err(|_| "Время загрузки стикеров истекло")?
    .map_err(|_| "Не удалось загрузить установленные стикеры")?;
    let sets = match result {
        tl::enums::messages::AllStickers::Stickers(s) => s.sets,
        _ => vec![],
    };
    if sets.len() > MAX_CATALOG_ITEMS {
        return Err("Слишком много наборов стикеров".into());
    }
    Ok(sets
        .into_iter()
        .filter_map(|s| {
            let tl::enums::StickerSet::Set(s) = s;
            (!s.archived && !s.masks && !s.emojis).then(|| StickerSetInfo {
                id: s.id,
                title: display_text(&s.title, 128),
                access_hash: s.access_hash,
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_rejects_executables_even_when_telegram_labels_them_as_video() {
        assert!(valid_playback_header("mp4", b"\0\0\0\x18ftypisom"));
        assert!(valid_playback_header("ogg", b"OggS\0\x02"));
        for extension in [
            "mp4", "webm", "mov", "gif", "mp3", "m4a", "ogg", "opus", "flac", "wav",
        ] {
            assert!(!valid_playback_header(extension, b"MZ executable fixture"));
            assert!(!valid_playback_header(extension, b""));
        }
        let path =
            std::env::temp_dir().join(format!("ayulite-partial-fixture-{}", std::process::id()));
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .unwrap();
        drop(PartialFile {
            file: Some(file),
            path: path.clone(),
            complete: false,
        });
        assert!(
            !path.exists(),
            "failed or cancelled downloads must remove partial plaintext files"
        );
    }

    fn document(
        mime: &str,
        name: &str,
        attrs: Vec<tl::enums::DocumentAttribute>,
    ) -> tl::enums::Document {
        tl::types::Document {
            id: 12,
            access_hash: 34,
            file_reference: vec![1, 2],
            date: 0,
            mime_type: mime.into(),
            size: 20,
            thumbs: None,
            video_thumbs: None,
            dc_id: 4,
            attributes: attrs
                .into_iter()
                .chain([tl::types::DocumentAttributeFilename {
                    file_name: name.into(),
                }
                .into()])
                .collect(),
        }
        .into()
    }

    #[test]
    fn documents_choose_sticker_before_animation_and_use_only_safe_playback_suffixes() {
        let gif = document_source(document(
            "video/mp4",
            "../../evil.exe",
            vec![tl::enums::DocumentAttribute::Animated],
        ))
        .unwrap();
        assert_eq!(gif.item().kind, MediaKind::Animation);
        assert_eq!(gif.playback_extension(), Some("mp4"));
        let sticker = document_source(document(
            "image/webp",
            "x.webp",
            vec![
                tl::types::DocumentAttributeSticker {
                    mask: false,
                    alt: "🙂".into(),
                    stickerset: tl::enums::InputStickerSet::Empty,
                    mask_coords: None,
                }
                .into(),
            ],
        ))
        .unwrap();
        assert_eq!(sticker.item().kind, MediaKind::Sticker);
        assert_eq!(sticker.item().emoji, "🙂");
        assert_eq!(sticker.playback_extension(), None);
        let exe = document_source(document(
            "application/octet-stream",
            "photo.mp4.exe",
            vec![],
        ))
        .unwrap();
        assert_eq!(exe.item().kind, MediaKind::File);
        assert_eq!(exe.playback_extension(), None);
    }

    #[test]
    fn empty_documents_and_expiring_photos_cannot_be_downloaded() {
        assert!(document_source(tl::types::DocumentEmpty { id: 5 }.into()).is_none());
        let photo = Media::Photo(grammers_client::media::Photo::from_raw_media(
            tl::types::MessageMediaPhoto {
                spoiler: false,
                photo: Some(tl::types::PhotoEmpty { id: 8 }.into()),
                ttl_seconds: Some(5),
                live_photo: false,
                video: None,
            },
        ));
        assert!(MediaSource::from_raw(photo).is_none());
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(width, height)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn decoding_is_bounded_and_preserves_aspect_ratio() {
        let decoded = decode_image(png(400, 200), 200).unwrap();
        assert_eq!(
            (decoded.width, decoded.height, decoded.rgba.len()),
            (200, 100, 80000)
        );
        assert!(decode_image(png(8193, 1), 200).is_err());
        assert!(decode_image(vec![0; MAX_IMAGE_BYTES + 1], 200).is_err());
        assert!(decode_image(vec![], 200).is_err());
    }
}
