//! "This PC" overview (Windows "/"): one tile per drive with its label,
//! type icon, a usage bar (red above 90 %) and "X free of Y", like the
//! Devices and drives group of the Windows shell. Clicking a tile opens
//! the drive. Details arrive per drive (`Job::DriveInfo`), so a slow
//! network or optical drive only delays its own tile.

use std::path::Path;

use iced::Widget as _;
use iced::widget::{button, column, container, row, scrollable, text, Space};
use iced::{Color, Element, Length};

use crate::fs::{DriveInfo, DriveKind};
use crate::model::{format_size, Explorer, Message};
use crate::ui_common::{bg, icon, skin};

const TILE_W: f32 = 264.0;
const GAP: f32 = 12.0;
const PAD: f32 = 16.0;

fn info<'a>(state: &'a Explorer, mount: &Path) -> Option<&'a DriveInfo> {
    state.drives.iter().find(|d| d.mount == mount)
}

/// "Data (D:)", "Local Disk (C:)", … ; `fallback` until details arrive.
pub(crate) fn drive_name(state: &Explorer, mount: &Path, fallback: &str) -> String {
    let letter = mount.to_string_lossy().trim_end_matches(['\\', '/']).to_string();
    let Some(d) = info(state, mount) else { return fallback.to_string() };
    let label = match (&d.label, d.kind) {
        (Some(l), _) => l.clone(),
        (None, DriveKind::Fixed) => "Local Disk".into(),
        (None, DriveKind::Removable) => "USB Drive".into(),
        (None, DriveKind::Network) => "Network Drive".into(),
        (None, DriveKind::Optical) => "DVD Drive".into(),
        (None, DriveKind::Ram) => "RAM Disk".into(),
        (None, DriveKind::Unknown) => return fallback.to_string(),
    };
    if letter.is_empty() { label } else { format!("{label} ({letter})") }
}

pub(crate) fn drive_icon(state: &Explorer, mount: &Path) -> &'static str {
    match info(state, mount).map(|d| d.kind) {
        Some(DriveKind::Optical) => "disc",
        Some(DriveKind::Network) => "network",
        _ => "drive",
    }
}

fn usage_bar(frac: f32, skin: skin::Skin) -> Element<'static, Message> {
    let used = (frac.clamp(0.0, 1.0) * 1000.0) as u16;
    let fill = if frac >= 0.9 { Color::from_rgb(0.85, 0.16, 0.16) } else { skin.accent };
    row![
        container(Space::new().height(Length::Fixed(12.0))).width(Length::FillPortion(used.max(1))).style(bg(fill)),
        container(Space::new().height(Length::Fixed(12.0)))
            .width(Length::FillPortion((1000 - used).max(1)))
            .style(bg(skin.sep)),
    ]
    .width(Length::Fill)
    .boxed()
}

fn tile(state: &Explorer, mount: &Path, fallback: &str, skin: skin::Skin) -> Element<'static, Message> {
    let d = info(state, mount);
    let mut lines = column![text(drive_name(state, mount, fallback)).size(12).color(skin.text)].spacing(4);
    match d.and_then(|d| d.space).filter(|(_, total)| *total > 0) {
        Some((free, total)) => {
            let used = total.saturating_sub(free);
            lines = lines.push(usage_bar(used as f32 / total as f32, skin));
            lines = lines.push(
                text(format!("{} free of {}", format_size(free), format_size(total)))
                    .size(11)
                    .color(skin.subtle)
                    .boxed(),
            );
        }
        None => {
            let note = match d {
                None => "Reading…",
                Some(d) if d.kind == DriveKind::Optical => "No disc",
                Some(_) => "Not available",
            };
            lines = lines.push(text(note).size(11).color(skin.subtle).boxed());
        }
    }
    if let Some(fs) = d.and_then(|d| d.fs.clone()) {
        lines = lines.push(text(fs).size(10).color(skin.subtle).boxed());
    }
    button(
        row![icon(drive_icon(state, mount), 40.0, skin), lines.width(Length::Fill)]
            .spacing(10)
            .align_y(iced::Alignment::Center),
    )
    .width(Length::Fixed(TILE_W))
    .padding([6.0, 8.0])
    .style(move |_t, status| button::Style {
        background: match status {
            button::Status::Hovered => Some(skin.hover.into()),
            button::Status::Pressed => Some(skin.pressed.into()),
            _ => None,
        },
        text_color: skin.text,
        border: iced::Border {
            color: match status {
                button::Status::Hovered | button::Status::Pressed => skin.accent,
                _ => Color::TRANSPARENT,
            },
            width: crate::theme::border_w(1.0),
            radius: 0.0.into(),
        },
        shadow: Default::default(),
        snap: true,
    })
    .on_press(Message::Navigate(mount.to_path_buf()))
    .boxed()
}

pub(crate) fn view(state: &Explorer, skin: skin::Skin, width: f32) -> Element<'_, Message> {
    let drives: Vec<(&Path, String)> = state
        .volumes
        .iter()
        .filter(|v| v.mount != Path::new("/"))
        .map(|v| (v.mount.as_path(), if v.name.is_empty() { v.mount.display().to_string() } else { v.name.clone() }))
        .collect();
    let per_row = (((width - 2.0 * PAD) + GAP) / (TILE_W + GAP)).floor().max(1.0) as usize;

    let mut grid = column![].spacing(GAP);
    for chunk in drives.chunks(per_row) {
        let mut r = row![].spacing(GAP);
        for (mount, fallback) in chunk {
            r = r.push(tile(state, mount, fallback, skin));
        }
        grid = grid.push(r.boxed());
    }
    let header = column![
        text(format!("Devices and drives ({})", drives.len())).size(14).color(skin.text),
        container(Space::new().height(Length::Fixed(1.0))).width(Length::Fill).style(bg(skin.sep)),
    ]
    .spacing(4);
    let body = column![header, grid].spacing(12).padding(PAD);
    container(scrollable(body).height(Length::Fill))
        .width(Length::Fixed(width.max(0.0)))
        .height(Length::Fill)
        .style(bg(skin.window_bg))
        .boxed()
}
