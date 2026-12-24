//! Non-Unix stand-in for `popup_wayland.rs` (unix only). Off-Wayland
//! there is no xdg_popup side-channel, so none of the popup command
//! machinery is needed — only the GUI-side `PopupAnchor` data type,
//! which platform-independent code (`model/menu.rs`, `model/ribbon.rs`)
//! builds and passes to `dnd_wayland::Handle::open_popup` (a no-op in
//! the stub). Keep the enum in sync with the unix definition by hand;
//! it is plain data, no Wayland types.

/// Where an off-window popup is anchored, in app-logical window
/// coordinates. Fields are unread on non-unix (the stub's no-op
/// `open_popup` ignores the anchor), same vocabulary as the unix side.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub enum PopupAnchor {
    /// 1x1 point at the tracked pointer position (context menus).
    Pointer,
    /// Anchor rectangle (e.g. a ribbon button / collapsed group);
    /// the popup opens 1px below its bottom-left corner.
    Rect { x: f32, y: f32, w: f32, h: f32 },
}
