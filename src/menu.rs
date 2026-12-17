//! Context menus. ONE YAML file
//! (`assets/menu.yaml`; user override ~/.config/explorer/menu.yaml)
//! defines the menus (selection / background / archive / nav), the
//! file-type groups, the open backend and the Windows-style layout.
//!
//! This module owns: loading + validation (`MenuCfg::load`), file-type
//! detection (`groups_for`), menu construction (`build_*`), the open
//! backend + YAML-defined commands (`open_files` / `run_custom`) and the
//! reusable renderer (`view` + the `OnRightFree` background wrapper).

use std::path::{Path, PathBuf};

use iced::Widget as _;
use iced::advanced::widget::{Operation, Tree, Widget, tree};
use iced::advanced::{Layout, Shell, layout, overlay, renderer};
use iced::{Color, Element, Length, Point, Rectangle, Size, Vector, mouse};
use serde::Deserialize;

use crate::model::Message;
use crate::ui_common::skin;

// ---------------------------------------------------------------------------
// configuration (assets/menu.yaml)

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MenuCfg {
    pub settings: SettingsCfg,
    pub open: OpenCfg,
    pub layout: LayoutCfg,
    /// Built-in command defaults (label/shortcut/icon) by command id.
    pub commands: std::collections::BTreeMap<String, CmdDefaults>,
    pub menus: MenusCfg,
    /// File-type groups (a Vec: config order is merge order).
    pub file_types: Vec<TypeGroup>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct SettingsCfg {
    /// `extension` | `magic` (magic is reserved: falls back to extension
    /// with a startup warning — no content-inspection dependency).
    pub file_detection: String,
    /// `kde` | `yaml`.
    pub open_backend: String,
    /// Group for extensionless files ("" = none).
    pub extensionless_group: String,
    /// Compound extensions (".tar.gz") matched before the final one.
    pub compound_extensions: Vec<String>,
    /// menu.yaml `menu_click_through` (1/0/true/false): a click that
    /// dismisses an open menu also activates the item beneath it
    /// (Windows behavior) instead of being swallowed by the modal shield.
    pub menu_click_through: ClickThrough,
}

/// A bool that menu.yaml may spell as `1`/`0` or `true`/`false`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClickThrough(pub bool);

impl<'de> Deserialize<'de> for ClickThrough {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Flag(bool),
            Num(i64),
        }
        match Repr::deserialize(d)? {
            Repr::Flag(b) => Ok(ClickThrough(b)),
            Repr::Num(n) => Ok(ClickThrough(n != 0)),
        }
    }
}

impl Default for SettingsCfg {
    fn default() -> Self {
        Self {
            file_detection: "extension".into(),
            open_backend: "kde".into(),
            extensionless_group: String::new(),
            compound_extensions: Vec::new(),
            menu_click_through: ClickThrough(true),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct OpenCfg {
    pub kde: KdeCfg,
    /// yaml backend: ".png" -> argv; the paths are appended.
    pub handlers: std::collections::BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct KdeCfg {
    /// Tried in order; the first one that launches wins.
    pub commands: Vec<String>,
}

impl Default for KdeCfg {
    fn default() -> Self {
        Self {
            commands: vec!["kde-open".into(), "xdg-open".into()],
        }
    }
}


/// Windows-style menu metrics.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default)]
pub struct LayoutCfg {
    pub min_width: f32,
    pub item_height: f32,
    pub gutter: f32,
    pub icon_size: f32,
    pub separator_height: f32,
    pub pad_h: f32,
    pub font_size: f32,
    pub corner_radius: f32,
    /// Render the menu as an independent overlay layer (experimental;
    /// default false = in-window rendering with a modal shield).
    pub popup: bool,
}

impl Default for LayoutCfg {
    fn default() -> Self {
        Self {
            min_width: 220.0,
            item_height: 24.0,
            gutter: 28.0,
            icon_size: 16.0,
            separator_height: 9.0,
            pad_h: 6.0,
            font_size: 12.0,
            corner_radius: 0.0,
            popup: false,
        }
    }
}

/// Defaults for a built-in command id (`commands:` section).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct CmdDefaults {
    pub label: Option<String>,
    pub shortcut: Option<String>,
    pub icon: Option<String>,
}

/// One menu item as written in the yaml.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ItemSpec {
    pub command: String,
    pub separator: bool,
    pub label: Option<String>,
    pub shortcut: Option<String>,
    pub icon: Option<String>,
    /// Bold = the default action (Windows menus bold it).
    pub bold: bool,
    /// What the command supports (default: both). An item that cannot
    /// operate on the whole selection is hidden.
    pub files: Option<bool>,
    pub dirs: Option<bool>,
    /// Single-object commands (rename) hide for multi-selections.
    pub single: bool,
    /// File-type group merge: insert after this command
    /// (default: before `properties`).
    pub after: Option<String>,
    /// YAML-defined command: argv; the selected paths are appended
    /// (no shell).
    pub run: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MenusCfg {
    pub general: Vec<ItemSpec>,
    pub background: Vec<ItemSpec>,
    pub archive: Vec<ItemSpec>,
    pub nav: Vec<ItemSpec>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TypeGroup {
    pub name: String,
    pub extensions: Vec<String>,
    pub items: Vec<ItemSpec>,
}

/// Built-in command ids the model dispatches (validation warns on
/// anything else without a `run:` argv).
pub const BUILTIN: &[&str] = &[
    "open", "cut", "copy", "paste", "delete", "rename", "properties",
    "open_with", "print", "preview", "new_folder", "select_all", "refresh",
    "open_new_window", "extract_here",
];

impl MenuCfg {
    /// Load + validate: ~/.config/explorer/menu.yaml overrides the
    /// embedded copy; a broken file falls back to the defaults. Problems
    /// are reported on stderr and the offending entries are skipped.
    pub fn load() -> Self {
        let mut cfg: MenuCfg = crate::config::load("menu.yaml", include_str!("../assets/menu.yaml"));
        cfg.validate();
        cfg
    }

    /// Validation: unknown commands (dropped unless they carry a
    /// `run:` argv), duplicate extensions (first group wins), reserved
    /// detection modes. Warnings go to stderr.
    fn validate(&mut self) {
        if self.settings.file_detection == "magic" {
            eprintln!("menu.yaml: file_detection=magic is reserved; using extension");
            self.settings.file_detection = "extension".into();
        }
        if self.settings.file_detection != "extension" {
            eprintln!(
                "menu.yaml: unknown file_detection {:?}; using extension",
                self.settings.file_detection
            );
            self.settings.file_detection = "extension".into();
        }
        if self.settings.open_backend != "kde" && self.settings.open_backend != "yaml" {
            eprintln!(
                "menu.yaml: unknown open_backend {:?}; using kde",
                self.settings.open_backend
            );
            self.settings.open_backend = "kde".into();
        }
        let check = |items: &mut Vec<ItemSpec>, menu: &str| {
            items.retain(|i| {
                let bad = !i.separator
                    && !BUILTIN.contains(&i.command.as_str())
                    && i.run.is_none();
                if bad {
                    eprintln!("menu.yaml: {menu}: unknown command {:?} (dropped)", i.command);
                }
                !bad
            });
        };
        check(&mut self.menus.general, "general");
        check(&mut self.menus.background, "background");
        check(&mut self.menus.archive, "archive");
        check(&mut self.menus.nav, "nav");
        let mut seen: std::collections::HashMap<String, String> = Default::default();
        for g in &mut self.file_types {
            g.extensions.retain(|e| {
                let e = e.to_lowercase();
                if let Some(first) = seen.get(&e) {
                    eprintln!(
                        "menu.yaml: extension {e:?} claimed by both {first:?} and {:?} — {first:?} wins",
                        g.name
                    );
                    false
                } else {
                    seen.insert(e, g.name.clone());
                    true
                }
            });
            check(&mut g.items, &g.name);
        }
    }

    fn group(&self, name: &str) -> Option<&TypeGroup> {
        self.file_types.iter().find(|g| g.name == name)
    }
}

// ---------------------------------------------------------------------------
// file-type detection

/// Extension of `path` for detection: compound extensions first, then
/// the final extension, lowercased. No file contents are read.
fn detect_ext(cfg: &MenuCfg, path: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    for c in &cfg.settings.compound_extensions {
        if name.ends_with(&c.to_lowercase()) {
            return Some(c.to_lowercase());
        }
    }
    path.extension().map(|e| e.to_string_lossy().to_lowercase())
        .map(|e| format!(".{e}"))
}

/// Applicable file-type groups for a selection of FILES
/// (directories have no type), each group at most once, in config order.
pub fn groups_for(cfg: &MenuCfg, paths: &[PathBuf]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in paths {
        let group = match detect_ext(cfg, p) {
            Some(ext) => cfg
                .file_types
                .iter()
                .find(|g| g.extensions.iter().any(|e| e.to_lowercase() == ext))
                .map(|g| g.name.clone()),
            // extensionless files use the configured fallback
            // category; unknown extensions stay generic
            None => cfg
                .group(&cfg.settings.extensionless_group)
                .map(|g| g.name.clone()),
        };
        // a group is not duplicated because several selected
        // files belong to it
        if let Some(g) = group
            && !out.contains(&g)
        {
            out.push(g);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// menu building

/// A resolved menu entry (what the renderer draws).
#[derive(Clone, Debug)]
pub enum Entry {
    Sep,
    Item(Item),
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: String,
    pub label: String,
    pub shortcut: String,
    pub icon: Option<String>,
    pub enabled: bool,
    pub bold: bool,
    /// YAML-defined command argv (the selected paths are appended).
    pub run: Option<Vec<String>>,

    files: bool,
    dirs: bool,
    single: bool,
}

impl Item {
    /// A plain enabled command item (no applicability filtering) —
    /// used for menus built in code rather than from menu.yaml
    /// (the drag drop-behavior menu).
    pub fn plain(id: &str, label: String) -> Self {
        Self {
            id: id.into(),
            label,
            shortcut: String::new(),
            icon: None,
            enabled: true,
            bold: false,
            run: None,
            files: true,
            dirs: true,
            single: false,
        }
    }

    /// A plain disabled item (a placeholder entry — the Details column
    /// filter menu uses it until filtering lands).
    pub fn disabled(id: &str, label: String) -> Self {
        let mut item = Self::plain(id, label);
        item.enabled = false;
        item
    }

    /// Applicability against the whole selection.
    fn applies(&self, has_files: bool, has_dirs: bool, n: usize) -> bool {
        (self.files || !has_files)
            && (self.dirs || !has_dirs)
            && (!self.single || n <= 1)
    }
}

/// The open menu (model state): resolved entries + position.
#[derive(Clone, Debug)]
pub struct Open {
    pub entries: Vec<Entry>,
    pub x: f32,
    pub y: f32,
    pub hover: Option<usize>,
    /// Nav-pane menu target (the row's path).
    pub nav_target: Option<PathBuf>,
    /// Address-bar dropdown marker (history / subfolders / selector):
    /// picks index straight into `paths`, bypassing the yaml command
    /// dispatch below.
    pub bar: Option<BarMenu>,
    /// Scrollbar-strip menu: the strip's scroll-request callback and
    /// its precomputed targets (`sb_*` item ids dispatch through this).
    pub scroll: Option<ScrollMenu>,
}

/// Scrollbar-strip menu context: which scroller the menu drives (the
/// strip's own `on_scroll` callback) and the target offsets the strip
/// precomputed at right-press time (it owns the track geometry).
#[derive(Clone, Debug)]
pub struct ScrollMenu {
    pub on_scroll: fn(f32) -> Message,
    pub targets: crate::scrollbar::MenuTargets,
}

/// An address-bar dropdown: which one is open,
/// the folder whose children are listed (Subdirs) and the entry paths
/// (parallel to `Open.entries`).
#[derive(Clone, Debug)]
pub struct BarMenu {
    pub kind: BarMenuKind,
    pub prefix: PathBuf,
    pub paths: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarMenuKind {
    /// Back/forward history (the back_list chevron).
    History,
    /// Subfolders of a breadcrumb segment.
    Subdirs,
    /// Location selector (the address bar right-list).
    Selector,
}

fn resolve(cfg: &MenuCfg, spec: &ItemSpec) -> Entry {
    if spec.separator {
        return Entry::Sep;
    }
    let d = cfg.commands.get(&spec.command).cloned().unwrap_or_default();
    Entry::Item(Item {
        id: spec.command.clone(),
        label: spec
            .label
            .clone()
            .or(d.label)
            .unwrap_or_else(|| spec.command.clone()),
        shortcut: spec.shortcut.clone().or(d.shortcut).unwrap_or_default(),
        icon: spec.icon.clone().or(d.icon),
        enabled: true,
        bold: spec.bold,
        run: spec.run.clone(),
        files: spec.files.unwrap_or(true),
        dirs: spec.dirs.unwrap_or(true),
        single: spec.single,
    })
}

/// Drop leading/trailing and duplicate separators.
fn cleanup(entries: &mut Vec<Entry>) {
    entries.dedup_by(|b, a| matches!(a, Entry::Sep) && matches!(b, Entry::Sep));
    while matches!(entries.first(), Some(Entry::Sep)) {
        entries.remove(0);
    }
    while matches!(entries.last(), Some(Entry::Sep)) {
        entries.pop();
    }
}

/// Selection menu: the `general` baseline + applicable file-type
/// group items (deduped by command, inserted after their `after:`
/// command, default before `properties`), filtered against the whole
/// Selection.
pub fn build_selection(
    cfg: &MenuCfg,
    n: usize,
    has_files: bool,
    has_dirs: bool,
    groups: &[String],
) -> Vec<Entry> {
    let mut entries: Vec<Entry> =
        cfg.menus.general.iter().map(|s| resolve(cfg, s)).collect();
    for name in groups {
        let Some(g) = cfg.group(name) else { continue };
        for spec in &g.items {
            if spec.separator {
                continue;
            }
            if entries.iter().any(|e| matches!(e, Entry::Item(i) if i.id == spec.command)) {
                continue; // no duplicates
            }
            let item = resolve(cfg, spec);
            let pos = spec
                .after
                .as_ref()
                .and_then(|a| entries.iter().position(|e| matches!(e, Entry::Item(i) if &i.id == a)))
                .map(|p| p + 1)
                .or_else(|| {
                    entries.iter().position(|e| matches!(e, Entry::Item(i) if i.id == "properties"))
                })
                .unwrap_or(entries.len());
            entries.insert(pos, item);
        }
    }
    entries.retain(|e| matches!(e, Entry::Sep) || matches!(e, Entry::Item(i) if i.applies(has_files, has_dirs, n)));
    cleanup(&mut entries);
    entries
}

/// Right-click on empty folder space. `can_paste` enables Paste.
pub fn build_background(cfg: &MenuCfg, can_paste: bool) -> Vec<Entry> {
    let mut entries: Vec<Entry> =
        cfg.menus.background.iter().map(|s| resolve(cfg, s)).collect();
    for e in &mut entries {
        if let Entry::Item(i) = e
            && i.id == "paste"
        {
            i.enabled = can_paste;
        }
    }
    cleanup(&mut entries);
    entries
}

/// Right-click inside an archive (selection or background): the archive
/// is read-only, the menu is the configured `archive` one.
pub fn build_archive(cfg: &MenuCfg, n: usize, has_files: bool, has_dirs: bool) -> Vec<Entry> {
    let mut entries: Vec<Entry> =
        cfg.menus.archive.iter().map(|s| resolve(cfg, s)).collect();
    entries.retain(|e| matches!(e, Entry::Sep) || matches!(e, Entry::Item(i) if i.applies(has_files, has_dirs, n)));
    cleanup(&mut entries);
    entries
}

/// Right-click a navigation pane element.
/// The navigation pane menu; `pinned` selects which of pin / unpin shows.
pub fn build_nav(cfg: &MenuCfg, pinned: bool) -> Vec<Entry> {
    let hidden = if pinned { "pin" } else { "unpin" };
    let mut entries: Vec<Entry> = cfg
        .menus
        .nav
        .iter()
        .map(|s| resolve(cfg, s))
        .filter(|e| !matches!(e, Entry::Item(i) if i.id == hidden))
        .collect();
    cleanup(&mut entries);
    entries
}

// ---------------------------------------------------------------------------
// opening + YAML-defined commands (no shell, paths as argv)

/// Spawn `argv` with `paths` appended as individual arguments.
pub fn run_custom(argv: &[String], paths: &[PathBuf]) -> Result<(), String> {
    let Some((prog, args)) = argv.split_first() else {
        return Err("empty run command".into());
    };
    std::process::Command::new(prog)
        .args(args)
        .args(paths)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("{prog}: {e}"))
}

/// Open dispatch: kde backend (first configured opener that launches,
/// all paths in one call) or the yaml handlers (per extension, paths
/// grouped per handler — per-handler batches).
pub fn open_files(cfg: &MenuCfg, paths: &[PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Err("nothing to open".into());
    }
    if cfg.settings.open_backend == "yaml" {
        // resolve a handler per file; group paths sharing one argv
        let mut batches: Vec<(&Vec<String>, Vec<PathBuf>)> = Vec::new();
        for p in paths {
            let ext = detect_ext(cfg, p).unwrap_or_default();
            let Some(argv) = cfg.open.handlers.get(&ext) else {
                return Err(format!(
                    "no open handler for {ext:?} ({}); configure open.handlers",
                    p.display()
                ));
            };
            match batches.iter_mut().find(|(a, _)| *a == argv) {
                Some((_, ps)) => ps.push(p.clone()),
                None => batches.push((argv, vec![p.clone()])),
            }
        }
        for (argv, ps) in batches {
            run_custom(argv, &ps)?;
        }
        return Ok(());
    }
    // kde backend: desktop MIME associations; first available command
    let mut last_err = String::new();
    for cmd in &cfg.open.kde.commands {
        match std::process::Command::new(cmd)
            .args(paths)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(_) => return Ok(()),
            Err(e) => last_err = format!("{cmd}: {e}"),
        }
    }
    Err(format!(
        "no opener available ({})",
        if last_err.is_empty() { "open.kde.commands is empty".into() } else { last_err }
    ))
}

// ---------------------------------------------------------------------------
// renderer (reusable: every menu kind draws through view())

/// Windows-style context menu. Reusable: pure view of the resolved
/// entries; the caller positions it (ui.rs floats it at the anchor).
fn shared_metrics(l: &LayoutCfg) -> iced_ribbon::menu::Metrics {
    let border = crate::theme::border_w(1.0);
    iced_ribbon::menu::Metrics {
        min_width: l.min_width,
        item_height: l.item_height,
        gutter: l.gutter,
        icon_size: l.icon_size,
        separator_height: l.separator_height,
        pad_h: l.pad_h,
        font_size: l.font_size,
        corner_radius: l.corner_radius,
        border_width: border,
        vertical_padding: border,
        shortcut_gap: l.gutter,
        submenu_arrow_width: 16.0,
        icon_rule: false,
    }
}

fn shared_theme(skin: skin::Skin) -> iced_ribbon::menu::MenuTheme {
    iced_ribbon::menu::MenuTheme {
        background: skin.menu_bg,
        border: skin.menu_border,
        text: skin.text,
        text_disabled: skin.disabled,
        shortcut: skin.subtle,
        hover: skin.hover,
        hover_border: Some(skin.nav_hover_border),
        separator: skin.menu_section_border,
        checked: skin.accent,
        shadow: Color { a: 0.25, ..skin.text },
        border_width: crate::theme::border_w(1.0),
    }
}

fn shared_entries(entries: &[Entry]) -> Vec<iced_ribbon::menu::Entry> {
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| match entry {
            Entry::Sep => iced_ribbon::menu::Entry::Separator,
            Entry::Item(item) => {
                let mut shared = iced_ribbon::menu::Item::new(index as u32, item.label.clone());
                shared.shortcut = item.shortcut.clone();
                shared.image = item
                    .icon
                    .as_ref()
                    .map(|name| iced_ribbon::UiImage::Named(name.clone()));
                shared.enabled = item.enabled;
                shared.bold = item.bold;
                iced_ribbon::menu::Entry::Item(shared)
            }
        })
        .collect()
}

fn menu_event(event: iced_ribbon::menu::Event) -> Option<Message> {
    use iced_ribbon::menu::Event;
    use iced_ribbon::widget::Target;
    match event {
        Event::Hover(Some(Target::MenuItem(index))) => Some(Message::MenuHover(Some(index as usize))),
        Event::Hover(_) => Some(Message::MenuHover(None)),
        Event::Activate(Target::MenuItem(index)) => Some(Message::MenuPick(index as usize)),
        Event::Activate(_) => None,
        Event::Close => Some(Message::CloseMenu),
    }
}

fn menu_scene(
    open: &Open,
    cfg: &MenuCfg,
    skin: skin::Skin,
    measure: &dyn Fn(&str, f32, bool) -> f32,
) -> iced_ribbon::widget::scene::Scene {
    let entries = shared_entries(&open.entries);
    let hover = open
        .hover
        .map(|index| iced_ribbon::widget::Target::MenuItem(index as u32));
    iced_ribbon::menu::scene(
        &entries,
        &[],
        hover.as_ref(),
        &shared_metrics(&cfg.layout),
        &shared_theme(skin),
        measure,
    )
}

/// The entry index under a menu-local `y`, using the shared row geometry.
pub(crate) fn hover_at(entries: &[Entry], y: f32, l: &LayoutCfg) -> Option<usize> {
    iced_ribbon::menu::hover_at_by(entries, y, &shared_metrics(l), |entry| {
        matches!(entry, Entry::Item(_))
    })
}

/// Right-click wrapper for the folder-view background: children first
/// (items capture their own right-click); an uncaptured right press
/// over the area publishes `on_free` (the background menu).
pub fn on_right_free<'a>(
    content: Element<'a, Message>,
    on_free: Message,
) -> Element<'a, Message> {
    struct OnRightFree<'a> {
        content: Element<'a, Message>,
        on_free: Message,
    }

    impl iced::advanced::widget::Meta for OnRightFree<'_> {}

    impl<'a> Widget<Message, iced::Theme, iced::Renderer> for OnRightFree<'a> {
        fn size(&self) -> Size<Length> {
            self.content.size()
        }
        fn tag(&self) -> tree::Tag {
            self.content.tag()
        }
        fn state(&self) -> tree::State {
            self.content.state()
        }
        fn diff(&mut self, tree: &mut Tree) {
            self.content.diff(tree);
        }
        fn layout(
            &mut self,
            tree: &mut Tree,
            renderer: &iced::Renderer,
            limits: &layout::Limits,
        ) {
            self.content.layout(tree, renderer, limits)
        }
        fn draw(
            &self,
            tree: &Tree,
            renderer: &mut iced::Renderer,
            theme: &iced::Theme,
            style: &renderer::Style,
            layout: Layout,
            cursor: mouse::Cursor,
            viewport: &Rectangle,
        ) {
            self.content
                
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
        }
        fn operate(
            &mut self,
            tree: &mut Tree,
            layout: Layout,
            viewport: &Rectangle,
            renderer: &iced::Renderer,
            operation: &mut dyn Operation,
        ) {
            self.content
                
                .operate(tree, layout, viewport, renderer, operation);
        }
        fn update(
            &mut self,
            tree: &mut Tree,
            event: &iced::Event,
            layout: Layout,
            cursor: mouse::Cursor,
            renderer: &iced::Renderer,
            shell: &mut Shell<'_, Message>,
            viewport: &Rectangle,
        ) {
            self.content.update(
                tree, event, layout, cursor, renderer, shell, viewport,
            );
            if matches!(
                event,
                iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right))
            ) && !shell.is_event_captured()
                && let Some(p) = cursor.position_over(layout.bounds())
            {
                // CursorAt first (FIFO bus): the background menu
                // anchors at Explorer::cursor, which idle cursor moves
                // no longer refresh (main.rs drops them)
                shell.publish(Message::CursorAt(p));
                shell.publish(self.on_free.clone());
                shell.capture_event();
            }
        }
        fn mouse_interaction(
            &self,
            tree: &Tree,
            layout: Layout,
            cursor: mouse::Cursor,
            viewport: &Rectangle,
            renderer: &iced::Renderer,
        ) -> mouse::Interaction {
            self.content
                
                .mouse_interaction(tree, layout, cursor, viewport, renderer)
        }
        fn overlay<'b>(
            &'b mut self,
            tree: &'b mut Tree,
            layout: Layout,
            renderer: &iced::Renderer,
            viewport: &Rectangle,
            translation: Vector,
            window: Size,
        ) -> Vec<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
            self.content
                
                .overlay(tree, layout, renderer, viewport, translation, window)
        }
    }

    OnRightFree { content, on_free }.boxed()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> MenuCfg {
        // the shipped yaml must be valid and match the defaults contract
        serde_yaml::from_str(include_str!("../assets/menu.yaml")).unwrap()
    }

    fn ids(entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .filter_map(|e| match e {
                Entry::Item(i) => Some(i.id.clone()),
                Entry::Sep => None,
            })
            .collect()
    }

    #[test]
    fn hover_hit_test_matches_row_geometry() {
        let c = cfg();
        let l = &c.layout;
        let item = || Entry::Item(Item::plain("x", "x".into()));
        let entries = vec![item(), Entry::Sep, item()];
        let b = crate::theme::border_w(1.0);
        let h = l.item_height;
        let s = l.separator_height;
        // on the border / over a separator / below the last row: nothing
        assert_eq!(hover_at(&entries, b - 0.5, l), None);
        assert_eq!(hover_at(&entries, b + h + s / 2.0, l), None);
        assert_eq!(hover_at(&entries, b + 2.0 * h + s + 1.0, l), None);
        // the first and last rows resolve in both directions — the
        // hit-test is order-independent, unlike enter/exit pairs
        assert_eq!(hover_at(&entries, b + 0.5, l), Some(0));
        assert_eq!(hover_at(&entries, b + h - 0.5, l), Some(0));
        assert_eq!(hover_at(&entries, b + h + s + 0.5, l), Some(2));
        assert_eq!(hover_at(&entries, b + 2.0 * h + s - 0.5, l), Some(2));
    }

    fn resolve_all(c: &MenuCfg, specs: &[ItemSpec]) -> Vec<Entry> {
        specs.iter().map(|s| resolve(c, s)).collect()
    }

    #[test]
    fn shipped_yaml_loads_and_validates() {
        let mut c = cfg();
        c.validate();
        let m = resolve_all(&c, &c.menus.general);
        assert!(ids(&m).contains(&"open".to_string()));
    }

    #[test]
    fn selection_menu_baseline() {
        let c = cfg();
        let m = build_selection(&c, 1, true, false, &[]);
        let ids = ids(&m);
        // baseline order preserved, open is the bold default action
        assert_eq!(ids.first().map(String::as_str), Some("open"));
        assert!(ids.contains(&"rename".to_string()) && ids.contains(&"properties".to_string()));
        assert!(!matches!(m.first(), Some(Entry::Sep)));
        assert!(!matches!(m.last(), Some(Entry::Sep)));
        match &m[0] {
            Entry::Item(i) => assert!(i.bold),
            _ => panic!(),
        }
    }

    #[test]
    fn group_items_merge_without_duplicates() {
        // imagefiles adds Preview/Print after Open (chained via
        // `after:`); selecting two images must not duplicate anything
        let c = cfg();
        let groups = groups_for(&c, &[PathBuf::from("/a/one.PNG"), PathBuf::from("/b/two.jpg")]);
        assert_eq!(groups, ["imagefiles"]);
        let m = build_selection(&c, 2, true, false, &groups);
        let ids = ids(&m);
        assert_eq!(ids.iter().filter(|&i| i == "print").count(), 1);
        assert_eq!(
            ids.iter().take(3).map(String::as_str).collect::<Vec<_>>(),
            ["open", "preview", "print"]
        );
        // rename is single-only: hidden for a multi-selection
        assert!(!ids.contains(&"rename".to_string()));
    }

    #[test]
    fn applicability_filters_dirs_and_multi() {
        let c = cfg();
        // open_with is files-only: hidden for a pure folder selection
        let m = build_selection(&c, 1, false, true, &[]);
        assert!(!ids(&m).contains(&"open_with".to_string()));
        let m = build_selection(&c, 1, true, true, &[]);
        // mixed: cannot operate on the whole selection
        assert!(!ids(&m).contains(&"open_with".to_string()));
    }

    #[test]
    fn single_folder_offers_open_in_new_window() {
        let c = cfg();
        // single folder: present; single file: hidden (files: false);
        // multiple folders: hidden (single: true)
        let m = build_selection(&c, 1, false, true, &[]);
        assert!(ids(&m).contains(&"open_new_window".to_string()));
        let m = build_selection(&c, 1, true, false, &[]);
        assert!(!ids(&m).contains(&"open_new_window".to_string()));
        let m = build_selection(&c, 2, false, true, &[]);
        assert!(!ids(&m).contains(&"open_new_window".to_string()));
        // images get Preview (type-group distinction)
        let m = build_selection(&c, 1, true, false, &["imagefiles".to_string()]);
        assert!(ids(&m).contains(&"preview".to_string()));
        let m = build_selection(&c, 1, true, false, &["textfiles".to_string()]);
        assert!(!ids(&m).contains(&"preview".to_string()));
    }

    #[test]
    fn extension_detection_is_case_insensitive() {
        let c = cfg();
        assert_eq!(detect_ext(&c, Path::new("Photo.JPEG")), Some(".jpeg".into()));
        assert_eq!(detect_ext(&c, Path::new("noext")), None);
    }

    #[test]
    fn unknown_commands_are_dropped_with_a_warning() {
        let mut c: MenuCfg = serde_yaml::from_str(
            "menus:\n  general:\n    - { command: bogus }\n    - { command: copy }\n    - { command: mine, run: [echo] }\n",
        )
        .unwrap();
        c.validate();
        let ids = ids(&resolve_all(&c, &c.menus.general));
        assert_eq!(ids, ["copy", "mine"]);
    }

    #[test]
    fn background_menu_paste_follows_clipboard() {
        let c = cfg();
        let m = build_background(&c, false);
        let paste = m.iter().find_map(|e| match e {
            Entry::Item(i) if i.id == "paste" => Some(i),
            _ => None,
        });
        assert_eq!(paste.map(|i| i.enabled), Some(false));
        let m = build_background(&c, true);
        let paste = m.iter().find_map(|e| match e {
            Entry::Item(i) if i.id == "paste" => Some(i),
            _ => None,
        });
        assert_eq!(paste.map(|i| i.enabled), Some(true));
    }

    #[test]
    fn menu_click_through_accepts_1_0_true_false() {
        // the shipped default: Windows one-click behavior
        let c = cfg();
        assert!(c.settings.menu_click_through.0);
        for (v, want) in [("0", false), ("false", false), ("1", true), ("true", true)] {
            let c: MenuCfg =
                serde_yaml::from_str(&format!("settings:\n  menu_click_through: {v}\n"))
                    .unwrap_or_else(|e| panic!("menu_click_through: {v} must parse: {e}"));
            assert_eq!(c.settings.menu_click_through.0, want, "menu_click_through: {v}");
        }
    }
}

/// Paint the shared menu scene for the Wayland xdg_popup host.
pub fn paint_popup(
    open: &Open,
    cfg: &MenuCfg,
    skin: skin::Skin,
    scale: f32,
) -> Option<crate::drag_paint::DragVisual> {
    use crate::drag_paint::{Canvas, draw_text_weighted, rgba255, text_size_weighted};
    use iced_ribbon::widget::scene::{Cmd, Fill};

    if open.entries.is_empty() {
        return None;
    }
    let scale = scale.max(1.0);
    let scene = menu_scene(open, cfg, skin, &|text, size, bold| {
        text_size_weighted(text, size, bold).0
    });
    if scene.size.width <= 0.0 || scene.size.height <= 0.0 {
        return None;
    }
    let w = (scene.size.width * scale).ceil() as u32;
    let h = (scene.size.height * scale).ceil() as u32;
    let mut px = vec![0u8; (w * h * 4) as usize];
    let mut canvas = Canvas { px: &mut px, w, h };

    for node in &scene.nodes {
        let rect = node.rect;
        match &node.cmd {
            Cmd::Quad { fill, border, .. } => {
                let Fill::Color(color) = fill else {
                    continue;
                };
                canvas.fill_rect(scale, rect.x, rect.y, rect.width, rect.height, *color, 255);
                if let Some((color, _)) = border {
                    canvas.stroke_rect(
                        rect.x * scale,
                        rect.y * scale,
                        rect.width * scale,
                        rect.height * scale,
                        *color,
                    );
                }
            }
            Cmd::Text {
                text,
                size,
                color,
                halign,
                valign,
                bold,
            } => {
                let pixel_size = *size * scale;
                let (tw, th) = text_size_weighted(text, pixel_size, *bold);
                let x = match halign {
                    iced::alignment::Horizontal::Left => rect.x * scale,
                    iced::alignment::Horizontal::Center => {
                        (rect.x + (rect.width - tw / scale) / 2.0) * scale
                    }
                    iced::alignment::Horizontal::Right => {
                        (rect.x + rect.width - tw / scale) * scale
                    }
                };
                let y = match valign {
                    iced::alignment::Vertical::Top => rect.y * scale,
                    iced::alignment::Vertical::Center => {
                        (rect.y + (rect.height - th / scale) / 2.0) * scale
                    }
                    iced::alignment::Vertical::Bottom => {
                        (rect.y + rect.height - th / scale) * scale
                    }
                };
                draw_text_weighted(&mut canvas, x, y, pixel_size, text, rgba255(*color), *bold);
            }
            Cmd::Svg { image, opacity, .. } => {
                let target = (rect.width.min(rect.height) * scale).round().max(1.0) as u32;
                let icon = match image {
                    iced_ribbon::UiImage::Icon(name) => {
                        Some(crate::icon::raster(name, target, &skin))
                    }
                    iced_ribbon::UiImage::Named(name) => {
                        Some(crate::icon::raster(name, target, &skin))
                    }
                    iced_ribbon::UiImage::Svg(data) => crate::icon::raster_svg(data, target),
                    iced_ribbon::UiImage::File(path) => {
                        let is_svg = path
                            .extension()
                            .and_then(|extension| extension.to_str())
                            .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"));
                        if is_svg {
                            std::fs::read_to_string(path)
                                .ok()
                                .and_then(|data| crate::icon::raster_svg(&data, target))
                        } else {
                            std::fs::read(path)
                                .ok()
                                .and_then(|bytes| ::image::load_from_memory(&bytes).ok())
                                .map(|decoded| {
                                    let decoded = decoded.into_rgba8();
                                    let (width, height) = decoded.dimensions();
                                    crate::icon::IconPix {
                                        width,
                                        height,
                                        pixels: decoded.into_raw(),
                                    }
                                })
                        }
                    }
                };
                if let Some(icon) = icon {
                    canvas.blend_icon(
                        scale,
                        rect.x,
                        rect.y,
                        rect.width.min(rect.height),
                        &icon,
                        (opacity.clamp(0.0, 1.0) * 255.0) as u16,
                    );
                }
            }
            Cmd::Hit | Cmd::KeytipBadge { .. } => {}
        }
    }

    Some(crate::drag_paint::DragVisual {
        width: w,
        height: h,
        pixels: px,
    })
}

/// Menu layer for ui.rs (default in-window rendering).
pub fn layer<'a>(open: &'a Open, cfg: &'a MenuCfg, skin: skin::Skin) -> Element<'a, Message> {
    let scene = menu_scene(open, cfg, skin, &|text, size, bold| {
        text.chars().count() as f32 * size * if bold { 0.60 } else { 0.58 }
    });
    iced_ribbon::menu::layer(
        scene,
        Point::new(open.x, open.y),
        crate::fonts::primary(),
        menu_event,
        cfg.settings.menu_click_through.0,
    )
}

/// Independent overlay host for `menu.yaml layout.popup: true`.
pub fn host<'a>(open: &'a Open, cfg: &'a MenuCfg, skin: skin::Skin) -> Element<'a, Message> {
    let hover = open
        .hover
        .map(|index| iced_ribbon::widget::Target::MenuItem(index as u32));
    iced_ribbon::menu::host(
        iced_ribbon::menu::Menu {
            entries: shared_entries(&open.entries),
            open_path: Vec::new(),
            hover,
            origin: Point::new(open.x, open.y),
            metrics: shared_metrics(&cfg.layout),
            theme: shared_theme(skin),
        },
        crate::fonts::primary(),
        menu_event,
        cfg.settings.menu_click_through.0,
    )
}
