use eframe::egui;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

pub const CAPACITY: usize = 128;
pub const PARALLEL: usize = 2;
pub const MAX_BYTES: usize = 256 * 1024;
pub type Key = (i64, i64);
#[derive(Default)]
pub struct Cache {
    textures: HashMap<Key, (egui::TextureHandle, Instant)>,
    pending: HashMap<Key, Instant>,
    failures: HashMap<Key, Instant>,
}
impl Cache {
    pub fn request(&mut self, key: Key, now: Instant) -> bool {
        self.pending
            .retain(|_, started| now.saturating_duration_since(*started) < Duration::from_secs(15));
        self.failures
            .retain(|_, failed| now.saturating_duration_since(*failed) < Duration::from_secs(30));
        if self.textures.contains_key(&key)
            || self.pending.contains_key(&key)
            || self.failures.contains_key(&key)
            || self.pending.len() >= PARALLEL
        {
            return false;
        }
        self.pending.insert(key, now);
        true
    }
    pub fn finish(
        &mut self,
        context: &egui::Context,
        key: Key,
        current: Option<i64>,
        bytes: Option<Vec<u8>>,
        now: Instant,
    ) {
        self.pending.remove(&key);
        if current != Some(key.1) {
            return;
        }
        let image = bytes.filter(|b| b.len() <= MAX_BYTES).and_then(|b| {
            let mut reader = image::ImageReader::new(std::io::Cursor::new(b))
                .with_guessed_format()
                .ok()?;
            if !matches!(
                reader.format(),
                Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)
            ) {
                return None;
            }
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(1024);
            limits.max_image_height = Some(1024);
            limits.max_alloc = Some(8 * 1024 * 1024);
            reader.limits(limits);
            Some(
                reader
                    .decode()
                    .ok()?
                    .resize_to_fill(96, 96, image::imageops::FilterType::Triangle)
                    .into_rgba8(),
            )
        });
        let Some(image) = image else {
            if self.failures.len() >= CAPACITY {
                self.failures.clear();
            }
            self.failures.insert(key, now);
            return;
        };
        if self.textures.len() >= CAPACITY
            && !self.textures.contains_key(&key)
            && let Some(oldest) = self
                .textures
                .iter()
                .min_by_key(|(_, (_, time))| *time)
                .map(|(key, _)| *key)
        {
            self.textures.remove(&oldest);
        }
        let image = egui::ColorImage::from_rgba_unmultiplied([96, 96], image.as_raw());
        self.textures.insert(
            key,
            (
                context.load_texture("chat-avatar", image, egui::TextureOptions::LINEAR),
                now,
            ),
        );
        self.failures.remove(&key);
    }
    pub fn get(&mut self, key: Key, now: Instant) -> Option<egui::TextureId> {
        let (texture, touched) = self.textures.get_mut(&key)?;
        *touched = now;
        Some(texture.id())
    }
    pub fn retry_after(&self, key: Key, now: Instant) -> Option<Duration> {
        self.failures
            .get(&key)
            .map(|failed| {
                Duration::from_secs(30).saturating_sub(now.saturating_duration_since(*failed))
            })
            .filter(|delay| !delay.is_zero())
    }
}

pub async fn download(
    client: grammers_client::Client,
    peer: grammers_session::types::PeerRef,
    photo: i64,
) -> Option<Vec<u8>> {
    let task = async {
        let image = grammers_client::media::ChatPhoto {
            raw: grammers_client::tl::types::InputPeerPhotoFileLocation {
                big: false,
                peer: peer.into(),
                photo_id: photo,
            }
            .into(),
        };
        let mut download = client.iter_download(&image).chunk_size(32 * 1024);
        let mut bytes = Vec::new();
        while let Some(chunk) = download.next().await.ok()? {
            if bytes.len() + chunk.len() > MAX_BYTES {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        if bytes.is_empty() { None } else { Some(bytes) }
    };
    tokio::time::timeout(Duration::from_secs(12), task)
        .await
        .ok()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn png() -> Vec<u8> {
        let mut data = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(8, 8)
            .write_to(&mut data, image::ImageFormat::Png)
            .unwrap();
        data.into_inner()
    }
    #[test]
    fn visible_avatar_requests_are_deduplicated_capped_and_failure_backed_off() {
        let mut cache = Cache::default();
        let now = Instant::now();
        let ctx = egui::Context::default();
        assert!(cache.request((1, 10), now));
        assert!(!cache.request((1, 10), now));
        assert!(cache.request((2, 20), now));
        assert!(!cache.request((3, 30), now));
        cache.finish(&ctx, (1, 10), Some(10), None, now);
        assert!(!cache.request((1, 10), now + Duration::from_secs(5)));
        assert!(cache.request((1, 10), now + Duration::from_secs(31)));
    }
    #[test]
    fn stale_photo_after_change_or_removal_cannot_reappear() {
        let mut cache = Cache::default();
        let now = Instant::now();
        let ctx = egui::Context::default();
        assert!(cache.request((1, 10), now));
        cache.finish(&ctx, (1, 10), Some(11), Some(png()), now);
        assert!(cache.get((1, 10), now).is_none());
        assert!(cache.request((1, 11), now));
        cache.finish(&ctx, (1, 11), None, Some(png()), now);
        assert!(cache.get((1, 11), now).is_none());
        assert!(cache.pending.is_empty());
    }
    #[test]
    fn decoded_texture_cache_has_a_fixed_memory_bound() {
        let mut cache = Cache::default();
        let now = Instant::now();
        let ctx = egui::Context::default();
        for id in 1..=140 {
            assert!(cache.request((id, id), now));
            cache.finish(
                &ctx,
                (id, id),
                Some(id),
                Some(png()),
                now + Duration::from_millis(id as u64),
            );
        }
        assert_eq!(cache.textures.len(), CAPACITY);
        assert!(cache.get((1, 1), now).is_none());
        assert!(cache.get((140, 140), now).is_some());
        cache.finish(
            &ctx,
            (141, 141),
            Some(141),
            Some(vec![0; MAX_BYTES + 1]),
            now,
        );
        assert!(cache.get((141, 141), now).is_none());
    }
}
