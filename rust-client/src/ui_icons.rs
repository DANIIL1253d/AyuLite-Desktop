use eframe::egui::{self, Color32, Rect, TextureHandle};

#[derive(Clone, Copy)]
#[repr(usize)]
pub enum Icon {
    Menu,
    All,
    Folder,
    Work,
    Groups,
    Channels,
    Archive,
    Search,
    Send,
    Back,
    Pin,
    Mute,
    More,
    Settings,
    Attach,
    Emoji,
}

const FILES: [(&str, &[u8]); 16] = [
    ("menu", include_bytes!("../assets/chat/menu.png")),
    ("all", include_bytes!("../assets/chat/all.png")),
    ("folder", include_bytes!("../assets/chat/folder.png")),
    ("work", include_bytes!("../assets/chat/work.png")),
    ("groups", include_bytes!("../assets/chat/groups.png")),
    ("channels", include_bytes!("../assets/chat/channels.png")),
    ("archive", include_bytes!("../assets/chat/archive.png")),
    ("search", include_bytes!("../assets/chat/search.png")),
    ("send", include_bytes!("../assets/chat/send.png")),
    ("back", include_bytes!("../assets/chat/back.png")),
    ("pin", include_bytes!("../assets/chat/pin.png")),
    ("mute", include_bytes!("../assets/chat/mute.png")),
    ("more", include_bytes!("../assets/chat/more.png")),
    ("settings", include_bytes!("../assets/chat/settings.png")),
    ("attach", include_bytes!("../assets/chat/attach.png")),
    ("emoji", include_bytes!("../assets/chat/emoji.png")),
];

pub struct Icons([TextureHandle; FILES.len()]);

impl Icons {
    pub fn new(context: &egui::Context) -> Self {
        Self(FILES.map(|(name, data)| {
            let image = eframe::icon_data::from_png_bytes(data).expect("Bundled Telegram icon");
            // Telegram's raster assets encode opacity in the grayscale channel.
            let pixels = image
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| Color32::from_white_alpha(pixel[0]))
                .collect();
            context.load_texture(
                format!("chat-{name}"),
                egui::ColorImage::new([image.width as usize, image.height as usize], pixels),
                Default::default(),
            )
        }))
    }

    pub fn image(&self, icon: Icon, size: f32, tint: Color32) -> egui::Image<'static> {
        egui::Image::new((self.0[icon as usize].id(), egui::Vec2::splat(size))).tint(tint)
    }

    pub fn paint(&self, painter: &egui::Painter, icon: Icon, rect: Rect, tint: Color32) {
        painter.image(
            self.0[icon as usize].id(),
            rect,
            Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            tint,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_chat_icons_are_nonempty_grayscale_masks() {
        for (name, data) in FILES {
            let image = eframe::icon_data::from_png_bytes(data).expect(name);
            assert!(image.width > 0 && image.height > 0, "{name}");
            let pixels = image.rgba.as_chunks::<4>().0;
            assert!(
                pixels.iter().all(|p| p[0] == p[1] && p[1] == p[2]),
                "{name}"
            );
            assert!(pixels.iter().any(|p| p[0] > 0), "Empty icon: {name}");
            assert!(pixels.iter().any(|p| p[0] == 0), "Opaque square: {name}");
        }
    }
}
