use crate::ui_icons::{Icon, Icons};
use ayulite_rust::folders::Dialog;
use ayulite_rust::theme::{colors, motion};
use eframe::egui::{self, Color32, Rect};

pub fn display_time(timestamp: i64) -> String {
    #[cfg(windows)]
    if let Some(time) = local_time(timestamp) {
        return format!("{:02}:{:02}", time.wHour, time.wMinute);
    }
    let seconds = timestamp.rem_euclid(86400);
    format!("{:02}:{:02} UTC", seconds / 3600, (seconds / 60) % 60)
}

pub fn display_date(timestamp: i64) -> String {
    #[cfg(windows)]
    if let Some(time) = local_time(timestamp) {
        const MONTHS: [&str; 12] = [
            "января",
            "февраля",
            "марта",
            "апреля",
            "мая",
            "июня",
            "июля",
            "августа",
            "сентября",
            "октября",
            "ноября",
            "декабря",
        ];
        if let Some(month) = MONTHS.get(time.wMonth.saturating_sub(1) as usize) {
            return format!("{} {} {}", time.wDay, month, time.wYear);
        }
    }
    format!("День {}", timestamp.div_euclid(86400))
}

#[cfg(windows)]
fn local_time(timestamp: i64) -> Option<windows_sys::Win32::Foundation::SYSTEMTIME> {
    use windows_sys::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx},
    };
    let ticks = u64::try_from(timestamp.checked_add(11_644_473_600)?)
        .ok()?
        .checked_mul(10_000_000)?;
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: all pointers are valid; null selects the current Windows time zone.
    if unsafe { FileTimeToSystemTime(&file, &mut utc) } == 0
        || unsafe { SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), &utc, &mut local) } == 0
    {
        return None;
    }
    Some(local)
}

pub fn search_result_row(
    ui: &mut egui::Ui,
    message: &ayulite_rust::model::Message,
) -> egui::Response {
    let c = colors(ui.ctx());
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 88.0), egui::Sense::click());
    let excerpt = message
        .text
        .replace(['\n', '\r'], " ")
        .chars()
        .take(180)
        .collect::<String>();
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            format!("Открыть сообщение: {excerpt}"),
        )
    });
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            ui.painter().rect_filled(rect, 5, c.hover);
        }
        let pos = rect.left_top() + egui::vec2(8.0, 6.0);
        text(
            ui.painter(),
            if message.presentation.sender.is_empty() {
                "Сообщение"
            } else {
                &message.presentation.sender
            },
            pos,
            rect.width() - 70.0,
            13.0,
            c.accent,
        );
        ui.painter().text(
            rect.right_top() + egui::vec2(-8.0, 6.0),
            egui::Align2::RIGHT_TOP,
            display_time(message.timestamp),
            egui::FontId::proportional(11.0),
            c.secondary,
        );
        let mut job = egui::text::LayoutJob::simple(
            excerpt,
            egui::FontId::proportional(13.0),
            c.text,
            rect.width() - 16.0,
        );
        job.wrap.max_rows = 2;
        ui.painter().galley(
            pos + egui::vec2(0.0, 22.0),
            ui.painter().layout_job(job),
            c.text,
        );
        text(
            ui.painter(),
            &display_date(message.timestamp),
            pos + egui::vec2(0.0, 62.0),
            rect.width() - 16.0,
            11.0,
            c.secondary,
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Перейти к сообщению")
}

pub fn icon_button(
    ui: &mut egui::Ui,
    icons: &Icons,
    icon: Icon,
    label: &str,
    size: egui::Vec2,
) -> egui::Response {
    let response = ui
        .add(
            egui::Button::image(icons.image(icon, 22.0, colors(ui.ctx()).secondary))
                .frame(false)
                .min_size(size),
        )
        .on_hover_text(label);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    response
}

fn text(
    painter: &egui::Painter,
    value: &str,
    position: egui::Pos2,
    width: f32,
    size: f32,
    color: Color32,
) {
    let mut job = egui::text::LayoutJob::simple_singleline(
        value.replace(['\n', '\r'], " "),
        egui::FontId::proportional(size),
        color,
    );
    job.wrap.max_width = width.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    painter.galley(position, painter.layout_job(job), color);
}

fn badge(painter: &egui::Painter, center: egui::Pos2, count: u32, muted: bool) {
    if count == 0 {
        return;
    }
    let label = if count > 999 {
        "999+".into()
    } else {
        count.to_string()
    };
    let c = colors(painter.ctx());
    let width = (label.len() as f32 * 6.0 + 9.0).max(18.0);
    painter.rect_filled(
        Rect::from_center_size(center, egui::vec2(width, 18.0)),
        10,
        if muted { c.muted_badge } else { c.badge },
    );
    painter.text(
        center,
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(12.0),
        c.badge_text,
    );
}

pub fn unread_badge<'a>(dialogs: impl Iterator<Item = &'a Dialog>) -> u32 {
    dialogs
        .filter(|d| d.unread > 0 || d.unread_mark)
        .count()
        .min(u32::MAX as usize) as u32
}

pub fn folder_tab(ui: &mut egui::Ui, title: &str, selected: bool, unread: u32) -> egui::Response {
    let c = colors(ui.ctx());
    let label = ui.painter().layout_no_wrap(
        title.to_owned(),
        egui::FontId::proportional(13.0),
        c.secondary,
    );
    let width = label.size().x + 20.0 + if unread > 0 { 26.0 } else { 0.0 };
    let (r, response) = ui.allocate_exact_size(egui::vec2(width, 38.0), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            title,
        )
    });
    let t = ui.ctx().animate_bool_with_time(
        response.id.with("active"),
        selected,
        motion(ui.ctx()).seconds(),
    );
    let hover = ui.ctx().animate_bool_with_time(
        response.id.with("hover"),
        response.hovered(),
        motion(ui.ctx()).seconds(),
    );
    ui.painter()
        .rect_filled(r, 0, c.hover.gamma_multiply(hover));
    ui.painter().galley(
        r.left_top() + egui::vec2(12.0, 10.0),
        label,
        if selected { c.accent } else { c.secondary },
    );
    if unread > 0 {
        badge(
            ui.painter(),
            egui::pos2(r.right() - 16.0, r.center().y),
            unread,
            true,
        );
    }
    if t > 0.0 {
        ui.painter().rect_filled(
            Rect::from_min_size(
                egui::pos2(r.left() + 10.0, r.bottom() - 2.0),
                egui::vec2((r.width() - 20.0) * t, 2.0),
            ),
            1,
            c.accent,
        );
    }
    response
}

pub fn avatar(
    ui: &egui::Ui,
    dialog: &Dialog,
    center: egui::Pos2,
    radius: f32,
    texture: Option<egui::TextureId>,
) {
    if let Some(texture) = texture {
        egui::Image::new((texture, egui::Vec2::splat(radius * 2.0)))
            .corner_radius(radius)
            .paint_at(
                ui,
                Rect::from_center_size(center, egui::Vec2::splat(radius * 2.0)),
            );
        return;
    }
    let p = ui.painter();
    let palette = [
        Color32::from_rgb(88, 153, 214),
        Color32::from_rgb(96, 182, 151),
        Color32::from_rgb(187, 121, 196),
        Color32::from_rgb(219, 159, 92),
        Color32::from_rgb(215, 113, 116),
    ];
    p.circle_filled(
        center,
        radius,
        if dialog.saved_messages {
            Color32::from_rgb(99, 74, 153)
        } else {
            palette[dialog.id.unsigned_abs() as usize % palette.len()]
        },
    );
    if dialog.saved_messages {
        let r = Rect::from_center_size(center, egui::vec2(radius * 0.65, radius));
        p.add(egui::Shape::closed_line(
            vec![
                r.left_top(),
                r.right_top(),
                r.right_bottom(),
                r.center(),
                r.left_bottom(),
            ],
            egui::Stroke::new(1.7_f32, Color32::WHITE),
        ));
    } else {
        let initials = dialog
            .name
            .split_whitespace()
            .take(2)
            .filter_map(|s| s.chars().next())
            .flat_map(char::to_uppercase)
            .collect::<String>();
        p.text(
            center,
            egui::Align2::CENTER_CENTER,
            initials,
            egui::FontId::proportional(radius * 0.8),
            Color32::WHITE,
        );
    }
}

pub fn dialog_row(
    ui: &mut egui::Ui,
    icons: &Icons,
    dialog: &Dialog,
    selected: bool,
    texture: Option<egui::TextureId>,
) -> egui::Response {
    let c = colors(ui.ctx());
    let response = ui
        .push_id(dialog.id, |ui| {
            ui.add(
                egui::Button::new("")
                    .frame(false)
                    .min_size(egui::vec2(ui.available_width(), 62.0)),
            )
        })
        .inner;
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            format!(
                "{}{} · {} непрочитанных",
                dialog.name,
                if dialog.archived {
                    " · В архиве"
                } else {
                    ""
                },
                dialog.unread
            ),
        )
    });
    let r = response.rect;
    let p = ui.painter();
    let t = ui.ctx().animate_bool_with_time(
        response.id.with("hover"),
        response.hovered() || response.has_focus(),
        motion(ui.ctx()).seconds(),
    );
    if selected {
        p.rect_filled(r, 0, c.active);
    } else if t > 0.0 {
        p.rect_filled(r, 0, c.hover.gamma_multiply(t));
    }
    avatar(
        ui,
        dialog,
        egui::pos2(r.left() + 33.0, r.top() + 31.0),
        23.0,
        texture.filter(|_| !dialog.saved_messages),
    );
    let mut x = r.left() + 68.0;
    if matches!(
        dialog.kind,
        ayulite_rust::folders::DialogKind::Group
            | ayulite_rust::folders::DialogKind::Community
            | ayulite_rust::folders::DialogKind::Channel
    ) {
        icons.paint(
            p,
            if dialog.kind == ayulite_rust::folders::DialogKind::Channel {
                Icon::Channels
            } else {
                Icon::Groups
            },
            Rect::from_min_size(egui::pos2(x, r.top() + 13.0), egui::Vec2::splat(11.0)),
            if selected { c.active_name } else { c.name },
        );
        x += 14.0;
    }
    let name = if dialog.saved_messages {
        "Избранное"
    } else {
        &dialog.name
    };
    text(
        p,
        name,
        egui::pos2(x, r.top() + 10.0),
        r.width() - 136.0,
        13.5,
        if selected { c.active_name } else { c.name },
    );
    if dialog.date != 0 {
        text(
            p,
            &display_time(dialog.date),
            egui::pos2(r.right() - 45.0, r.top() + 12.0),
            40.0,
            11.0,
            if selected { c.active_date } else { c.date },
        );
    }
    text(
        p,
        &dialog.preview,
        egui::pos2(x, r.top() + 34.0),
        r.width() - 113.0,
        13.0,
        if selected {
            c.active_preview
        } else {
            c.preview
        },
    );
    if dialog.unread > 0 || dialog.unread_mark {
        badge(
            p,
            egui::pos2(r.right() - 22.0, r.top() + 42.0),
            dialog.unread.max(1),
            dialog.muted,
        );
    } else if dialog.pinned || dialog.archived {
        icons.paint(
            p,
            if dialog.pinned {
                Icon::Pin
            } else {
                Icon::Archive
            },
            Rect::from_center_size(
                egui::pos2(r.right() - 20.0, r.top() + 43.0),
                egui::Vec2::splat(14.0),
            ),
            c.secondary,
        );
    }
    if dialog.muted {
        icons.paint(
            p,
            Icon::Mute,
            Rect::from_center_size(
                egui::pos2(r.right() - 57.0, r.top() + 19.0),
                egui::Vec2::splat(12.0),
            ),
            c.secondary,
        );
    }
    response
}

pub fn archive_row(
    ui: &mut egui::Ui,
    _icons: &Icons,
    _preview: &str,
    unread: u32,
) -> egui::Response {
    let c = colors(ui.ctx());
    let response = ui.add(
        egui::Button::new("")
            .frame(false)
            .min_size(egui::vec2(ui.available_width(), 40.0)),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), "Архив чатов")
    });
    let r = response.rect;
    let t = ui.ctx().animate_bool_with_time(
        response.id,
        response.hovered(),
        motion(ui.ctx()).seconds(),
    );
    ui.painter().rect_filled(r, 0, c.hover.gamma_multiply(t));
    text(
        ui.painter(),
        "Архив",
        egui::pos2(r.left() + 18.0, r.top() + 11.0),
        r.width() - 65.0,
        13.0,
        c.name,
    );
    badge(
        ui.painter(),
        egui::pos2(r.right() - 25.0, r.center().y),
        unread,
        true,
    );
    response
}

pub fn message_job_with_text(
    message: &ayulite_rust::model::Message,
    c: ayulite_rust::theme::Colors,
    read: bool,
    body: &str,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        body,
        0.0,
        egui::TextFormat {
            font_id: egui::FontId::proportional(14.0),
            color: if message.outgoing { c.out_fg } else { c.in_fg },
            ..Default::default()
        },
    );
    let status = if message.outgoing {
        if read { " ✓✓" } else { " ✓" }
    } else {
        ""
    };
    job.append(
        &format!("   {}{}", display_time(message.timestamp), status),
        0.0,
        egui::TextFormat {
            font_id: egui::FontId::proportional(11.0),
            color: if message.outgoing {
                c.out_time
            } else {
                c.in_time
            },
            valign: egui::Align::BOTTOM,
            ..Default::default()
        },
    );
    job
}

pub fn paint_qr(painter: &egui::Painter, code: &qrcodegen::QrCode, rect: Rect) {
    // Four quiet modules and integer physical pixels keep the login QR scannable.
    let scale = painter.ctx().pixels_per_point();
    let module = ((rect.width() * scale) / (code.size() + 8) as f32)
        .floor()
        .max(1.0)
        / scale;
    let size = module * code.size() as f32;
    let origin = (rect.center() - egui::Vec2::splat(size / 2.0)) * scale;
    let origin = egui::pos2(origin.x.round() / scale, origin.y.round() / scale);
    for y in 0..code.size() {
        for x in 0..code.size() {
            if code.get_module(x, y) {
                painter.rect_filled(
                    Rect::from_min_size(
                        origin + egui::vec2(x as f32 * module, y as f32 * module),
                        egui::Vec2::splat(module),
                    ),
                    0,
                    Color32::BLACK,
                );
            }
        }
    }
}

#[cfg(all(test, windows))]
mod time_tests {
    use super::*;
    #[test]
    fn native_clock_handles_unix_epoch_and_rejects_unrepresentable_file_times() {
        let time = local_time(0).expect("Windows time zone");
        assert!(time.wHour < 24 && time.wMinute < 60);
        assert_eq!(
            display_time(0),
            format!("{:02}:{:02}", time.wHour, time.wMinute)
        );
        assert!(local_time(i64::MAX).is_none());
        assert!(local_time(i64::MIN).is_none());
        assert!(display_time(i64::MAX).ends_with(" UTC"));
    }
}
