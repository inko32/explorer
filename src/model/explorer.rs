//! The `Explorer` application state + the `update`/`handle` MVU loop.
//! Per-concern update logic lives in the sibling modules (`folder`,
//! `nav`, `menu`, `dnd`, `ops`, `ribbon`); `handle` below is the
//! dispatcher whose arms delegate to them.

use std::path::{Path, PathBuf};

use crate::fs::{self, FsEvent, Job};

use super::dnd::PressArm;
use super::folder::{ColDrag, ColReorder};
use super::format::type_label;
use super::dialog::Dialog;
use super::message::{ClipMode, FrameStyle, Message, NavSection, Pane, SortBy};
use super::search::Search;
use super::tip::Tip;
use super::undo::UndoOp;
use super::nav::NavTree;

/// Default address/search split: the search box takes 180 of the
/// 1152px reference content width.
const DEFAULT_SEARCH_SHARE: f32 = 180.0 / 1152.0;

/// Runtime cap of the back/forward history stacks (the address-bar
/// dropdown lists at most this many entries per side).
const HISTORY_MAX: usize = 20;

/// Widget id of the address edit field (focus/selection tasks).
const ADDRESS_INPUT_ID: &str = "address-input";

/// Widget id of the search edit field (focus task).
const SEARCH_INPUT_ID: &str = "search-input";

/// Push onto a history stack, dropping the oldest entry past
/// [`HISTORY_MAX`].
fn push_history(stack: &mut Vec<PathBuf>, p: PathBuf) {
    stack.push(p);
    if stack.len() > HISTORY_MAX {
        stack.remove(0);
    }
}

/// Narrowest the navigation pane can be dragged to (window-logical px).
const MIN_NAV_W: f32 = 110.0;

/// Rubber-band selection rectangle (file-view content coordinates).
pub struct Marquee {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    /// Selection snapshot at drag start (Ctrl+drag adds to it).
    pub(crate) base: std::collections::BTreeSet<usize>,
    /// Last cursor position in pane-local coordinates (clamped to the
    /// pane by the folder.rs MarqueeZone): recombined with the live
    /// scroll whenever the content scrolls without a matching move
    /// (wheel, edge auto-scroll), so the far corner keeps tracking the
    /// pointer while the anchor corner rides the content.
    pub(crate) px: f32,
    pub(crate) py: f32,
}

/// A file operation in flight (for progress and cancel).
#[derive(Debug, Clone)]
pub struct RunningOp {
    pub id: fs::OpId,
    pub kind: fs::OpKind,
    pub done: u64,
    pub total: u64,
    pub current: Option<PathBuf>,
}

pub struct Explorer {
    pub window: Option<iced::window::Id>,
    pub cwd: PathBuf,
    pub entries: Vec<fs::Entry>,
    pub selected: std::collections::BTreeSet<usize>,
    /// Idle selector (the Windows keyboard-focus item): a border-only
    /// rectangle. Defaults to the first item after every listing, but
    /// stays invisible until an arrow key moves it or a plain
    /// free-space click releases the selection.
    pub(crate) focus_item: Option<usize>,
    /// Whether the idle-selector border is shown.
    pub(crate) focus_shown: bool,
    /// The Details data-column highlight (the keyboard Left/Right
    /// selector on the focused row): an index into the VISIBLE column
    /// list. Purely visual — no selection semantics; follows the focus
    /// on Up/Down, released by a mouse press and the Menu key.
    pub(crate) detail_col_focus: Option<usize>,
    pub hovered: Option<usize>,
    /// Hovered navigation tree row: the path plus a tag that is true
    /// when the hovered row is a Favorites shortcut (nav_pane uses it
    /// to tint only that row when HOVER_TINTS_SAME_PATH is off).
    pub nav_hover: Option<(PathBuf, bool)>,
    /// Nav row highlighted for the open context menu (right-click
    /// selection) — the file-view selection is left untouched.
    pub(crate) nav_selected: Option<PathBuf>,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    pub dark: bool,
    /// Disabled ribbon buttons/icons use the gray-scaled-faded style
    /// (see `disabled_style` in ribbon.yaml).
    pub disabled_gray: bool,
    /// Icons come from the system Breeze theme instead of the embedded
    /// explorer pack (View → Options “Breeze icons”).
    pub breeze_icons: bool,
    /// Debug rainbow backdrop (see `Message::ToggleRainbow`).
    pub rainbow: bool,
    /// Window has keyboard focus; when false, selections fade to gray
    /// and the ribbon goes inert.
    pub focused: bool,
    /// Pane that last received a click: its selection keeps the live
    /// colors, the other pane's fades.
    pub active_pane: Pane,
    /// `--dpi=N`: absolute UI scale factor (percent of 96 dpi, or direct).
    /// None = follow the system scale.
    pub dpi_target: Option<f32>,
    /// Compositor scale factor, learned via `window::scale_factor` after open.
    pub system_scale: f32,
    /// Search-box width as a share of the content width (the scaling factor
    /// for the address/search split; polished later).
    pub search_share: f32,
    /// Splitter drag in progress.
    pub bar_split: bool,
    /// Pointer over the address/search splitter.
    pub splitter_hover: bool,
    /// Pointer over the back/forward history chevron.
    pub(crate) back_list_hover: bool,
    /// Pointer over the address bar's right-list button (its left
    /// divider line is visible only while hovered).
    pub(crate) right_list_hover: bool,
    /// Hovered breadcrumb member: `(segment index, is_arrow)`. The
    /// text and its arrow are tracked separately — arrow hover greys
    /// the text, text hover lights both.
    pub(crate) crumb_hover: Option<(usize, bool)>,
    /// Breadcrumb segment whose subfolder listing is in flight (the
    /// BarListed event with this path opens the dropdown).
    pub(crate) bar_listing: Option<PathBuf>,
    /// Address edit mode: `Some(buffer)` while the address bar shows an
    /// editable full path.
    pub(crate) address_edit: Option<String>,
    /// The search box is editable (clicked / focused).
    pub(crate) search_active: bool,
    /// Search box buffer (kept when edit mode ends, like Win8).
    pub(crate) search_text: String,
    pub maximized: bool,
    /// Caption-button hover bits (bit 0 = minimize, 1 = maximize); only
    /// the Win8.1 frame uses them (glyph color swap on hover).
    pub cap_hover: u8,
    /// Ctrl held (drives Ctrl+scroll view zoom over the file view).
    pub ctrl_held: bool,
    /// Shift held (Shift+click range selection).
    pub shift_held: bool,
    /// Range-selection anchor (last plain/Ctrl click).
    pub(crate) sel_anchor: Option<usize>,
    /// Rubber-band selection in progress (folder view, all layouts).
    pub marquee: Option<Marquee>,
    /// Last title-bar press (double-click detection: the 2nd press must not
    /// start a window drag, or the in-flight move scrambles the placement of
    /// the subsequent maximize).
    last_title_press: Option<std::time::Instant>,
    /// Contextual-block press pending click-vs-drag resolution: released
    /// in place activates the tab; moving past the threshold drags the
    /// window instead (without activating).
    block_press: Option<(usize, iced::Point)>,
    /// Self-rendered window border/title bar (off = native decorations).
    pub self_border: bool,
    /// Win8 double border vs Win10 1px border.
    pub frame_style: FrameStyle,
    pub clipboard: Option<(ClipMode, Vec<PathBuf>)>,
    /// The open modal dialog.
    pub(crate) dialog: Option<Dialog>,
    /// File operations sent and not finished yet (Escape cancels them).
    pub(crate) ops: Vec<RunningOp>,
    pub(crate) undo_stack: Vec<UndoOp>,
    pub(crate) redo_stack: Vec<UndoOp>,
    /// Ops started by undo/redo (not recorded again when they finish).
    pub(crate) replaying: std::collections::HashSet<fs::OpId>,
    /// Paths to select once they show up in the next listing (paste,
    /// rename and extract results).
    pub(crate) pending_select: Vec<PathBuf>,
    /// The running/shown search (results replace the listing).
    pub(crate) search: Option<Search>,
    /// Search subfolders too.
    pub(crate) search_recursive: bool,
    pub(crate) tip: Option<Tip>,
    /// Type-ahead text and when it was last extended.
    pub(crate) typeahead: Option<(String, std::time::Instant)>,
    /// Persisted settings (saved on exit).
    pub(crate) settings: crate::config::Settings,
    /// Modification time of `cwd` at the last check (outside changes).
    pub(crate) cwd_stamp: Option<std::time::SystemTime>,
    pub(crate) fullscreen: bool,
    /// Ribbon kind filter applied to listings and search results.
    pub(crate) kind_filter: Option<super::message::Kind>,
    /// Folder view configuration (`assets/folder-view.yaml`,
    /// step sizes, layout metrics, enabled mask.
    pub view_cfg: crate::view_step::ViewCfg,
    /// View step index.
    pub view_index: u8,
    /// Committed view step while a gallery hover preview temporarily
    /// overrides `view_index` (None = no preview active).
    pub preview_view: Option<u8>,
    /// Enabled mask (resolved from folder-view.yaml at startup).
    #[allow(dead_code)] // the config is read via view_cfg.mask(); this
    // cache is for the future per-folder masks
    view_mask: u64,
    /// Wheel-delta accumulator (reset when Ctrl is released).
    pub(crate) zoom_acc: f32,
    /// Rate limit: time of the last zoom step.
    pub(crate) zoom_step_at: Option<std::time::Instant>,
    /// Per-folder stored view index (session persistence).
    pub(crate) folder_views: std::collections::HashMap<PathBuf, u8>,
    /// Details compact mode (24px rows); compact is the default.
    pub details_compact: bool,
    /// Icon-top: estimated wrapped label line count per entry
    /// (1..=cap), driving the dynamic row heights. Depends only on the
    /// names and the step's cell width, so it is refreshed when the
    /// entries (or their order) or the view step change — not on pane
    /// resizes.
    pub it_label_lines: Vec<u8>,
    /// Details-view column configuration (`assets/details-view.yaml`,
    /// the header metrics and the available
    /// columns.
    pub detail_cfg: crate::details_view::DetailsViewCfg,
    /// Per-column widths, parallel to `detail_cfg.columns`; adjusted by
    /// the header resizers (each resizer resizes its own column).
    pub details_cols: Vec<f32>,
    /// Per-column visibility, parallel to `detail_cfg.columns` (the
    /// column menu toggles it).
    pub details_col_on: Vec<bool>,
    /// Details column display order (a permutation of
    /// `detail_cfg.columns` indices; the column-menu visibility flags
    /// filter it). The header reorder drag rewrites it on release.
    pub details_col_order: Vec<usize>,
    /// Details column drag in progress.
    pub(crate) col_drag: Option<ColDrag>,
    /// Details column header reorder drag in progress.
    pub(crate) col_reorder: Option<ColReorder>,
    /// Armed Details header press: (column, cursor at press). Travel
    /// past the drag threshold becomes the reorder drag; a plain
    /// release sorts.
    pub(crate) col_arm: Option<(usize, iced::Point)>,
    /// Hovered Details column header (index into `detail_cfg.columns`).
    pub(crate) col_hovered: Option<usize>,
    /// Details column header held pressed (drives the 75% blue tint).
    pub(crate) col_pressed: Option<usize>,
    pub sort: SortBy,
    /// Sort direction (true = ascending).
    pub sort_asc: bool,
    pub show_hidden: bool,
    /// Font sizes (assets/fonts.yaml).
    pub fonts: crate::fonts::FontSizes,
    /// The ribbon (rs-ribbon framework + explorer commanding).
    pub ribbon: crate::ribbon::Ribbon,
    /// File-view scroll offsets (List scrolls horizontally).
    pub scroll_x: f32,
    pub scroll_y: f32,
    pub viewport_h: f32,
    /// Measured window width (resize events) for title-bar layout.
    pub win_w: f32,
    /// Measured window height (resize events) for the frame strip
    /// layout (the Win8.1 frame tiles its bottom strips by y).
    pub win_h: f32,
    /// Inline rename: (row index, text buffer).
    pub renaming: Option<(usize, String)>,
    /// Context menu configuration (assets/menu.yaml) + the open menu.
    pub menu_cfg: crate::menu::MenuCfg,
    pub menu: Option<crate::menu::Open>,
    /// Last known cursor position (window-logical; menu placement).
    pub(crate) cursor: iced::Point,
    /// The side pane (Preview / Details / none, right of the folder
    /// view) and its cached content.
    pub pane: crate::pane::Mode,
    /// Side pane width (splitter-dragged; `pane::clamped` at use).
    pub pane_width: f32,
    /// Side-pane splitter drag in progress.
    pub pane_split: bool,
    /// Navigation pane width (splitter-dragged; the yaml sacrifice rules
    /// shrink/hide it when the window is narrow).
    pub nav_width: f32,
    /// Nav-pane splitter drag in progress.
    pub nav_split: bool,
    pane_key: Option<PathBuf>,
    pub pane_content: crate::pane::Content,
    pub status: String,
    pub last_click: Option<(usize, std::time::Instant)>,
    /// Last free-space (empty-area) press: a second press within
    /// theme.yaml `double_click_ms` is a double-click, which hides
    /// the idle selector where it is until the next keyboard
    /// navigation shows it again.
    pub(crate) last_free_click: Option<std::time::Instant>,
    pub loading: bool,
    pub volumes: Vec<fs::Volume>,
    /// Drive details for the This PC overview (filled per drive).
    pub drives: Vec<fs::DriveInfo>,
    /// Navigation pane tree (expanded nodes + cached children).
    pub nav: NavTree,
    /// The cwd changed but volumes/listings were not known yet: re-run
    /// the nav-tree reveal when the data arrives.
    pub(crate) request_reveal: bool,
    pub(crate) sched: fs::Scheduler,
    pub(crate) pending_rename: Option<String>,
    /// Left-press on a file-view row that may become a drag.
    pub(crate) press: Option<PressArm>,
    /// The active drag session manager.
    pub dnd: crate::dnd::Session,
    /// Wayland DnD side-channel (drag-out payloads + drag-in offers;
    /// `None` off-Wayland or before the window exists).
    pub dnd_wl: Option<crate::dnd_wayland::Handle>,
    /// Last `(location icon, dark, system icons)` pushed to the
    /// compositor's toplevel-icon protocol; None until the first push.
    wl_icon_key: Option<(&'static str, bool, bool)>,
    /// True while a native Wayland drag started here is live — the
    /// compositor shows the drag image, so the in-window overlays
    /// (icon badge + caption) must stay hidden.
    pub dnd_wl_drag: bool,
    /// An ambiguous drop (Shift / right-button drag) released and
    /// waiting for the choice-menu pick.
    pub(crate) pending_drop: Option<super::dnd::PendingDrop>,
    /// True while `self.menu` is hosted by the off-window Wayland popup
    /// (xdg_popup) instead of the in-window overlay.
    pub menu_popup: bool,
    /// Off-window native popup session for the ribbon (collapsed group,
    /// overflow, dropdowns); `Some` only while hosted by the side channel.
    pub ribbon_popup: Option<iced_ribbon::widget::popup::PopupSession>,
    /// Alt held (Alt-drop = create a link).
    pub(crate) alt_held: bool,
}

impl Explorer {
    pub fn new() -> Self {
        let (sched, ev_rx) = fs::spawn().unwrap_or_else(|e| panic!("cannot start the file system workers: {e}"));
        let _ = crate::FS_STREAM_RX.set(std::sync::Mutex::new(Some(ev_rx)));
        // the DnD event channel must exist before the app starts so the
        // subscription stream picks it up; the thread connects later
        let dnd_tx = crate::dnd_wayland::init_channel();
        let _ = crate::DND_EVENT_TX.set(std::sync::Mutex::new(Some(dnd_tx)));
        // Initial path: first positional arg (flags and their values are
        // skipped — see main.rs for the flag set).
        let mut cwd = None;
        let mut skip_next = false;
        for arg in std::env::args().skip(1) {
            if skip_next {
                skip_next = false;
                continue;
            }
            if arg == "--render" || arg == "--dpi" {
                skip_next = true;
                continue;
            }
            if arg.starts_with('-') {
                continue;
            }
            cwd = Some(PathBuf::from(arg));
            break;
        }
        let cwd = cwd
            .or_else(home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        let view_cfg = crate::view_step::ViewCfg::load();
        let view_index = view_cfg.presets.details;
        let view_mask = view_cfg.mask();
        let detail_cfg = crate::details_view::DetailsViewCfg::load();
        let details_cols = detail_cfg.columns.iter().map(|c| c.width).collect();
        let details_col_on = detail_cfg.columns.iter().map(|c| c.on).collect();
        let details_col_order: Vec<usize> = (0..detail_cfg.columns.len()).collect();
        let mut s = Self {
            window: None,
            cwd,
            entries: Vec::new(),
            selected: Default::default(),
            focus_item: None,
            focus_shown: false,
            detail_col_focus: None,
            hovered: None,
            nav_hover: None,
            nav_selected: None,
            back: Vec::new(),
            forward: Vec::new(),
            dnd_wl: None,
            wl_icon_key: None,
            dnd_wl_drag: false,
            menu_popup: false,
            ribbon_popup: None,
            dark: false,
            // the ribbon.yaml `disabled_style` setting is read once the
            // ribbon framework exists (just below the Self literal)
            disabled_gray: false,
            // icons.yaml `theme:` may start on the system icon theme
            breeze_icons: crate::icon::system_active(),
            rainbow: false,
            focused: true,
            active_pane: Pane::Folder,
            dpi_target: std::env::var("EXPLORER_DPI")
                .ok()
                .and_then(|v| v.parse().ok())
                .filter(|v: &f32| *v > 0.0),
            system_scale: 0.0,
            search_share: DEFAULT_SEARCH_SHARE,
            bar_split: false,
            splitter_hover: false,
            back_list_hover: false,
            right_list_hover: false,
            crumb_hover: None,
            bar_listing: None,
            address_edit: None,
            search_active: false,
            search_text: String::new(),
            maximized: false,
            cap_hover: 0,
            ctrl_held: false,
            shift_held: false,
            sel_anchor: None,
            marquee: None,
            last_title_press: None,
            block_press: None,
            self_border: true,
            // the Win8.1 frame is the default (the View → Options
            // toggle still switches between it and the Win8 frame)
            frame_style: FrameStyle::Win81,
            clipboard: None,
            dialog: None,
            ops: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            replaying: Default::default(),
            pending_select: Vec::new(),
            search: None,
            search_recursive: true,
            tip: None,
            typeahead: None,
            settings: crate::config::startup().clone(),
            cwd_stamp: None,
            fullscreen: false,
            kind_filter: None,
            view_cfg,
            view_index,
            preview_view: None,
            view_mask,
            zoom_acc: 0.0,
            zoom_step_at: None,
            folder_views: Default::default(),
            details_compact: true,
            it_label_lines: Vec::new(),
            detail_cfg,
            details_cols,
            details_col_on,
            details_col_order,
            col_drag: None,
            col_reorder: None,
            col_arm: None,
            col_hovered: None,
            col_pressed: None,
            sort: SortBy::Name,
            sort_asc: true,
            show_hidden: false,
            fonts: crate::fonts::FontSizes::load(),
            ribbon: crate::ribbon::Ribbon::new(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            viewport_h: 600.0,
            win_w: 1152.0,
            win_h: 720.0,
            renaming: None,
            menu_cfg: crate::menu::MenuCfg::load(),
            menu: None,
            cursor: iced::Point::ORIGIN,
            pane: crate::pane::Mode::None,
            pane_width: crate::pane::DEFAULT_WIDTH,
            pane_split: false,
            nav_width: crate::nav_pane::NAV_W,
            nav_split: false,
            pane_key: None,
            pane_content: crate::pane::Content::None,
            status: String::new(),
            last_click: None,
            last_free_click: None,
            loading: false,
            volumes: Vec::new(),
            drives: Vec::new(),
            nav: NavTree::new(),
            request_reveal: false,
            sched,
            pending_rename: None,
            press: None,
            dnd: crate::dnd::Session::new(),
            pending_drop: None,
            alt_held: false,
        };
        // initial value comes from the `disabled_style` markup setting
        s.disabled_gray = matches!(
            s.ribbon.framework().spec(),
            Ok(spec)
                if spec.disabled_style
                    == crate::ribbon::spec::DisabledStyle::GrayScaledFaded
        );
        s.apply_settings();
        s.request_listing();
        s.sched.send(Job::Volumes);
        if let Some(w) = crate::config::warnings().into_iter().next() {
            s.status = w;
        }
        // Startup runs before volumes/listings arrive, so the reveal defers
        // via request_reveal; the returned scroll Task has no tree to act on
        // yet and is intentionally dropped.
        let _ = s.nav_reveal_cwd();
        let snap = s.ribbon_snapshot();
        s.ribbon.sync(snap);
        s.ribbon.auto_activate();
        s
    }

    /// Scale-factor multiplier for iced (total = system x multiplier, polled
    /// every frame). Returns 1.0 until the system scale is learned.
    pub fn dpi_multiplier(&self) -> f32 {
        match (self.dpi_target, self.system_scale) {
            (Some(target), s) if s > 0.0 => target / s,
            _ => 1.0,
        }
    }

    /// The absolute UI scale: how many device pixels one app unit
    /// occupies. With `--dpi` it is the target factor; without it the
    /// full system scale applies (iced total = system x multiplier and
    /// `dpi_multiplier()` is 1.0 then). Returns 1.0 before the system
    /// scale is learned. This is `scale_dpi` for the border-width
    /// factor.
    pub fn scale_dpi(&self) -> f32 {
        if let Some(t) = self.dpi_target.filter(|t| *t > 0.0) {
            t
        } else if self.system_scale > 0.0 {
            self.system_scale
        } else {
            1.0
        }
    }

    /// Windows: "/" is not a folder but the This PC overview (drive
    /// tiles; see this_pc.rs). Unix keeps "/" as the real root folder.
    pub fn is_this_pc(&self) -> bool {
        cfg!(windows) && self.cwd == Path::new("/")
    }

    /// Ask the workers for label/kind/space of every known drive.
    pub(crate) fn request_drive_info(&mut self) {
        let mounts: Vec<PathBuf> = self.volumes.iter().map(|v| v.mount.clone()).filter(|m| m != Path::new("/")).collect();
        if !mounts.is_empty() {
            self.sched.send(Job::DriveInfo(mounts));
        }
    }

    pub fn title(&self) -> String {
        if self.cwd == Path::new("/") {
            if cfg!(windows) { "This PC".into() } else { "Computer".into() }
        } else {
            self.cwd
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.cwd.display().to_string())
        }
    }

    /// Window-icon glyph for the current location (title bar, 16px):
    /// Computer / home / a drive root / inside an archive / folder.
    pub fn location_icon(&self) -> &'static str {
        if self.cwd == Path::new("/") {
            "computer"
        } else if fs::archive::resolve(&self.cwd).is_some() {
            "archive"
        } else if self.volumes.iter().any(|v| v.mount == self.cwd) {
            "drive"
        } else if std::env::var_os("HOME").map(PathBuf::from).as_deref() == Some(self.cwd.as_path())
        {
            "home"
        } else {
            "folder"
        }
    }

    pub fn back_is_empty(&self) -> bool {
        self.back.is_empty()
    }

    pub fn forward_is_empty(&self) -> bool {
        self.forward.is_empty()
    }

    pub fn theme(&self) -> iced::Theme {
        if self.dark {
            iced::Theme::custom("win8-dark", crate::ui_common::skin::dark().palette())
        } else {
            iced::Theme::custom("win8-light", crate::ui_common::skin::light().palette())
        }
    }

    pub(crate) fn request_listing(&mut self) {
        if self.is_this_pc() {
            // no listing: nothing selectable that file commands (Delete,
            // Ctrl+A …) could act on; the drive tiles come from the
            // volumes + per-drive details instead
            self.entries.clear();
            self.selected.clear();
            self.focus_item = None;
            self.loading = false;
            self.sched.send(Job::Volumes);
            self.request_drive_info();
            return;
        }
        self.sched.send(Job::List(self.cwd.clone()));
        self.loading = true;
    }

    pub(crate) fn navigate(&mut self, path: PathBuf) -> iced::Task<Message> {
        if path == self.cwd {
            return iced::Task::none();
        }
        push_history(&mut self.back, self.cwd.clone());
        self.forward.clear();
        self.stop_search(false);
        self.cwd = path;
        self.cwd_stamp = None;
        self.tip = None;
        self.selected.clear();
        self.renaming = None;
        self.press = None;
        self.dnd.take(); // a navigation cancels any active drag
        self.restore_folder_view();
        self.request_listing();
        self.nav_reveal_cwd()
    }

    /// Window-logical anchor for the address-bar dropdowns: the cursor
    /// x, just below the navigation band (the
    /// selector shows "just below the address bar, not like a menu").
    fn bar_anchor(&self) -> (f32, f32) {
        let (ft, fr, _, fl) =
            crate::border::frame_insets_pub(self.self_border, self.frame_style, self.maximized);
        let title_h = if self.self_border {
            crate::border::titlebar_h(self.frame_style, self.maximized)
        } else {
            0.0
        };
        let content_w = self.win_w - fl - fr;
        let mult = self.dpi_multiplier();
        let (min_ribbon_w, _, _, _) = self.ribbon.sacrifice();
        let ribbon_h = if content_w >= min_ribbon_w * mult {
            crate::ribbon::widget::layout::ribbon_height(&self.ribbon.framework().view())
        } else {
            0.0
        };
        (self.cursor.x, ft + title_h + ribbon_h + self.ribbon.band_height())
    }

    /// The history dropdown (back_list chevron) and the location
    /// selector (right_list): the back stack (most recent first), a
    /// separator, then the forward stack (next first) — picks index
    /// into `BarMenu.paths`.
    fn history_menu(&mut self, kind: crate::menu::BarMenuKind) {
        if self.back.is_empty() && self.forward.is_empty() {
            self.status = "no history yet".into();
            return;
        }
        let mut entries = Vec::new();
        let mut paths = Vec::new();
        for p in self.back.iter().rev() {
            entries.push(crate::menu::Entry::Item(crate::menu::Item::plain(
                "bar",
                p.to_string_lossy().into_owned(),
            )));
            paths.push(p.clone());
        }
        // separator between the back and the forward sections (a dummy
        // path keeps `paths` parallel to `entries` for the dispatch)
        if !self.back.is_empty() && !self.forward.is_empty() {
            entries.push(crate::menu::Entry::Sep);
            paths.push(PathBuf::new());
        }
        for p in self.forward.iter().rev() {
            entries.push(crate::menu::Entry::Item(crate::menu::Item::plain(
                "bar",
                p.to_string_lossy().into_owned(),
            )));
            paths.push(p.clone());
        }
        let (x, y) = self.bar_anchor();
        self.menu = Some(crate::menu::Open {
            entries,
            x,
            y,
            hover: None,
            nav_target: None,
            bar: Some(crate::menu::BarMenu {
                kind,
                prefix: PathBuf::new(),
                paths,
            }),
            scroll: None,
        });
    }

    /// The subfolder dropdown for a breadcrumb segment: one entry per
    /// child directory (the listing ran off the UI thread in the
    /// CrumbArrow task).
    pub(crate) fn crumb_menu(&mut self, prefix: PathBuf, dirs: Vec<PathBuf>) {
        if dirs.is_empty() {
            self.status = format!("{} has no subfolders", prefix.display());
            return;
        }
        let entries = dirs
            .iter()
            .map(|p| {
                crate::menu::Entry::Item(crate::menu::Item::plain(
                    "bar",
                    p.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| p.display().to_string()),
                ))
            })
            .collect();
        let (x, y) = self.bar_anchor();
        self.menu = Some(crate::menu::Open {
            entries,
            x,
            y,
            hover: None,
            nav_target: None,
            bar: Some(crate::menu::BarMenu {
                kind: crate::menu::BarMenuKind::Subdirs,
                prefix,
                paths: dirs,
            }),
            scroll: None,
        });
    }

    /// History-dropdown pick: jump to the entry while preserving the
    /// chronology around it (unlike a plain navigate, which truncates
    /// the forward stack). `navigate_to` only swaps `cwd` + reloads.
    pub(crate) fn history_nav(&mut self, target: PathBuf) -> iced::Task<Message> {
        if let Some(pos) = self.back.iter().rposition(|p| p == &target) {
            // rewind: the current folder and the entries newer than the
            // target become the forward stack, in chronology order —
            // existing forward below, then cwd, then the re-forwarded
            // entries on top (the forward pop order reads them first)
            self.forward.push(self.cwd.clone());
            while self.back.len() > pos + 1 {
                let p = self.back.pop().expect("len checked above");
                self.forward.push(p);
            }
            let p = self.back.pop().expect("pos checked above");
            return self.navigate_to(p);
        }
        if let Some(pos) = self.forward.iter().rposition(|p| p == &target) {
            // entries chronologically after the target are dropped;
            // the cursor and the in-between entries join the back stack
            self.back.push(self.cwd.clone());
            for j in (pos + 1..self.forward.len()).rev() {
                let p = self.forward.remove(j);
                self.back.push(p);
            }
            let p = self.forward.remove(pos);
            return self.navigate_to(p);
        }
        self.navigate(target)
    }

    /// `navigate` without touching the history stacks (the stacks were
    /// already rearranged by `history_nav`).
    fn navigate_to(&mut self, path: PathBuf) -> iced::Task<Message> {
        if path == self.cwd {
            return iced::Task::none();
        }
        self.cwd = path;
        self.selected.clear();
        self.renaming = None;
        self.press = None;
        self.dnd.take();
        self.restore_folder_view();
        self.request_listing();
        self.nav_reveal_cwd()
    }

    /// (nav pane width, side pane width) actually shown at the current
    /// window size — the yaml sacrifice rules: the side pane hides below
    /// `pane_below` (before the folder view gets squeezed), the nav pane
    /// shrinks below `nav_resize_below` and hides below `nav_below`.
    /// ui.rs lays out with exactly these widths.
    pub(crate) fn layout_widths(&self) -> (f32, f32) {
        let (_, fr, _, fl) = crate::border::frame_insets_pub(self.self_border, self.frame_style, self.maximized);
        let content_w = self.win_w - fl - fr;
        let mult = self.dpi_multiplier();
        let (_, min_nav_w, nav_resize_below, _) = self.ribbon.sacrifice();
        let nav_w = if content_w >= min_nav_w * mult {
            if content_w >= nav_resize_below * mult {
                self.nav_width
            } else {
                (content_w * self.nav_width / (nav_resize_below * mult)).max(MIN_NAV_W)
            }
        } else {
            0.0
        };
        let side_w = if self.pane != crate::pane::Mode::None
            && content_w >= self.ribbon.pane_below() * mult
        {
            crate::pane::clamped(self.pane_width, content_w)
        } else {
            0.0
        };
        (nav_w, side_w)
    }

    /// Width of the file-view pane (window minus frame, nav pane, side
    /// pane and scrollbar strip) — the same math ui.rs uses to lay out
    /// the main row. The model needs it for the scroll anchor (grid
    /// columns depend on the width).
    pub(crate) fn file_pane_width(&self) -> f32 {
        let (_, fr, _, fl) = crate::border::frame_insets_pub(self.self_border, self.frame_style, self.maximized);
        let content_w = self.win_w - fl - fr;
        let (nav_w, side_w) = self.layout_widths();
        // nav visible: the 4px boundary strip (2px colorless, 1px
        // separator, 1px colorless) doubles as the splitter; nav
        // hidden: the standalone gap spacer; the pane splitter/separator
        // only with the side pane
        let chrome = if nav_w > 0.0 {
            4.0 * crate::theme::border_w(1.0)
        } else {
            self.ribbon.nav_gap()
        } + if side_w > 0.0 { 4.0 + 1.0 } else { 0.0 };
        let pane_w = content_w - nav_w - side_w - chrome;
        // the scrollbar strip collapses to 0px when the content fits
        // (same rule as folder::file_view), widening the pane
        let cfg = &self.view_cfg;
        let longest = self
            .entries
            .iter()
            .map(|e| e.name.chars().count())
            .max()
            .unwrap_or(0);
        let with_strip = (pane_w - crate::scrollbar::THICKNESS).max(0.0);
        let extent = cfg.content_extent(
            self.view_index,
            self.entries.len(),
            with_strip,
            self.viewport_h,
            longest,
            &self.it_label_lines,
            self.details_compact,
        );
        let viewport_axis = if cfg.family(self.view_index) == crate::view_step::Family::List {
            pane_w
        } else {
            self.viewport_h
        };
        if extent > viewport_axis {
            with_strip
        } else {
            pane_w.max(0.0)
        }
    }

    /// Restore the persisted UI state (startup).
    fn apply_settings(&mut self) {
        let st = self.settings.clone();
        self.dark = st.dark;
        self.show_hidden = st.show_hidden;
        self.maximized = st.maximized;
        if let Some(v) = st.view_index.filter(|v| *v < self.view_cfg.steps()) {
            self.view_index = v;
        }
        self.sort = match st.sort.as_str() {
            "size" => SortBy::Size,
            "type" => SortBy::Type,
            "modified" => SortBy::Modified,
            _ => SortBy::Name,
        };
        self.sort_asc = st.sort_asc;
        self.pane = match st.pane.as_str() {
            "preview" => crate::pane::Mode::Preview,
            "details" => crate::pane::Mode::Details,
            _ => crate::pane::Mode::None,
        };
        if let Some(w) = st.pane_width {
            self.pane_width = w;
        }
        if let Some(w) = st.nav_width {
            self.nav_width = w;
        }
        if let Some(b) = st.self_border {
            self.self_border = b;
        }
        crate::config::set_pinned(st.pinned);
    }

    /// Write the UI state to settings.yaml (on exit).
    fn save_settings(&mut self) {
        let s = &mut self.settings;
        s.window_w = self.win_w;
        s.window_h = self.win_h;
        s.maximized = self.maximized;
        s.dark = self.dark;
        s.show_hidden = self.show_hidden;
        s.view_index = Some(self.view_index);
        s.sort = match self.sort {
            SortBy::Name => "name",
            SortBy::Size => "size",
            SortBy::Type => "type",
            SortBy::Modified => "modified",
        }
        .into();
        s.sort_asc = self.sort_asc;
        s.pane = match self.pane {
            crate::pane::Mode::None => "none",
            crate::pane::Mode::Preview => "preview",
            crate::pane::Mode::Details => "details",
        }
        .into();
        s.pane_width = Some(self.pane_width);
        s.nav_width = Some(self.nav_width);
        s.self_border = Some(self.self_border);
        if let Err(e) = s.save() {
            eprintln!("settings: {e}");
        }
    }

    /// Sort entries in place and keep every index-based piece of state
    /// (selection, focus item, range anchor, inline rename) on the same
    /// *items*: those are positions into `entries`, so a plain reorder
    /// would silently move the selection onto other files.
    pub fn apply_sort(&mut self) {
        let path_of = |s: &Self, i: usize| s.entries.get(i).map(|e| e.path.clone());
        let sel: std::collections::HashSet<PathBuf> =
            self.selected.iter().filter_map(|&i| path_of(self, i)).collect();
        let focus = self.focus_item.and_then(|i| path_of(self, i));
        let anchor = self.sel_anchor.and_then(|i| path_of(self, i));
        let rename = self
            .renaming
            .take()
            .and_then(|(i, buf)| path_of(self, i).map(|p| (p, buf)));
        self.sort_entries();
        let index_of = |s: &Self, p: &PathBuf| s.entries.iter().position(|e| &e.path == p);
        self.selected = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| sel.contains(&e.path))
            .map(|(i, _)| i)
            .collect();
        self.focus_item = focus.and_then(|p| index_of(self, &p)).or(self.focus_item);
        self.sel_anchor = anchor.and_then(|p| index_of(self, &p));
        self.renaming = rename.and_then(|(p, buf)| index_of(self, &p).map(|i| (i, buf)));
    }

    /// Sort entries: directories first, then by the active key in the
    /// active direction (`sort_asc`). Index-based state is NOT remapped —
    /// callers that keep a selection use [`Self::apply_sort`].
    pub(crate) fn sort_entries(&mut self) {
        let sort = self.sort;
        let asc = self.sort_asc;
        self.entries.sort_by(|a, b| {
            let ad = a.kind == fs::EntryKind::Dir;
            let bd = b.kind == fs::EntryKind::Dir;
            if ad != bd {
                return bd.cmp(&ad);
            }
            let ord = match sort {
                SortBy::Name => super::format::natural_cmp(&a.name, &b.name),
                SortBy::Size => a.size.cmp(&b.size),
                SortBy::Type => type_label(a).cmp(type_label(b)),
                SortBy::Modified => a.modified.cmp(&b.modified),
            };
            if asc { ord } else { ord.reverse() }
        });
        // the cache is indexed by position — reordering invalidates it
        self.refresh_it_label_lines();
    }

    /// (Re)compute the cached icon-top label line counts for the
    /// current entries and view step (empty for other families).
    /// The label shown for `e`: the name without its extension when
    /// extensions are hidden (folders and dot-files keep theirs).
    pub(crate) fn display_name<'e>(&self, e: &'e crate::fs::Entry) -> &'e str {
        if self.settings.show_extensions || e.is_dir() {
            return &e.name;
        }
        match e.name.rfind('.') {
            Some(i) if i > 0 => &e.name[..i],
            _ => &e.name,
        }
    }

    pub(crate) fn refresh_it_label_lines(&mut self) {
        self.it_label_lines = self.estimate_it_label_lines(self.view_index);
    }

    /// Label line counts for a step index, uncached.
    fn estimate_it_label_lines(&self, index: u8) -> Vec<u8> {
        if self.view_cfg.family(index) != crate::view_step::Family::IconTop {
            return Vec::new();
        }
        let m = self.view_cfg.icon_top(self.view_cfg.icon_px(index));
        let label_w = (m.cell_w - self.view_cfg.icon_top.label_pad).max(1.0);
        let font = self.view_cfg.style.font_size;
        self.entries
            .iter()
            .map(|e| {
                crate::text_metrics::hard_wrap_count(
                    self.display_name(e),
                    label_w,
                    m.lines as usize,
                    font,
                    crate::fonts::primary(),
                ) as u8
            })
            .collect()
    }

    /// Label line counts for any step index: the cache when it matches
    /// the current one, otherwise a fresh estimate (used for the OLD
    /// layout while view-switch anchoring).
    pub(crate) fn it_lines_for(&self, index: u8) -> Vec<u8> {
        if index == self.view_index {
            self.it_label_lines.clone()
        } else {
            self.estimate_it_label_lines(index)
        }
    }

    pub(crate) fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected
            .iter()
            .filter_map(|&i| self.entries.get(i))
            .map(|e| e.path.clone())
            .collect()
    }

    /// Keep the side-pane preview cache in sync with the selection
    /// (cheap key compare; reloads only when the selection changes).
    fn sync_pane(&mut self) -> iced::Task<Message> {
        if self.pane == crate::pane::Mode::None {
            return iced::Task::none();
        }
        let sel = self.selected.iter().next().and_then(|&i| self.entries.get(i));
        let key = sel.map(|e| e.path.clone());
        if key == self.pane_key {
            return iced::Task::none();
        }
        self.pane_key = key;
        self.pane_content = crate::pane::Content::None;
        let Some(e) = sel else { return iced::Task::none() };
        // file reads and image decoding stay off the UI thread
        let (path, is_dir) = (e.path.clone(), e.is_dir());
        iced::Task::perform(
            async move {
                let c = crate::pane::load(&path, is_dir);
                (path, c)
            },
            |(p, c)| Message::PreviewLoaded(p, c),
        )
    }

    /// True while any pointer-drag interaction is live: the raw
    /// cursor stream must reach the model then (drag-initiation
    /// threshold, splitter drags, the Wayland DnD handoff). While idle,
    /// main.rs drops `CursorMoved` from the event subscription — every
    /// message would otherwise force a full UI rebuild + layout at
    /// pointer rate. Press-time positions arrive via `CursorAt`
    /// (the `cursor_seed` wrapper) instead.
    pub(crate) fn drag_live(&self) -> bool {
        self.press.is_some()
            || self.marquee.is_some()
            || self.bar_split
            || self.pane_split
            || self.nav_split
            || self.block_press.is_some()
            || self.dnd.active()
    }

    pub fn update(&mut self, message: Message) -> iced::Task<Message> {
        // ribbon-originated events must not re-run contextual
        // auto-activation (the user just clicked a tab)
        let auto = !matches!(message, Message::Ribbon(_));
        let task = self.handle(message);
        let task = iced::Task::batch([task, self.sync_pane()]);
        self.sync_wl_icon();
        // every model change refreshes the ribbon (enablement, toggle
        // values, contextual-tab availability) — but only when the
        // snapshot CHANGED: update() runs per input event, and a mouse
        // move must not invalidate + re-query every command
        let snap = self.ribbon_snapshot();
        if self.ribbon.sync_changed(&snap) && auto {
            self.ribbon.auto_activate();
        }
        task
    }

    /// Push the current location icon to the compositor (taskbar /
    /// window-switcher icon via xdg_toplevel_icon_v1) when it changed —
    /// on navigation, theme, or icon-pack switches. No-op off Wayland
    /// and on compositors without the global (the side-channel thread
    /// ignores the command; rasterizing two icons is only paid on an
    /// actual change, not per event).
    fn sync_wl_icon(&mut self) {
        let key = (
            self.location_icon(),
            self.dark,
            crate::icon::system_active(),
        );
        if self.wl_icon_key == Some(key) {
            return;
        }
        // only mark as sent AFTER the push: the side-channel spawns
        // asynchronously (Message::WlHandles), and an early update must
        // not consume the key without delivering it
        let Some(h) = &self.dnd_wl else {
            return;
        };
        self.wl_icon_key = Some(key);
        let skin = if self.dark {
            crate::ui_common::skin::dark()
        } else {
            crate::ui_common::skin::light()
        };
        h.set_icon(crate::drag_paint::paint_toplevel_icon(key.0, &skin));
    }

    fn handle(&mut self, message: Message) -> iced::Task<Message> {
        match message {
            Message::WindowOpened(id) => {
                self.window = Some(id);
                // learn the scale and grab the raw Wayland handles; the
                // latter spawns the DnD side-channel (Message::WlHandles)
                iced::Task::batch([
                    iced::window::scale_factor(id).map(Message::SystemScale),
                    iced::window::raw_handle(id).map(Message::WlHandles),
                ])
            }
            Message::WlHandles(handles) => {
                let tx = crate::DND_EVENT_TX
                    .get()
                    .and_then(|m| m.lock().unwrap().take());
                if let (Some(h), Some(tx)) = (handles, tx) {
                    self.dnd_wl = crate::dnd_wayland::spawn(h, tx);
                }
                iced::Task::none()
            }
            Message::Dnd(ev) => {
                use crate::dnd_wayland::Event as E;
                match ev {
                    E::Hover { mimes } => {
                        if !self.dnd.active() {
                            self.status = if mimes.iter().any(|m| m == "text/uri-list") {
                                format!("Release to drop files into {}", self.cwd.display())
                            } else {
                                format!("Incoming drag: {}", mimes.join(", "))
                            };
                        }
                    }
                    E::HoverLeft => {
                        if !self.dnd.active() {
                            self.status.clear();
                        }
                    }
                    E::Dropped { mime, data } => self.wayland_drop_received(mime, data),
                    E::DragFinished { performed } => {
                        self.dnd_wl_drag = false;
                        self.dnd.take();
                        self.status = if performed {
                            "Drop completed".into()
                        } else {
                            "Drop cancelled".into()
                        };
                    }
                    // --- off-window menu popup input ---
                    E::PopupMotion { x, y } => {
                        if std::env::var_os("EXPLORER_DEBUG").is_some() {
                            eprintln!("[popup] motion {x:.0} {y:.0}");
                        }
                        if self.menu_popup {
                            if let Some(open) = &mut self.menu {
                                let hit = crate::menu::hover_at(&open.entries, y);
                                if hit != open.hover {
                                    open.hover = hit;
                                    self.repaint_menu_popup();
                                }
                            }
                        } else {
                            self.ribbon_popup_motion(iced::Point::new(x, y));
                        }
                    }
                    E::PopupPress { x, y } => {
                        if std::env::var_os("EXPLORER_DEBUG").is_some() {
                            eprintln!("[popup] press {x:.0} {y:.0}");
                        }
                        if self.menu_popup {
                            if let Some(open) = &self.menu {
                                let hit = crate::menu::hover_at(&open.entries, y);
                                let enabled = hit.is_some_and(|i| {
                                    matches!(
                                        open.entries.get(i),
                                        Some(crate::menu::Entry::Item(it)) if it.enabled
                                    )
                                });
                                if enabled
                                    && let Some(i) = hit
                                {
                                    // dispatch FIRST — it takes the menu
                                    // (and closes the popup at its top);
                                    // closing here would leave dispatch with
                                    // self.menu == None
                                    return self.menu_dispatch(i);
                                }
                            }
                        } else {
                            return self.ribbon_popup_press(iced::Point::new(x, y));
                        }
                    }
                    E::PopupDone => {
                        self.menu_close();
                        self.close_ribbon_popup(false);
                    }
                    E::PopupKey { keysym } => {
                        const ESCAPE: u32 = 0xff1b;
                        if keysym == ESCAPE {
                            if self.ribbon_popup.is_some() {
                                return self.ribbon_popup_escape();
                            }
                            self.menu_close();
                        }
                    }
                }
                iced::Task::none()
            }
            Message::SystemScale(s) => {
                if std::env::var_os("EXPLORER_DEBUG").is_some() {
                    eprintln!("SystemScale: {s}");
                }
                self.system_scale = s;
                // iced applies the dpi multiplier to the viewport WITHOUT
                // re-emitting a Resized event, so once `--dpi` changes the
                // effective scale the cached logical win_w is stale (e.g.
                // --dpi=100 on a 150% system: win_w still 1152 while the
                // logical width becomes 1728) and the splitter math stops
                // tracking the cursor. Re-query the size under the new scale.
                if self.dpi_target.is_some()
                    && let Some(id) = self.window
                {
                    return iced::window::size(id)
                        .map(|sz| Message::WindowResized(sz.width, sz.height));
                }
                iced::Task::none()
            }
            Message::Navigate(p) => self.navigate(p),
            Message::Back => {
                if let Some(p) = self.back.pop() {
                    push_history(&mut self.forward, self.cwd.clone());
                    self.cwd = p;
                    self.selected.clear();
                    self.renaming = None;
                    self.restore_folder_view();
                    self.request_listing();
                }
                iced::Task::none()
            }
            Message::Forward => {
                if let Some(p) = self.forward.pop() {
                    push_history(&mut self.back, self.cwd.clone());
                    self.cwd = p;
                    self.selected.clear();
                    self.renaming = None;
                    self.restore_folder_view();
                    self.request_listing();
                }
                iced::Task::none()
            }
            Message::Up => match self.cwd.parent().map(Path::to_path_buf) {
                Some(p) => self.navigate(p),
                // Windows: up from a drive root is This PC
                None if cfg!(windows) && self.cwd != Path::new("/") => self.navigate(PathBuf::from("/")),
                None => iced::Task::none(),
            },
            Message::Refresh => {
                self.request_listing();
                // re-list every open nav node so the tree stays in sync
                let open: Vec<PathBuf> = self.nav.expanded.iter().cloned().collect();
                for p in open {
                    self.sched.send(Job::List(p));
                }
                iced::Task::none()
            }
            Message::NavToggle(path) => {
                if self.nav.expanded.contains(&path) {
                    self.nav.expanded.remove(&path);
                    self.nav.drop_subtree(&path);
                } else {
                    self.nav.expanded.insert(path.clone());
                    self.nav.ensure_listed(&self.sched, &path);
                }
                iced::Task::none()
            }
            Message::NavSectionToggle(section) => {
                match section {
                    NavSection::Favorites => self.nav.favorites_open = !self.nav.favorites_open,
                    NavSection::Network => self.nav.network_open = !self.nav.network_open,
                }
                iced::Task::none()
            }
            // folder-view selection gesture (model/folder.rs)
            Message::Select(i) => self.select_press(i),
            Message::FocusMove(dir) => self.focus_move(dir),
            Message::FocusSpace => self.focus_space(),
            Message::MarqueeBegin { x, y } => {
                // a press on the pane's empty space focuses the folder
                // pane, same as pressing an item
                self.active_pane = Pane::Folder;
                // a plain click on free space releases the selection;
                // the idle selector then shows its border on the first
                // released item (Windows free-space click)
                let released = if self.ctrl_held {
                    None
                } else {
                    self.selected.iter().next().copied()
                };
                // a second free-space press within double_click_ms is a
                // double-click: it hides the idle selector instead of
                // showing the rectangle
                let now = std::time::Instant::now();
                let double_free = self.last_free_click.is_some_and(|t| {
                    now.duration_since(t).as_millis()
                        < u128::from(crate::theme::double_click_ms())
                });
                self.last_free_click = Some(now);
                // the drag owns the pointer until MarqueeEnd: drop the
                // hover chrome (folder items, details column headers)
                // and let the hover handlers below ignore updates, so
                // only the rubber band reacts to the cursor
                self.hovered = None;
                self.col_hovered = None;
                // a manual free-space press also releases the
                // data-column highlight (keyboard releases go through
                // the arrow keys)
                self.detail_col_focus = None;
                self.marquee = Some(Marquee {
                    x0: x,
                    y0: y,
                    x1: x,
                    y1: y,
                    // pane-local cursor = content coord − live scroll
                    // (both messages add the scroll at publish time)
                    px: x - self.scroll_x,
                    py: y - self.scroll_y,
                    // Ctrl+drag adds to the selection; plain drag replaces
                    base: if self.ctrl_held {
                        self.selected.clone()
                    } else {
                        Default::default()
                    },
                });
                // a plain click on empty space releases the selection
                // (the zero-size marquee intersects nothing)
                self.marquee_update();
                if double_free {
                    // the double-click hides the idle selector where it
                    // is (a temporary hider); the next keyboard
                    // navigation (arrow keys, Space) shows it again
                    self.focus_shown = false;
                    // previously the double-click released the idle
                    // selector back to its default: the rectangle on
                    // the first item, hidden
                    // self.focus_item = (!self.entries.is_empty()).then_some(0);
                    // self.focus_shown = false;
                } else if let Some(i) = released
                    && self.selected.is_empty()
                {
                    self.focus_item = Some(i);
                    self.focus_shown = true;
                }
                iced::Task::none()
            }
            Message::MarqueeMove { x, y } => {
                if let Some(m) = &mut self.marquee {
                    m.x1 = x;
                    m.y1 = y;
                    m.px = x - self.scroll_x;
                    m.py = y - self.scroll_y;
                }
                self.marquee_update();
                iced::Task::none()
            }
            Message::MarqueeEnd => {
                self.marquee_update();
                self.marquee = None;
                iced::Task::none()
            }
            Message::MarqueeAutoScroll => self.marquee_auto_scroll(),
            Message::Hover(h) => {
                // an open menu is modal for hover only: the items under
                // it must not highlight while it is hovered (clicks and
                // right-clicks still reach them as usual). The same
                // holds while a rubber-band drag owns the pointer.
                if self.menu.is_none() && self.marquee.is_none() {
                    self.hovered = h;
                    return self.tip_hover(h);
                }
                iced::Task::none()
            }
            Message::HoverExit(i) => {
                if self.menu.is_none() && self.marquee.is_none() && self.hovered == Some(i) {
                    self.hovered = None;
                    self.tip = None;
                }
                iced::Task::none()
            }
            Message::NavHover(h) => {
                if self.menu.is_none() && self.marquee.is_none() {
                    self.nav_hover = h;
                }
                iced::Task::none()
            }
            Message::NavHoverExit(p) => {
                if self.menu.is_none() && self.marquee.is_none()
                    && self.nav_hover.as_ref().is_some_and(|(h, _)| h == &p)
                {
                    self.nav_hover = None;
                }
                iced::Task::none()
            }
            Message::Open(i) => {
                if let Some(e) = self.entries.get(i) {
                    if e.kind == fs::EntryKind::Dir || fs::archive::is_archive_path(&e.path) {
                        let p = e.path.clone();
                        return self.navigate(p);
                    }
                    // regular file: the menu.yaml open backend
                    if fs::archive::resolve(&self.cwd).is_some() {
                        self.status = "opening inside archives is not supported yet".into();
                    } else if let Err(err) =
                        crate::menu::open_files(&self.menu_cfg, std::slice::from_ref(&e.path))
                    {
                        self.status = format!("Open: {err}");
                    }
                }
                iced::Task::none()
            }
            Message::ToggleDark => {
                self.dark = !self.dark;
                iced::Task::none()
            }
            Message::ToggleGrayDisabled => {
                self.disabled_gray = !self.disabled_gray;
                iced::Task::none()
            }
            Message::ToggleIconPack => {
                self.breeze_icons = !self.breeze_icons;
                crate::icon::set_system(self.breeze_icons);
                iced::Task::none()
            }
            Message::TitlebarPress => {
                // Second press of a double-click: skip the drag; the
                // TitlebarDoubleClick event that follows toggles maximize,
                // exactly like the ^ caption button.
                let now = std::time::Instant::now();
                let is_second = self
                    .last_title_press
                    .map(|t| {
                        now.duration_since(t).as_millis()
                            < u128::from(crate::theme::double_click_ms())
                    })
                    .unwrap_or(false);
                self.last_title_press = Some(now);
                if is_second {
                    return iced::Task::none();
                }
                if let Some(id) = self.window {
                    return iced::window::drag(id);
                }
                iced::Task::none()
            }
            Message::TitlebarDoubleClick => {
                self.maximized = !self.maximized;
                if let Some(id) = self.window {
                    return iced::window::maximize(id, self.maximized);
                }
                iced::Task::none()
            }
            Message::Minimize => {
                if let Some(id) = self.window {
                    return iced::window::minimize(id, true);
                }
                iced::Task::none()
            }
            Message::Maximize => {
                self.maximized = !self.maximized;
                if let Some(id) = self.window {
                    return iced::window::maximize(id, self.maximized);
                }
                iced::Task::none()
            }
            Message::Close => {
                self.save_settings();
                iced::exit()
            }

            Message::CopySelection => {
                self.copy_or_cut(ClipMode::Copy);
                iced::Task::none()
            }
            Message::CutSelection => {
                self.copy_or_cut(ClipMode::Cut);
                iced::Task::none()
            }
            Message::Paste => {
                self.paste();
                iced::Task::none()
            }
            Message::DeleteSelection => {
                self.delete_selection();
                iced::Task::none()
            }
            Message::RenameSelected => {
                self.start_rename();
                iced::Task::none()
            }
            Message::CommitRename(name) => {
                self.commit_rename(name);
                iced::Task::none()
            }
            Message::CancelRename => {
                self.renaming = None;
                iced::Task::none()
            }
            Message::NewFolder => {
                self.sched.send(Job::Mkdir(self.cwd.clone()));
                iced::Task::none()
            }
            Message::SelectAll => {
                self.selected = (0..self.entries.len()).collect();
                // select all only: the idle selector stays hidden until
                // the first arrow key reveals it on the current item
                self.focus_shown = false;
                self.status = format!("{} items selected", self.entries.len());
                iced::Task::none()
            }
            Message::SelectNone => {
                self.selected.clear();
                iced::Task::none()
            }
            Message::InvertSelection => {
                let n = self.entries.len();
                let old = std::mem::take(&mut self.selected);
                self.selected = (0..n).filter(|i| !old.contains(i)).collect();
                iced::Task::none()
            }
            Message::SetView(index) => self.set_view_index(index),
            Message::PreviewView(index) => match index {
                Some(i) => self.preview_view_index(i),
                None => self.end_view_preview(),
            },
            Message::WheelZoom(delta) => self.wheel_zoom(delta),
            Message::ContextSelect(i) => {
                self.active_pane = Pane::Folder;
                self.context_select(i);
                iced::Task::none()
            }
            Message::RightPress(i) => self.right_press(i),
            Message::NavPress(p) => {
                self.active_pane = Pane::Nav;
                self.nav_selected = None;
                self.navigate(p)
            }
            Message::ContextBackground => {
                self.hovered = None;
                self.nav_hover = None;
                self.nav_selected = None;
                let entries = if fs::archive::resolve(&self.cwd).is_some() {
                    crate::menu::build_archive(&self.menu_cfg, 0, false, false)
                } else {
                    crate::menu::build_background(&self.menu_cfg, self.clipboard.is_some())
                };
                self.menu = Some(crate::menu::Open {
                    entries,
                    x: self.cursor.x,
                    y: self.cursor.y,
                    hover: None,
                    nav_target: None,
                    bar: None,
                    scroll: None,
                });
                self.menu_popup_open();
                iced::Task::none()
            }
            Message::ContextNav(path) => {
                // the nav pane takes focus; the row shows the selection
                // colors while its menu is open (nothing else changes)
                self.active_pane = Pane::Nav;
                self.hovered = None;
                self.nav_hover = None;
                self.nav_selected = Some(path.clone());
                self.menu = Some(crate::menu::Open {
                    entries: crate::menu::build_nav(&self.menu_cfg, self.settings.pinned.contains(&path)),
                    x: self.cursor.x,
                    y: self.cursor.y,
                    hover: None,
                    nav_target: Some(path),
                    bar: None,
                    scroll: None,
                });
                self.menu_popup_open();
                iced::Task::none()
            }
            Message::ScrollbarMenu { pos, axis, targets, on_scroll } => {
                self.scrollbar_menu(pos, axis, targets, on_scroll);
                iced::Task::none()
            }
            Message::MenuPick(i) => self.menu_dispatch(i),
            Message::MenuHover(h) => {
                if self.marquee.is_none()
                    && let Some(m) = &mut self.menu
                    && m.hover != h
                {
                    m.hover = h;
                }
                iced::Task::none()
            }
            Message::CloseMenu => {
                self.pending_drop = None;
                self.menu_close();
                iced::Task::none()
            }
            Message::MenuKey => {
                // release the Details data-column highlight first:
                // the menu belongs to the plain selection
                self.detail_col_focus = None;
                // keyboard Menu key: anchor at the first selected
                // element's left-bottom corner; no selection = the
                // background menu at the cursor
                match self.selected.iter().next().copied() {
                    Some(i) if i < self.entries.len() => {
                        let (x, y) = self.item_anchor(i);
                        self.context_select_at(i, x, y);
                    }
                    _ => return self.update(Message::ContextBackground),
                }
                iced::Task::none()
            }
            Message::FileScrollTo(target) => {
                let (x, y) =
                    if self.view_cfg.family(self.view_index) == crate::view_step::Family::List {
                        self.scroll_x = target.max(0.0);
                        (Some(self.scroll_x), None)
                    } else {
                        self.scroll_y = target.max(0.0);
                        (None, Some(self.scroll_y))
                    };
                // a wheel roll / scrollbar step during a rubber-band
                // drag scrolls under a stationary cursor: re-anchor the
                // far corner so the band keeps tracking the pointer
                self.marquee_follow_scroll();
                iced::widget::operation::scrollable::scroll_to(
                    crate::folder::file_scrollable_id(),
                    iced::widget::operation::scrollable::AbsoluteOffset { x, y },
                    iced::widget::operation::Animation::Instant,
                )
            }
            Message::FileHScrollTo(target) => {
                self.scroll_x = target.max(0.0);
                self.marquee_follow_scroll();
                iced::widget::operation::scrollable::scroll_to(
                    crate::folder::details_h_scrollable_id(),
                    iced::widget::operation::scrollable::AbsoluteOffset {
                        x: Some(self.scroll_x),
                        y: None,
                    },
                    iced::widget::operation::Animation::Instant,
                )
            }
            Message::NavScrollTo(target) => {
                // the tree scrolls line by line: snap to whole row
                // heights so the top row is always complete (a clipped
                // row at the bottom edge is fine). Sub-row deltas
                // accumulate so slow touchpad streams still move.
                let line = self.ribbon.metrics().1.max(1.0);
                let raw = target + self.nav.scroll_rem;
                let snapped = (raw / line).round() * line;
                self.nav.scroll_rem = raw - snapped;
                self.nav.scroll_y = snapped.max(0.0);
                iced::widget::operation::scrollable::scroll_to(
                    crate::nav_pane::nav_scrollable_id(),
                    iced::widget::operation::scrollable::AbsoluteOffset {
                        x: None,
                        y: Some(self.nav.scroll_y),
                    },
                    iced::widget::operation::Animation::Instant,
                )
            }
            Message::ToggleSidePane(m) => {
                self.pane = if self.pane == m {
                    crate::pane::Mode::None
                } else {
                    m
                };
                self.pane_key = None; // force a content reload
                iced::Task::none()
            }
            Message::ToggleDetailsCompact => {
                let old = self.details_compact;
                self.details_compact = !old;
                // row heights changed: re-anchor the first visible item
                if self.view_cfg.family(self.view_index) == crate::view_step::Family::Details {
                    return self.anchor_view(self.view_index, old);
                }
                iced::Task::none()
            }
            // Details column drag (model/folder.rs)
            Message::ColumnSplitBegin(col) => self.column_split_begin(col),
            Message::ColumnSplitMove(x) => self.column_split_move(x),
            // Details column header (model/folder.rs / model/menu.rs)
            Message::ColumnSortClick(col) => self.column_header_press(col),
            Message::ColumnReorderTick => self.column_reorder_tick(),
            Message::ColumnFilterMenu(col) => {
                self.column_filter_menu(col);
                iced::Task::none()
            }
            Message::ColumnSettingsMenu => {
                self.column_settings_menu();
                iced::Task::none()
            }
            Message::ColumnHoverEnter(col) => {
                // no column hover while the rubber band owns the pointer
                if self.marquee.is_none() && self.col_hovered != Some(col) {
                    self.col_hovered = Some(col);
                }
                iced::Task::none()
            }
            Message::ColumnHoverExit(col) => {
                if self.marquee.is_none() && self.col_hovered == Some(col) {
                    self.col_hovered = None;
                }
                iced::Task::none()
            }
            // capture-only: the header background never starts the rubber band
            Message::ColumnHeaderPress => iced::Task::none(),
            Message::ToggleHidden => {
                self.show_hidden = !self.show_hidden;
                self.request_listing();
                iced::Task::none()
            }
            // IUICommandHandler::Execute round-trip (model/ribbon.rs)
            Message::Ribbon(ev) => self.on_ribbon(ev),
            Message::TransferTo { paths, dest, cut } => {
                if !paths.is_empty() {
                    self.transfer_to(paths, dest, cut);
                }
                iced::Task::none()
            }
            Message::BlockPress(tab) => {
                // defer: a release in place activates the tab, travel
                // past the threshold drags the window (resolved in the
                // Event handling below)
                self.block_press = Some((tab, self.cursor));
                iced::Task::none()
            }
            Message::StartResize(dir) => {
                if let Some(id) = self.window {
                    return iced::window::drag_resize(id, dir.direction());
                }
                iced::Task::none()
            }
            Message::SetSort(s) => {
                self.sort = s;
                self.apply_sort();
                iced::Task::none()
            }
            Message::SetSortDir(asc) => {
                self.sort_asc = asc;
                self.apply_sort();
                iced::Task::none()
            }
            Message::DeletePermanent => {
                self.delete_permanent();
                iced::Task::none()
            }
            Message::Dialog(m) => self.dialog_update(m),
            Message::Noop => iced::Task::none(),
            Message::CancelOperation => {
                for o in &self.ops {
                    self.sched.cancel(o.id);
                }
                if !self.ops.is_empty() {
                    self.status = "Cancelling…".into();
                }
                iced::Task::none()
            }
            Message::OpenTerminal => self.open_terminal(),
            Message::CopyPath => {
                let mut paths = self.selected_paths();
                if paths.is_empty() {
                    paths.push(self.cwd.clone());
                }
                let text = paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n");
                self.status = format!("Copied {} path{}", paths.len(), if paths.len() == 1 { "" } else { "s" });
                iced::clipboard::write(text).map(|_| Message::Noop)
            }
            Message::OpenSelection => self.open_selection(None),
            Message::Undo => {
                self.undo();
                iced::Task::none()
            }
            Message::Redo => {
                self.redo();
                iced::Task::none()
            }
            Message::Properties => {
                self.open_properties();
                iced::Task::none()
            }
            Message::OpenWith => {
                self.open_with();
                iced::Task::none()
            }
            Message::Print => {
                let files: Vec<PathBuf> =
                    self.selected.iter().filter_map(|&i| self.entries.get(i)).filter(|e| !e.is_dir()).map(|e| e.path.clone()).collect();
                if !files.is_empty() {
                    self.sched.send(Job::Print(files));
                }
                iced::Task::none()
            }
            Message::ExtractHere => {
                self.extract_here();
                iced::Task::none()
            }
            Message::Compress(f) => {
                self.compress(f);
                iced::Task::none()
            }
            Message::NewTextFile => {
                self.new_text_file();
                iced::Task::none()
            }
            Message::HideSelected => {
                self.hide_selected();
                iced::Task::none()
            }
            Message::Pin(target) => {
                self.pin(target);
                iced::Task::none()
            }
            Message::Unpin(p) => {
                self.unpin(&p);
                iced::Task::none()
            }
            Message::ToggleExtensions => {
                self.settings.show_extensions = !self.settings.show_extensions;
                self.refresh_it_label_lines();
                iced::Task::none()
            }
            Message::TypeAhead(t) => self.type_ahead(t),
            Message::FocusJump(j) => self.focus_jump(j),
            Message::NewWindow => {
                match std::env::current_exe() {
                    Ok(exe) => {
                        if let Err(e) = std::process::Command::new(exe).arg(&self.cwd).spawn() {
                            self.status = format!("New window: {e}");
                        }
                    }
                    Err(e) => self.status = format!("New window: {e}"),
                }
                iced::Task::none()
            }
            Message::ToggleFullscreen => {
                self.fullscreen = !self.fullscreen;
                let mode = if self.fullscreen { iced::window::Mode::Fullscreen } else { iced::window::Mode::Windowed };
                match self.window {
                    Some(id) => iced::window::set_mode(id, mode),
                    None => iced::Task::none(),
                }
            }
            Message::ZoomStep(d) => self.update(Message::WheelZoom(d as f32)),
            Message::SearchRecursive(r) => {
                self.search_recursive = r;
                match self.search.as_ref().map(|s| s.query.clone()) {
                    Some(q) => self.start_search(q),
                    None => {}
                }
                iced::Task::none()
            }
            Message::WatchTick => {
                // This PC: notice drives being plugged in / removed
                if self.is_this_pc() {
                    self.sched.send(Job::Volumes);
                    return iced::Task::none();
                }
                if self.search.is_some() || self.loading || fs::archive::resolve(&self.cwd).is_some() {
                    return iced::Task::none();
                }
                let p = self.cwd.clone();
                iced::Task::perform(
                    async move {
                        let t = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
                        (p, t)
                    },
                    |(p, t)| Message::DirStamp(p, t),
                )
            }
            Message::DirStamp(p, t) => {
                if p == self.cwd {
                    // the first stamp only arms the check
                    if self.cwd_stamp.is_some() && t != self.cwd_stamp {
                        self.request_listing();
                    }
                    self.cwd_stamp = t;
                }
                iced::Task::none()
            }
            Message::TipTick => self.tip_tick(),
            Message::TipInfo(p, x) => {
                self.tip_info(p, x);
                iced::Task::none()
            }
            Message::PasteLink => {
                if let Some((_, sources)) = self.clipboard.clone() {
                    let op = self.sched.next_id();
                    self.sched.send(Job::Link { op, sources, dest_dir: self.cwd.clone() });
                    self.op_started(op, fs::OpKind::Link);
                }
                iced::Task::none()
            }
            Message::ClearSearchHistory => {
                self.settings.recent_searches.clear();
                iced::Task::none()
            }
            Message::OpenFileLocation => {
                let Some(p) = self.selected_paths().into_iter().next() else { return iced::Task::none() };
                let Some(parent) = p.parent().map(PathBuf::from) else { return iced::Task::none() };
                let task = self.navigate(parent);
                // the next listing selects it
                self.pending_select = vec![p];
                task
            }
            Message::MakeExecutable => {
                let files: Vec<PathBuf> =
                    self.selected.iter().filter_map(|&i| self.entries.get(i)).filter(|e| !e.is_dir()).map(|e| e.path.clone()).collect();
                if !files.is_empty() {
                    self.sched.send(Job::SetAttrs { paths: files, readonly: None, hidden: None, mode: None, exec: Some(true) });
                }
                iced::Task::none()
            }
            Message::ToggleReadOnly => {
                let paths = self.selected_paths();
                if let Some(first) = paths.first() {
                    // follow the first item, like the Properties checkbox
                    let ro = !std::fs::metadata(first).is_ok_and(|m| m.permissions().readonly());
                    self.sched.send(Job::SetAttrs { paths, readonly: Some(ro), hidden: None, mode: None, exec: None });
                }
                iced::Task::none()
            }
            Message::KindFilter(k) => {
                self.kind_filter = k;
                match self.search.as_ref().map(|s| s.query.clone()) {
                    Some(q) => self.start_search(q),
                    None => self.request_listing(),
                }
                iced::Task::none()
            }
            Message::OpenSettingsFolder => {
                if let Some(d) = crate::config::dir() {
                    let _ = std::fs::create_dir_all(&d);
                    self.sched.send(Job::OpenDefault(vec![d]));
                }
                iced::Task::none()
            }
            Message::PlaySelection => {
                let files: Vec<PathBuf> =
                    self.selected.iter().filter_map(|&i| self.entries.get(i)).filter(|e| !e.is_dir()).map(|e| e.path.clone()).collect();
                if !files.is_empty() {
                    self.sched.send(Job::OpenDefault(files));
                }
                iced::Task::none()
            }
            Message::Rotate(cw) => {
                let images: Vec<PathBuf> = self
                    .selected
                    .iter()
                    .filter_map(|&i| self.entries.get(i))
                    .filter(|e| fs::is_image_name(&e.name) && !e.name.to_lowercase().ends_with(".svg"))
                    .map(|e| e.path.clone())
                    .collect();
                if images.is_empty() {
                    return iced::Task::none();
                }
                iced::Task::perform(
                    async move {
                        for p in images {
                            let img = image::open(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                            let img = if cw { img.rotate90() } else { img.rotate270() };
                            encode_image(&img, &p)?;
                        }
                        Ok(())
                    },
                    Message::Rotated,
                )
            }
            Message::Rotated(r) => {
                if let Err(e) = r {
                    self.status = format!("Rotate failed: {e}");
                }
                // thumbnails and the preview of the rotated files are stale
                self.pane_key = None;
                self.request_listing();
                iced::Task::none()
            }
            Message::PreviewLoaded(p, c) => {
                if self.pane_key.as_ref() == Some(&p) {
                    self.pane_content = c;
                }
                iced::Task::none()
            }
            Message::DragTargetEnter(t) => {
                if self.dnd.active() {
                    self.status = self.dnd.apply(crate::dnd::DragEvent::Enter { target: t });
                }
                iced::Task::none()
            }
            Message::DragTargetLeave(t) => {
                if self.dnd.active() {
                    self.status = self.dnd.apply(crate::dnd::DragEvent::Leave { target: t });
                }
                iced::Task::none()
            }
            Message::DragCancel => {
                if self.dnd.active() {
                    // release all drag state, commit nothing
                    self.dnd.apply(crate::dnd::DragEvent::Cancel);
                    self.dnd.take();
                    self.press = None;
                    self.status = "Drop cancelled".into();
                }
                iced::Task::none()
            }
            Message::ToggleQatDock => {
                let view = self.ribbon.framework().view();
                use crate::ribbon::enums::ControlDock;
                let dock = match view.qat_dock() {
                    ControlDock::Top => ControlDock::Bottom,
                    ControlDock::Bottom => ControlDock::Top,
                };
                view.set_qat_dock(dock);
                iced::Task::none()
            }
            Message::ToggleFrameStyle => {
                self.frame_style = match self.frame_style {
                    FrameStyle::Win8 => FrameStyle::Win10,
                    FrameStyle::Win10 => FrameStyle::Win81,
                    FrameStyle::Win81 => FrameStyle::Win8,
                };
                iced::Task::none()
            }
            Message::ToggleFrame81 => {
                self.frame_style = match self.frame_style {
                    FrameStyle::Win81 => FrameStyle::Win8,
                    _ => FrameStyle::Win81,
                };
                iced::Task::none()
            }
            Message::ToggleRainbow => {
                self.rainbow = !self.rainbow;
                iced::Task::none()
            }
            Message::Scrolled { x, y, height } => {
                // each scrollable reports only its own axis (Details
                // nests a horizontal one outside the vertical list)
                if let Some(x) = x {
                    self.scroll_x = x;
                }
                if let Some(y) = y {
                    self.scroll_y = y;
                }
                if let Some(height) = height {
                    self.viewport_h = height;
                }
                iced::Task::none()
            }
            Message::WindowResized(w, h) => {
                self.win_w = w;
                self.win_h = h;
                if std::env::var_os("EXPLORER_DEBUG").is_some() {
                    eprintln!(
                        "WindowResized: logical {w}x{h}, system_scale={}, dpi={:?}",
                        self.system_scale, self.dpi_target
                    );
                }
                // a resize can be the windowing system maximizing or
                // restoring the window (compositor keybind/snap) — sync
                // the real state instead of trusting the toggle flag
                if let Some(id) = self.window {
                    return iced::window::is_maximized(id).map(Message::MaximizedState);
                }
                iced::Task::none()
            }
            Message::MaximizedState(max) => {
                self.maximized = max;
                iced::Task::none()
            }
            Message::CaptionHover(bit, hovered) => {
                // no caption hover while the rubber band owns the pointer
                if self.marquee.is_none() {
                    let mask = 1u8 << bit;
                    self.cap_hover = if hovered {
                        self.cap_hover | mask
                    } else {
                        self.cap_hover & !mask
                    };
                }
                iced::Task::none()
            }
            Message::ToggleSelfBorder => {
                self.self_border = !self.self_border;
                if let Some(id) = self.window {
                    return iced::window::toggle_decorations(id);
                }
                iced::Task::none()
            }
            Message::RenameInput(s) => {
                if let Some((_, buf)) = &mut self.renaming {
                    *buf = s;
                }
                iced::Task::none()
            }
            Message::Status(s) => {
                self.status = s;
                iced::Task::none()
            }
            // Press-time cursor refresh: the `cursor_seed` wrapper
            // publishes this just before the press message (FIFO bus),
            // so drag thresholds and menu anchors see the press
            // position even though idle cursor moves never reach the
            // model (main.rs drops them — each one would force a full
            // UI rebuild + layout at pointer rate).
            Message::CursorAt(p) => {
                self.cursor = p;
                iced::Task::none()
            }
            Message::Event(e) => {
                if matches!(
                    e,
                    iced::Event::Mouse(iced::mouse::Event::ButtonPressed(_) | iced::mouse::Event::WheelScrolled { .. })
                        | iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { .. })
                ) {
                    self.tip = None;
                }
                // Track the cursor during drags only: idle CursorMoved
                // events are filtered out of the subscription (see
                // `drag_live` in main.rs), so this arm only sees them
                // while a drag is live (plus every non-move event).
                if let iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) = &e {
                    self.cursor = *position;
                    // a visible info tip follows the pointer
                    if let Some(t) = self.tip.as_mut().filter(|t| t.shown) {
                        t.at = *position;
                    }
                    // Wayland: a simulated drag that leaves the window
                    // hands off to the compositor drag (grab serial stays
                    // valid for the whole implicit grab); drags that stay
                    // inside keep the full in-window simulation (zones,
                    // highlighting, action-choice menu)
                    if self.dnd.active()
                        && !self.dnd_wl_drag
                        && self.dnd_wl.is_some()
                        && (position.x < 0.0
                            || position.y < 0.0
                            || position.x > self.win_w
                            || position.y > self.win_h)
                    {
                        self.wayland_handoff();
                    }
                }
                // ---- drag & drop lifecycle ----
                use iced::keyboard::{Event as KeyEvent, Key, key::Named};
                match &e {
                    iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
                        // a press travelling past the threshold becomes a drag
                        if let Some(arm) = self.press {
                            let d = ((position.x - arm.at.x).powi(2)
                                + (position.y - arm.at.y).powi(2))
                            .sqrt();
                            if d >= crate::dnd::DRAG_THRESHOLD * self.dpi_multiplier() {
                                self.press = None;
                                self.begin_drag(arm.i, arm.right);
                            }
                        }
                    }
                    iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                        iced::mouse::Button::Left,
                    )) => {
                        // a release without a drag collapses a pending
                        // multi-selection press (the drag case consumed
                        // the press when it passed the threshold)
                        if let Some(arm) = self.press.take()
                            && arm.collapse
                        {
                            return self.select_single(arm.i);
                        }
                        if self.dnd.active() && !self.dnd.right() {
                            return self.commit_drag();
                        }
                    }
                    iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                        iced::mouse::Button::Right,
                    )) => {
                        // a right-press that never crossed the threshold
                        // is a plain context click (the drag case consumed
                        // the press); a right-drag release drops via the
                        // action-choice menu
                        if let Some(arm) = self.press.take()
                            && arm.right
                        {
                            return self.update(Message::ContextSelect(arm.i));
                        }
                        if self.dnd.active() && self.dnd.right() {
                            return self.commit_drag();
                        }
                    }
                    iced::Event::Keyboard(KeyEvent::KeyPressed {
                        key: Key::Named(Named::Escape),
                        ..
                    }) if self.dnd.active() => {
                        return self.update(Message::DragCancel);
                    }
                    // the compositor owns the pointer: focus loss means the
                    // button state is lost, so the drag cannot complete
                    iced::Event::Window(iced::window::Event::Focused) => {
                        self.focused = true;
                    }
                    iced::Event::Window(iced::window::Event::Unfocused) => {
                        self.focused = false;
                        if self.dnd.active() {
                            return self.update(Message::DragCancel);
                        }
                        // window focus loss dismisses an open popup
                        // menu just like an off-menu click (the shield
                        // only reacts to pointer events)
                        if self.ribbon_popup.is_some() {
                            self.close_ribbon_popup(true);
                        }
                        if self.menu.is_some() {
                            return self.update(Message::CloseMenu);
                        }
                    }
                    // external drag-in: only delivered where winit
                    // supports file drops (see dnd::capabilities)
                    iced::Event::Window(iced::window::Event::FileHovered(p)) => {
                        if crate::dnd::capabilities().drag_in {
                            self.status = format!(
                                "Release to copy {} into {}",
                                p.display(),
                                self.cwd.display()
                            );
                        }
                    }
                    iced::Event::Window(iced::window::Event::FileDropped(p)) => {
                        if crate::dnd::capabilities().drag_in {
                            self.dnd.take();
                            if let Err(reason) = crate::dnd::validate_commit(
                                std::slice::from_ref(p),
                                &crate::dnd::DropTarget::EmptyDirectory(self.cwd.clone()),
                                crate::dnd::DropAction::Copy,
                            ) {
                                self.status = reason;
                            } else {
                                self.transfer_to(vec![p.clone()], self.cwd.clone(), false);
                            }
                        }
                    }
                    iced::Event::Window(iced::window::Event::FilesHoveredLeft)
                        if !self.dnd.active() =>
                    {
                        self.status.clear();
                    }
                    _ => {}
                }
                // splitter drag: track the cursor, end on left release
                if self.bar_split {
                    use iced::mouse::{Button as MButton, Event as MEvent};
                    match &e {
                        iced::Event::Mouse(MEvent::CursorMoved { position }) => {
                            return self.update(Message::BarSplitMove(position.x));
                        }
                        iced::Event::Mouse(MEvent::ButtonReleased(MButton::Left)) => {
                            self.bar_split = false;
                            return iced::Task::none();
                        }
                        _ => {}
                    }
                }
                // side-pane splitter drag, same pattern
                if self.pane_split {
                    use iced::mouse::{Button as MButton, Event as MEvent};
                    match &e {
                        iced::Event::Mouse(MEvent::CursorMoved { position }) => {
                            return self.update(Message::PaneSplitMove(position.x));
                        }
                        iced::Event::Mouse(MEvent::ButtonReleased(MButton::Left)) => {
                            self.pane_split = false;
                            return iced::Task::none();
                        }
                        _ => {}
                    }
                }
                // nav-pane splitter drag, same pattern
                if self.nav_split {
                    use iced::mouse::{Button as MButton, Event as MEvent};
                    match &e {
                        iced::Event::Mouse(MEvent::CursorMoved { position }) => {
                            return self.update(Message::NavSplitMove(position.x));
                        }
                        iced::Event::Mouse(MEvent::ButtonReleased(MButton::Left)) => {
                            self.nav_split = false;
                            return iced::Task::none();
                        }
                        _ => {}
                    }
                }
                // contextual block press: release activates the tab,
                // travel past the threshold becomes a window drag
                if let Some((tab, at)) = self.block_press {
                    use iced::mouse::{Button as MButton, Event as MEvent};
                    match &e {
                        iced::Event::Mouse(MEvent::CursorMoved { position }) => {
                            let d = ((position.x - at.x).powi(2)
                                + (position.y - at.y).powi(2))
                            .sqrt();
                            if d >= crate::dnd::DRAG_THRESHOLD * self.dpi_multiplier() {
                                self.block_press = None;
                                if let Some(id) = self.window {
                                    return iced::window::drag(id);
                                }
                            }
                        }
                        iced::Event::Mouse(MEvent::ButtonReleased(MButton::Left)) => {
                            self.block_press = None;
                            self.ribbon.framework().view().select_tab(tab);
                        }
                        _ => {}
                    }
                }
                // column drag: track the cursor, end on left release
                if self.col_drag.is_some() {
                    use iced::mouse::{Button as MButton, Event as MEvent};
                    match &e {
                        iced::Event::Mouse(MEvent::CursorMoved { position }) => {
                            return self.update(Message::ColumnSplitMove(position.x));
                        }
                        iced::Event::Mouse(MEvent::ButtonReleased(MButton::Left)) => {
                            self.col_drag = None;
                            return iced::Task::none();
                        }
                        _ => {}
                    }
                }
                // armed header press: travel past the threshold becomes
                // a header reorder drag; a plain release sorts (Windows
                // header semantics)
                if let Some((col, at)) = self.col_arm {
                    use iced::mouse::{Button as MButton, Event as MEvent};
                    match &e {
                        iced::Event::Mouse(MEvent::CursorMoved { position }) => {
                            let d = ((position.x - at.x).powi(2)
                                + (position.y - at.y).powi(2))
                            .sqrt();
                            if d >= crate::dnd::DRAG_THRESHOLD * self.dpi_multiplier() {
                                self.column_reorder_begin(col, at);
                            }
                        }
                        iced::Event::Mouse(MEvent::ButtonReleased(MButton::Left)) => {
                            self.col_arm = None;
                            return self.column_sort_release(col);
                        }
                        _ => {}
                    }
                }
                // column reorder drag: the dragged header follows the
                // cursor, the order commits on left release
                if self.col_reorder.is_some() {
                    use iced::mouse::{Button as MButton, Event as MEvent};
                    match &e {
                        iced::Event::Mouse(MEvent::CursorMoved { position }) => {
                            return self.column_reorder_move(position.x);
                        }
                        iced::Event::Mouse(MEvent::ButtonReleased(MButton::Left)) => {
                            return self.column_reorder_end();
                        }
                        _ => {}
                    }
                }
                // the column header's 75% press tint ends on release
                if self.col_pressed.is_some()
                    && matches!(
                        &e,
                        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                            iced::mouse::Button::Left
                        ))
                    )
                {
                    self.col_pressed = None;
                }
                if let iced::Event::Keyboard(iced::keyboard::Event::ModifiersChanged(m)) = &e {
                    let ctrl = m.control();
                    self.shift_held = m.shift();
                    self.alt_held = m.alt();
                    if !ctrl && self.ctrl_held {
                        // Ctrl released — reset the delta accumulator
                        self.zoom_acc = 0.0;
                        self.zoom_step_at = None;
                    }
                    self.ctrl_held = ctrl;
                    if self.dnd.active() {
                        // modifier-driven action switch (Copy/Move/Link)
                        self.dnd.set_modifiers(ctrl, self.shift_held, self.alt_held);
                        self.status = self.dnd.feedback();
                        self.refresh_wayland_visual();
                    }
                    return iced::Task::none();
                }
                // address edit mode: a press outside the address bar
                // discards the edits (a press on the bar keeps them)
                if matches!(
                    e,
                    iced::Event::Mouse(iced::mouse::Event::ButtonPressed(
                        iced::mouse::Button::Left
                    ))
                ) {
                    if self.address_edit.is_some()
                        && !crate::navigation::bar_rect(self).contains(self.cursor)
                    {
                        self.address_edit = None;
                    }
                    if self.search_active
                        && !crate::navigation::search_rect(self).contains(self.cursor)
                    {
                        self.search_active = false;
                    }
                }
                if let Some(m) = self.key_message(&e) {
                    return self.update(m);
                }
                iced::Task::none()
            }
            Message::BeginBarSplit => {
                self.bar_split = true;
                iced::Task::none()
            }
            Message::BeginPaneSplit => {
                self.pane_split = true;
                iced::Task::none()
            }
            Message::BeginNavSplit => {
                self.nav_split = true;
                iced::Task::none()
            }
            // the rubber band owns the pointer during the drag: no
            // hover chrome on the splitter, nav lists, or breadcrumbs
            Message::SplitterHover(h) => {
                if self.marquee.is_none() {
                    self.splitter_hover = h;
                }
                iced::Task::none()
            }
            Message::BackListHover(h) => {
                if self.marquee.is_none() {
                    self.back_list_hover = h;
                }
                iced::Task::none()
            }
            Message::RightListHover(h) => {
                if self.marquee.is_none() {
                    self.right_list_hover = h;
                }
                iced::Task::none()
            }
            Message::CrumbHoverEnter { group, arrow } => {
                if self.marquee.is_none() && self.crumb_hover != Some((group, arrow)) {
                    self.crumb_hover = Some((group, arrow));
                }
                iced::Task::none()
            }
            Message::CrumbHoverExit { group, arrow } => {
                // moving into the neighboring member fires its enter
                // first; only clear when this member is still hovered
                if self.marquee.is_none() && self.crumb_hover == Some((group, arrow)) {
                    self.crumb_hover = None;
                }
                iced::Task::none()
            }
            Message::CrumbArrow(i) => {
                // list the segment's subfolders on the fs worker (VFS:
                // archives list like folders), then open the dropdown
                // (the BarListed event)
                let prefix = crate::navigation::prefix_of(&self.cwd, i);
                self.bar_listing = Some(prefix.clone());
                self.sched.send(Job::BarList(prefix));
                iced::Task::none()
            }
            Message::HistoryMenu => {
                self.history_menu(crate::menu::BarMenuKind::History);
                iced::Task::none()
            }
            Message::SelectorMenu => {
                // in edit mode the selector drops down while the edits
                // stay alive (the border blue goes with the open menu)
                self.history_menu(crate::menu::BarMenuKind::Selector);
                iced::Task::none()
            }
            Message::AddressEditStart => {
                if self.address_edit.is_none() {
                    self.address_edit = Some(self.cwd.to_string_lossy().into_owned());
                    let id = iced::widget::Id::new(ADDRESS_INPUT_ID);
                    return iced::Task::batch([
                        iced::widget::operation::focus(id.clone()),
                        iced::widget::operation::text_input::select_all(id),
                    ]);
                }
                iced::Task::none()
            }
            Message::AddressEditInput(s) => {
                if let Some(buf) = &mut self.address_edit {
                    *buf = s;
                }
                iced::Task::none()
            }
            Message::AddressEditSubmit => {
                if let Some(buf) = self.address_edit.take() {
                    let t = buf.trim();
                    if !t.is_empty() {
                        let p = PathBuf::from(t);
                        // relative input resolves against the cwd
                        let p = if p.is_absolute() { p } else { self.cwd.join(p) };
                        return self.navigate(p);
                    }
                }
                iced::Task::none()
            }
            Message::CancelAddressEdit => {
                self.address_edit = None;
                iced::Task::none()
            }
            Message::SearchEditStart => {
                if !self.search_active {
                    self.search_active = true;
                    let id = iced::widget::Id::new(SEARCH_INPUT_ID);
                    return iced::widget::operation::focus(id);
                }
                iced::Task::none()
            }
            Message::SearchInput(s) => {
                self.search_text = s;
                iced::Task::none()
            }
            Message::SearchSubmit => {
                let q = self.search_text.clone();
                self.start_search(q);
                iced::Task::none()
            }
            // Escape: first leave the search box, then close the results
            // Escape: leave the box and stop a running search (results
            // stay); once nothing runs, the next Escape closes the results
            Message::CancelSearch => {
                if self.search_active {
                    self.search_active = false;
                    self.halt_search();
                } else if !self.halt_search() {
                    self.search_text.clear();
                    self.stop_search(true);
                }
                iced::Task::none()
            }
            Message::HaltSearch => {
                self.halt_search();
                iced::Task::none()
            }
            Message::StopSearch => {
                self.search_active = false;
                self.search_text.clear();
                self.stop_search(true);
                iced::Task::none()
            }
            Message::BarSplitMove(x) => {
                let (_, fr, _, fl) =
                    crate::border::frame_insets_pub(self.self_border, self.frame_style, self.maximized);
                let content_w = (self.win_w - fl - fr).max(320.0);
                // search right edge sits at content_w - 12 (band padding);
                // the splitter (12px) hugs the search left edge, so its
                // center is 6px left of it -> offset 12 + 6 = 18
                let search_w =
                    (content_w - (x - fl) - 18.0).clamp(120.0, (content_w - 280.0).max(120.0));
                self.search_share = (search_w / content_w).clamp(0.08, 0.6);
                iced::Task::none()
            }
            Message::PaneSplitMove(x) => {
                // the pane's right edge is the content area's right edge
                let (_, fr, _, _) =
                    crate::border::frame_insets_pub(self.self_border, self.frame_style, self.maximized);
                let content_w = (self.win_w - fr).max(160.0);
                self.pane_width = crate::pane::clamped(content_w - x, content_w);
                iced::Task::none()
            }
            Message::NavSplitMove(x) => {
                let (_, fr, _, fl) =
                    crate::border::frame_insets_pub(self.self_border, self.frame_style, self.maximized);
                let content_w = self.win_w - fl - fr;
                self.nav_width = (x - fl).clamp(MIN_NAV_W, (content_w * 0.5).max(MIN_NAV_W));
                iced::Task::none()
            }
            Message::NavScrolled { y, height } => {
                self.nav.viewport_h = height;
                // correct any offset that is not a whole row multiple
                // (e.g. the scrollable clamping after the tree shrank);
                // the correction never exceeds max_scroll, so it cannot
                // re-trigger a clamp
                let line = self.ribbon.metrics().1.max(1.0);
                let max_scroll = (crate::nav_pane::content_height(self) - height).max(0.0);
                let snapped =
                    ((y / line).round() * line).clamp(0.0, (max_scroll / line).floor() * line);
                if (snapped - y).abs() > 0.5 {
                    self.nav.scroll_y = snapped;
                    return iced::widget::operation::scrollable::scroll_to(
                        crate::nav_pane::nav_scrollable_id(),
                        iced::widget::operation::scrollable::AbsoluteOffset {
                            x: None,
                            y: Some(snapped),
                        },
                        iced::widget::operation::Animation::Instant,
                    );
                }
                self.nav.scroll_y = y;
                iced::Task::none()
            }
            Message::FileAreaResized(_w, h) => {
                self.viewport_h = h;
                iced::Task::none()
            }
            Message::NavAreaResized(_w, h) => {
                self.nav.viewport_h = h;
                iced::Task::none()
            }
            Message::FsEvent(ev) => {
                // a nav listing finished (or volumes arrived) while the
                // tree reveal was waiting for data: re-run it now
                let pending = match &ev {
                    FsEvent::Listed { result, .. } => self.request_reveal && result.is_ok(),
                    FsEvent::Volumes(_) => self.request_reveal,
                    _ => false,
                };
                let task = self.handle_fs_event(ev);
                if pending {
                    return iced::Task::batch([task, self.nav_reveal_cwd()]);
                }
                task
            }
        }
    }
}

/// Re-encode a rotated image with the codec matching its extension.
/// `DynamicImage::save` dispatches over every format compiled into the
/// `image` crate — resvg pulls it with default features (avif, exr,
/// tiff, ...), so the generic save statically drags ~2 MiB of unused
/// encoders (rav1e et al.) into the binary. Explicit codecs keep the
/// rotate feature limited to the formats the app actually supports.
fn encode_image(img: &image::DynamicImage, path: &Path) -> Result<(), String> {
    use image::codecs::{bmp::BmpEncoder, gif::GifEncoder, jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder};
    use image::{ExtendedColorType, ImageEncoder};

    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let mut f = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let err = |e: image::ImageError| format!("{}: {e}", path.display());
    let (w, h) = (img.width(), img.height());
    // jpeg/gif/webp/bmp are 8-bit only: convert 16-bit/float sources down
    match ext.as_str() {
        "jpg" | "jpeg" => {
            let (buf, color) = if img.color().has_color() {
                (img.to_rgb8().into_raw(), ExtendedColorType::Rgb8)
            } else {
                (img.to_luma8().into_raw(), ExtendedColorType::L8)
            };
            JpegEncoder::new(&mut f).encode(&buf, w, h, color).map_err(err)
        }
        // png keeps the source layout (incl. alpha and 16-bit channel)
        "png" => PngEncoder::new(&mut f).write_image(img.as_bytes(), w, h, img.color().into()).map_err(err),
        "webp" => {
            let color = img.color();
            let (buf, color) = if color.has_alpha() {
                (img.to_rgba8().into_raw(), ExtendedColorType::Rgba8)
            } else if color.has_color() {
                (img.to_rgb8().into_raw(), ExtendedColorType::Rgb8)
            } else {
                (img.to_luma8().into_raw(), ExtendedColorType::L8)
            };
            WebPEncoder::new_lossless(&mut f).encode(&buf, w, h, color).map_err(err)
        }
        "gif" => {
            let (buf, color) = if img.color().has_alpha() {
                (img.to_rgba8().into_raw(), ExtendedColorType::Rgba8)
            } else {
                (img.to_rgb8().into_raw(), ExtendedColorType::Rgb8)
            };
            GifEncoder::new(&mut f).encode(&buf, w, h, color).map_err(err)
        }
        "bmp" => {
            let (buf, color) = if img.color().has_alpha() {
                (img.to_rgba8().into_raw(), ExtendedColorType::Rgba8)
            } else if img.color().has_color() {
                (img.to_rgb8().into_raw(), ExtendedColorType::Rgb8)
            } else {
                (img.to_luma8().into_raw(), ExtendedColorType::L8)
            };
            BmpEncoder::new(&mut f).encode(&buf, w, h, color).map_err(err)
        }
        _ => Err(format!("{}: rotation is not supported for this format", path.display())),
    }
}

/// Initial directory fallback: `$HOME` on unix, `%USERPROFILE%` on
/// Windows (wine exports both; `/` is the last-resort root).
fn home_dir() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
    #[cfg(not(unix))]
    {
        std::env::var_os("USERPROFILE").map(PathBuf::from)
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;

    /// Navigate without caring about the returned task (tests only
    /// assert the stack/cwd bookkeeping).
    fn nav(e: &mut Explorer, p: &str) {
        let _ = e.navigate(PathBuf::from(p));
    }

    #[test]
    fn history_pick_rewinds_and_replays_chronology() {
        let mut e = Explorer::new();
        e.cwd = PathBuf::from("/a");
        nav(&mut e, "/b");
        nav(&mut e, "/c");
        nav(&mut e, "/d");
        // back=[/a,/b,/c], cwd=/d, forward=[]
        let _ = e.history_nav(PathBuf::from("/b"));
        assert_eq!(e.cwd, PathBuf::from("/b"));
        assert_eq!(e.back, vec![PathBuf::from("/a")]);
        // forward: pop -> /c, then /d (chronology /b -> /c -> /d)
        assert_eq!(e.forward, vec![PathBuf::from("/d"), PathBuf::from("/c")]);

        // picking a forward entry replays through the in-between ones
        let _ = e.history_nav(PathBuf::from("/d"));
        assert_eq!(e.cwd, PathBuf::from("/d"));
        assert_eq!(
            e.back,
            vec![
                PathBuf::from("/a"),
                PathBuf::from("/b"),
                PathBuf::from("/c")
            ]
        );
        assert!(e.forward.is_empty());
    }

    #[test]
    fn history_pick_forward_keeps_later_entries() {
        let mut e = Explorer::new();
        e.cwd = PathBuf::from("/a");
        nav(&mut e, "/b");
        nav(&mut e, "/c");
        // chronology /a -> /b -> /c; go back once: cwd=/b, forward=[/c]
        let _ = e.update(Message::Back);
        // pick the next entry itself: no-op-ish, stacks unchanged
        let _ = e.history_nav(PathBuf::from("/c"));
        assert_eq!(e.cwd, PathBuf::from("/c"));
        assert_eq!(e.back, vec![PathBuf::from("/a"), PathBuf::from("/b")]);
        assert!(e.forward.is_empty());
    }

    #[test]
    fn history_stack_capped() {
        let mut stack = Vec::new();
        for i in 0..25 {
            push_history(&mut stack, PathBuf::from(format!("/p{i}")));
        }
        assert_eq!(stack.len(), HISTORY_MAX);
        // the oldest five fell off
        assert_eq!(stack.first(), Some(&PathBuf::from("/p5")));
        assert_eq!(stack.last(), Some(&PathBuf::from("/p24")));
    }
}
