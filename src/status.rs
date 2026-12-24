//! Status bar: item counts and messages left, running operations in the
//! middle, view-mode selector right.

use iced::Widget as _;
use iced::widget::{button, container, row, text, Space};
use iced::{Color, Element, Length};

use crate::model::{self, Explorer, Message};
use crate::ui_common::{bg, skin, CHROME_BTN};

fn plural(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

/// "12 items    3 items selected    4.2 MB" plus the status message.
fn summary(state: &Explorer) -> String {
    let mut left = plural(state.entries.len(), "item");
    if !state.selected.is_empty() {
        let picked: Vec<_> = state.selected.iter().filter_map(|&i| state.entries.get(i)).collect();
        left += &format!("    {} selected", plural(picked.len(), "item"));
        // folder sizes are unknown here; show a total only for files
        if picked.iter().all(|e| !e.is_dir()) {
            let bytes: u64 = picked.iter().map(|e| e.size).sum();
            left += &format!("    {}", model::format_size(bytes));
        }
    }
    if !state.status.is_empty() {
        left += &format!("    {}", state.status);
    }
    left
}

/// "Copying 3 of 10 — name.ext (+1 more)", or None when idle.
fn progress(state: &Explorer) -> Option<(String, f32)> {
    let op = state.ops.first()?;
    let verb = match op.kind {
        crate::fs::OpKind::Copy => "Copying",
        crate::fs::OpKind::Move => "Moving",
        crate::fs::OpKind::Extract => "Extracting",
        crate::fs::OpKind::Compress => "Compressing",
        crate::fs::OpKind::Trash => "Deleting",
        crate::fs::OpKind::Delete => "Deleting",
        crate::fs::OpKind::Restore => "Restoring",
        crate::fs::OpKind::Link => "Linking",
    };
    let mut line = if op.total > 0 {
        format!("{verb} {} of {}", model::format_size(op.done), model::format_size(op.total))
    } else {
        format!("{verb}…")
    };
    if let Some(name) = op.current.as_ref().and_then(|p| p.file_name()) {
        line += &format!(" — {}", name.to_string_lossy());
    }
    if state.ops.len() > 1 {
        line += &format!(" (+{} more)", state.ops.len() - 1);
    }
    let frac = if op.total > 0 { (op.done as f32 / op.total as f32).clamp(0.0, 1.0) } else { 0.0 };
    Some((line, frac))
}

pub(crate) fn statusbar(state: &Explorer, skin: skin::Skin) -> Element<'_, Message> {
    let left = summary(state);

    let focused = state.focused;
    let view_btn = move |icon_name: &'static str, active: bool, msg: Message| {
        // icon = button / bar_button_multiplier; tight padding (nav_circle)
        let icon_sz = (CHROME_BTN / state.ribbon.bar_button_multiplier()).round().max(8.0);
        button(crate::icon::view(icon_name, icon_sz, &skin))
            .width(Length::Fixed(CHROME_BTN))
            .height(Length::Fixed(CHROME_BTN))
            .padding(((CHROME_BTN - icon_sz) / 2.0).max(0.0))
            .style(move |_t, status| {
                // unfocused window: the active button fades to gray;
                // hovering restores the live colors
                let live = focused || matches!(status, button::Status::Hovered);
                button::Style {
                background: if active {
                    Some(if live { skin.pressed } else { skin.sel_inactive }.into())
                } else {
                    match status {
                        button::Status::Hovered => Some(skin.hover.into()),
                        _ => None,
                    }
                },
                text_color: skin.text,
                border: iced::Border {
                    color: if active {
                        if live { skin.accent } else { skin.sel_inactive_border }
                    } else {
                        Color::TRANSPARENT
                    },
                    width: crate::theme::border_w(1.0),
                    radius: 2.0.into(),
                },
                shadow: Default::default(),
                snap: true,
                }
            })
            .on_press(msg)
    };

    let ops: Element<Message> = match progress(state) {
        Some((line, frac)) => row![
            text(line).size(state.fonts.statusbar).color(skin.subtle),
            iced::widget::progress_bar(0.0..=1.0, frac).length(Length::Fixed(120.0)).girth(Length::Fixed(8.0)),
            button(text("Cancel").size(state.fonts.statusbar))
                .padding([0.0, 6.0])
                .on_press(Message::CancelOperation),
        ]
        .spacing(8)
        .align_y(iced::Alignment::Center)
        .boxed(),
        // a running search can be stopped here (results found so far stay)
        None if state.search.as_ref().is_some_and(|s| !s.done) => row![
            text("Searching…").size(state.fonts.statusbar).color(skin.subtle),
            button(text("Stop").size(state.fonts.statusbar))
                .padding([0.0, 6.0])
                .on_press(Message::HaltSearch),
        ]
        .spacing(8)
        .align_y(iced::Alignment::Center)
        .boxed(),
        None => Space::new().boxed(),
    };

    container(
        row![
            text(left).size(state.fonts.statusbar).color(skin.subtle),
            Space::new().width(Length::Fill),
            ops,
            Space::new().width(Length::Fixed(12.0)),
            // a view button is active only when
            // the current step index is exactly its preset
            view_btn("view_details", state.view_index == state.view_cfg.presets.details, Message::SetView(state.view_cfg.presets.details)),
            view_btn("view_large", state.view_index == state.view_cfg.presets.large, Message::SetView(state.view_cfg.presets.large)),
        ]
        .spacing(2)
        .align_y(iced::Alignment::Center)
        .padding(iced::Padding { top: 0.0, right: 8.0, bottom: 0.0, left: 15.0 }),
    )
    .width(Length::Fill)
    .height(Length::Fixed(24.0))
    .style(bg(skin.status_bg))
    .boxed()
}

