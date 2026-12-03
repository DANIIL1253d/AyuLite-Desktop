#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod chat_ui;
mod media_ui;
mod native_media;
mod settings;
mod ui_icons;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

fn main() -> eframe::Result {
    let started = Instant::now();
    let mut profile = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.join("profile")))
        .unwrap_or_else(|| PathBuf::from("profile"));
    let mut benchmark = None;
    let mut invalid = None;
    let mut explicit_profile = false;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--profile") => match args.next() {
                Some(path) => {
                    profile = PathBuf::from(path);
                    explicit_profile = true;
                }
                None => invalid = Some("После --profile нужен путь".into()),
            },
            Some("--benchmark-exit-after-ms") => {
                benchmark = args
                    .next()
                    .and_then(|s| s.to_str().and_then(|s| s.parse::<u64>().ok()))
                    .filter(|n| (1000..=600_000).contains(n))
                    .map(Duration::from_millis);
                if benchmark.is_none() {
                    invalid = Some("Неверная длительность замера".into());
                }
            }
            _ => invalid = Some("Неизвестный аргумент запуска".into()),
        }
    }
    if (benchmark.is_some() || cfg!(feature = "ui-preview"))
        && (!explicit_profile
            || (profile.exists()
                && std::fs::read_dir(&profile)
                    .map(|mut d| d.next().is_some())
                    .unwrap_or(true)))
    {
        invalid = Some("Для замера нужна отдельная пустая папка --profile".into());
    }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
        .expect("Bundled icon is valid");
    eframe::run_native(
        "AyuLite Rust",
        eframe::NativeOptions {
            viewport: eframe::egui::ViewportBuilder::default()
                .with_inner_size(
                    if cfg!(feature = "ui-preview")
                        && std::env::var_os("AYULITE_PREVIEW_SMALL").is_some()
                    {
                        [760.0, 540.0]
                    } else {
                        [1100.0, 760.0]
                    },
                )
                .with_min_inner_size([760.0, 540.0])
                .with_icon(icon),
            renderer: eframe::Renderer::Glow,
            ..Default::default()
        },
        Box::new(move |cc| {
            Ok(Box::new(app::App::new(
                &cc.egui_ctx,
                profile,
                started,
                benchmark,
                invalid,
            )))
        }),
    )
}
