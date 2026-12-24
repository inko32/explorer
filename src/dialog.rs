//! Drawing of the modal dialogs in `model::dialog` and the hover info
//! tip. A dialog sits on a dimmed full-window scrim that swallows
//! pointer input; Enter/Escape are handled by `model::keys`.

use iced::Widget as _;
use iced::widget::{button, column, container, mouse_area, row, text, text_input, Space};
use iced::{Alignment, Color, Element, Length};

use crate::fs::{ConflictPolicy, StatKind};
use crate::model::{format_date, format_size, Confirm, Dialog, DialogMsg, Explorer, Message};
use crate::model::props::{Props, PropsMsg, PropsTab};
use crate::ui_common::{bg, skin};

/// Item names listed in confirmation dialogs.
const PREVIEW_ITEMS: usize = 5;

pub(crate) fn layer(state: &Explorer, skin: skin::Skin) -> Option<Element<'_, Message>> {
    let d = state.dialog.as_ref()?;
    let body: Element<Message> = match d {
        Dialog::Confirm(c) => confirm(c, skin),
        Dialog::Conflict { names, dest_dir, cut, .. } => conflict(names, dest_dir, *cut, skin),
        Dialog::Properties(p) => properties(p, skin),
        Dialog::OpenWith(o) => open_with(o, skin),
    };
    let boxed = container(body).width(Length::Fixed(440.0)).padding(16).style(move |_t: &iced::Theme| container::Style {
        background: Some(skin.menu_bg.into()),
        border: iced::Border { color: skin.menu_border, width: 1.0, radius: 0.0.into() },
        ..Default::default()
    });
    let scrim = container(boxed)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(bg(Color { a: 0.35, ..Color::BLACK }));
    // modal: the scrim captures clicks outside the box (and does nothing)
    Some(mouse_area(scrim).on_press(Message::Noop).boxed())
}

fn msg(m: DialogMsg) -> Message {
    Message::Dialog(m)
}

fn title(s: &str, skin: skin::Skin) -> Element<'static, Message> {
    text(s.to_string()).size(15).color(skin.text).boxed()
}

fn btn(label: &str, m: Message) -> Element<'static, Message> {
    button(text(label.to_string()).size(12)).padding([4, 16]).on_press(m).boxed()
}

/// A flat check box drawn with glyphs (tri-state: None = mixed).
fn check(label: &str, v: Option<bool>, m: impl Fn(bool) -> Message + 'static, skin: skin::Skin) -> Element<'static, Message> {
    let glyph = match v {
        Some(true) => "☑",
        Some(false) => "☐",
        None => "▣",
    };
    button(text(format!("{glyph} {label}")).size(12).color(skin.text))
        .padding([2, 0])
        .style(|_t, _s| button::Style::default())
        .on_press(m(v != Some(true)))
        .boxed()
}

fn buttons(items: Vec<Element<'static, Message>>) -> Element<'static, Message> {
    let mut r = row![Space::new().width(Length::Fill)].spacing(8).align_y(Alignment::Center);
    for b in items {
        r = r.push(b);
    }
    r.boxed()
}

fn confirm(c: &Confirm, skin: skin::Skin) -> Element<'static, Message> {
    let mut list = column![].spacing(2);
    for p in c.paths().iter().take(PREVIEW_ITEMS) {
        list = list.push(text(p.display().to_string()).size(12).color(skin.subtle).boxed());
    }
    let more = c.paths().len().saturating_sub(PREVIEW_ITEMS);
    if more > 0 {
        list = list.push(text(format!("… and {more} more")).size(12).color(skin.subtle).boxed());
    }
    column![
        title(c.title(), skin),
        text(c.text()).size(12).color(skin.text),
        list,
        buttons(vec![btn("Delete", msg(DialogMsg::Accept)), btn("Cancel", msg(DialogMsg::Cancel))]),
    ]
    .spacing(12)
    .boxed()
}

fn conflict(names: &[String], dest: &std::path::Path, cut: bool, skin: skin::Skin) -> Element<'static, Message> {
    let what = match names {
        [one] => format!("\"{one}\" already exists"),
        many => format!("{} items already exist", many.len()),
    };
    let mut list = column![].spacing(2);
    for n in names.iter().take(PREVIEW_ITEMS) {
        list = list.push(text(n.clone()).size(12).color(skin.subtle).boxed());
    }
    column![
        title(if cut { "Move items" } else { "Copy items" }, skin),
        text(format!("{what} in {}.", dest.display())).size(12).color(skin.text),
        list,
        text("Folders with the same name are merged.").size(11).color(skin.subtle),
        buttons(vec![
            btn("Replace", msg(DialogMsg::Conflict(ConflictPolicy::Replace))),
            btn("Skip", msg(DialogMsg::Conflict(ConflictPolicy::Skip))),
            btn("Keep both", msg(DialogMsg::Conflict(ConflictPolicy::KeepBoth))),
            btn("Cancel", msg(DialogMsg::Cancel)),
        ]),
    ]
    .spacing(12)
    .boxed()
}

fn field(label: &str, value: String, skin: skin::Skin) -> Element<'static, Message> {
    row![
        text(label.to_string()).size(12).color(skin.subtle).width(Length::Fixed(110.0)),
        text(value).size(12).color(skin.text),
    ]
    .spacing(8)
    .boxed()
}

fn date(t: Option<i64>) -> String {
    t.map(format_date).unwrap_or_else(|| "—".into())
}

fn bytes(n: u64) -> String {
    format!("{} ({} bytes)", format_size(n), group_digits(n))
}

fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Also the body of the standalone properties window (`props_window`).
pub(crate) fn properties<'a>(p: &'a Props, skin: skin::Skin) -> Element<'a, Message> {
    let tab = |label: &str, t: PropsTab| {
        let active = p.tab == t;
        button(text(label.to_string()).size(12).color(if active { skin.text } else { skin.subtle }))
            .padding([4, 10])
            .on_press(msg(DialogMsg::Props(PropsMsg::Tab(t))))
    };
    let mut tabs = row![tab("General", PropsTab::General)].spacing(4);
    if p.single().is_some_and(|s| s.mode.is_some()) || p.items.iter().any(|(_, s)| s.as_ref().is_ok_and(|s| s.mode.is_some())) {
        tabs = tabs.push(tab("Permissions", PropsTab::Permissions).boxed());
    }
    let content = match p.tab {
        PropsTab::General => general(p, skin),
        PropsTab::Permissions => permissions(p, skin),
    };
    let apply = if p.dirty {
        button(text("Apply").size(12)).padding([4, 16]).on_press(msg(DialogMsg::Props(PropsMsg::Apply))).boxed()
    } else {
        button(text("Apply").size(12)).padding([4, 16]).boxed()
    };
    column![
        tabs,
        content,
        buttons(vec![btn("OK", msg(DialogMsg::Accept)), btn("Cancel", msg(DialogMsg::Cancel)), apply]),
    ]
    .spacing(12)
    .boxed()
}

// 'a: the Name text_input borrows p.name in this iced rev
fn general<'a>(p: &'a Props, skin: skin::Skin) -> Element<'a, Message> {
    let mut c = column![].spacing(6);
    if p.items.is_empty() {
        return c.push(text("Loading…").size(12).color(skin.subtle).boxed()).boxed();
    }
    if p.paths.len() == 1 {
        c = c.push(
            text_input("Name", &p.name)
                .size(12)
                .on_input(|s| msg(DialogMsg::Props(PropsMsg::Name(s))))
                .on_submit(msg(DialogMsg::Accept))
                .boxed(),
        );
    } else {
        c = c.push(text(p.count_label()).size(13).color(skin.text).boxed());
    }
    let loc = p.paths.first().and_then(|x| x.parent()).map(|x| x.display().to_string()).unwrap_or_default();
    match p.single() {
        Some(s) => {
            let kind = match s.kind {
                StatKind::Dir => "Folder",
                StatKind::Link => "Shortcut (symbolic link)",
                StatKind::File => "File",
                StatKind::Other => "Special file",
            };
            c = c.push(field("Type:", kind.into(), skin));
            if let Some(app) = &p.opens_with {
                c = c.push(field("Opens with:", app.clone(), skin));
            }
            c = c.push(field("Location:", loc, skin));
            if let Some(t) = &s.link_target {
                let mut v = t.display().to_string();
                if s.link_broken {
                    v.push_str("  (target missing)");
                }
                c = c.push(field("Target:", v, skin));
            }
        }
        None => c = c.push(field("Location:", loc, skin)),
    }
    // sizes: the recursive count (folders, multi-selection) or the stat
    let (size, files, dirs) = match (&p.totals, p.single()) {
        (Some(t), _) => (Some(t.bytes), Some(t.files), Some(t.dirs)),
        (None, Some(s)) if s.kind != StatKind::Dir => (Some(s.size), None, None),
        _ => (None, None, None),
    };
    let counting = if p.totals_done { "" } else { "  (counting…)" };
    c = c.push(field("Size:", size.map(|n| format!("{}{counting}", bytes(n))).unwrap_or_else(|| "Calculating…".into()), skin));
    if let Some(s) = p.single().and_then(|s| s.size_on_disk) {
        c = c.push(field("Size on disk:", bytes(s), skin));
    }
    if let (Some(f), Some(d)) = (files, dirs)
        && p.items.iter().any(|(_, s)| s.as_ref().is_ok_and(|s| s.kind == StatKind::Dir))
    {
        c = c.push(field("Contains:", format!("{f} files, {d} folders"), skin));
    }
    if let Some(s) = p.single() {
        c = c.push(field("Created:", date(s.created), skin));
        c = c.push(field("Modified:", date(s.modified), skin));
        c = c.push(field("Accessed:", date(s.accessed), skin));
        if let (Some(u), Some(g)) = (s.uid, s.gid) {
            c = c.push(field("Owner:", format!("uid {u}, gid {g}"), skin));
        }
    }
    c = c.push(
        row![
            text("Attributes:").size(12).color(skin.subtle).width(Length::Fixed(110.0)),
            check("Read-only", p.readonly, |v| msg(DialogMsg::Props(PropsMsg::Readonly(v))), skin),
            check("Hidden", p.hidden, |v| msg(DialogMsg::Props(PropsMsg::Hidden(v))), skin),
        ]
        .spacing(12)
        .boxed(),
    );
    if p.is_volume
        && let Some((free, total)) = p.space
    {
        let used = total.saturating_sub(free);
        let frac = if total > 0 { used as f32 / total as f32 } else { 0.0 };
        c = c.push(field("Used space:", bytes(used), skin));
        c = c.push(field("Free space:", bytes(free), skin));
        c = c.push(field("Capacity:", bytes(total), skin));
        c = c.push(usage_bar(frac, skin));
    } else if let Some((free, _)) = p.space {
        c = c.push(field("Free on volume:", format_size(free), skin));
    }
    c.boxed()
}

/// Horizontal used/free bar (the drive "pie").
fn usage_bar(frac: f32, skin: skin::Skin) -> Element<'static, Message> {
    let used = (frac.clamp(0.0, 1.0) * 1000.0) as u16;
    row![
        container(Space::new().height(Length::Fixed(14.0))).width(Length::FillPortion(used.max(1))).style(bg(skin.accent)),
        container(Space::new().height(Length::Fixed(14.0)))
            .width(Length::FillPortion((1000 - used).max(1)))
            .style(bg(skin.sep)),
    ]
    .boxed()
}

fn permissions(p: &Props, skin: skin::Skin) -> Element<'static, Message> {
    let Some(mode) = p.mode else {
        return text("The items have different permissions.").size(12).color(skin.subtle).boxed();
    };
    let bit = |b: u32| Some(mode & b != 0);
    let line = |who: &str, r: u32, w: u32, x: u32| -> Element<'static, Message> {
        row![
            text(who.to_string()).size(12).color(skin.subtle).width(Length::Fixed(80.0)),
            check("Read", bit(r), move |_| msg(DialogMsg::Props(PropsMsg::ModeBit(r))), skin),
            check("Write", bit(w), move |_| msg(DialogMsg::Props(PropsMsg::ModeBit(w))), skin),
            check("Execute", bit(x), move |_| msg(DialogMsg::Props(PropsMsg::ModeBit(x))), skin),
        ]
        .spacing(12)
        .boxed()
    };
    column![
        line("Owner", 0o400, 0o200, 0o100),
        line("Group", 0o040, 0o020, 0o010),
        line("Others", 0o004, 0o002, 0o001),
        text(format!("Mode: {mode:04o}")).size(11).color(skin.subtle),
    ]
    .spacing(8)
    .boxed()
}

fn open_with(o: &crate::model::dialog::OpenWith, skin: skin::Skin) -> Element<'static, Message> {
    let mut c = column![title("Open with", skin)].spacing(8);
    match &o.apps {
        None => c = c.push(text("Loading applications…").size(12).color(skin.subtle).boxed()),
        Some(apps) if apps.is_empty() => {
            c = c.push(text("No application is registered for this file type.").size(12).color(skin.subtle).boxed())
        }
        Some(apps) => {
            let mut list = column![].spacing(1);
            for (i, a) in apps.iter().enumerate() {
                let sel = o.selected == Some(i);
                let label = if a.is_default { format!("{}  (default)", a.name) } else { a.name.clone() };
                list = list.push(
                    button(text(label).size(12).color(skin.text))
                        .width(Length::Fill)
                        .padding([4, 8])
                        .style(move |_t, _s| button::Style {
                            background: sel.then(|| skin.sel.into()),
                            ..Default::default()
                        })
                        .on_press(msg(DialogMsg::AppPick(i)))
                        .boxed(),
                );
            }
            c = c.push(iced::widget::scrollable(list).height(Length::Fixed(240.0)).boxed());
            c = c.push(check(
                "Always use this app for this file type",
                Some(o.make_default),
                |v| msg(DialogMsg::AppDefault(v)),
                skin,
            ));
        }
    }
    c.push(buttons(vec![btn("Open", msg(DialogMsg::Accept)), btn("Cancel", msg(DialogMsg::Cancel))])).boxed()
}

/// The hover info tip near the pointer.
pub(crate) fn infotip(state: &Explorer, skin: skin::Skin) -> Option<Element<'_, Message>> {
    let lines = state.tip_lines()?;
    let at = state.tip.as_ref()?.at;
    let mut c = column![].spacing(1);
    for (i, l) in lines.into_iter().enumerate() {
        // the first line is the name, shown only when it is long
        if i == 0 && l.chars().count() < 40 {
            continue;
        }
        c = c.push(text(l).size(12).color(skin.text).boxed());
    }
    let tip = container(c).padding([4, 8]).style(move |_t: &iced::Theme| container::Style {
        background: Some(skin.menu_bg.into()),
        border: iced::Border { color: skin.menu_border, width: 1.0, radius: 0.0.into() },
        ..Default::default()
    });
    // keep the box inside the window: flip left/up near the edges
    let (w, h) = (state.win_w, state.win_h);
    let x = if at.x + 16.0 + 400.0 > w { (at.x - 410.0).max(0.0) } else { at.x + 16.0 };
    let y = if at.y + 20.0 + 120.0 > h { (at.y - 130.0).max(0.0) } else { at.y + 20.0 };
    Some(
        container(tip)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(iced::Padding { top: y, left: x, ..Default::default() })
            .boxed(),
    )
}
