//! Application state (MVU model) — pure logic, no widgets.
//!
//! Split by concern:
//! - [`message`]: the `Message` enum + the small UI-state enums
//! - [`explorer`]: the `Explorer` state, the `update` loop and the
//!   `handle` dispatcher (window chrome, layout, fs events)
//! - [`folder`]: folder-view logic (view steps, selection, marquee,
//!   item geometry, column drags)
//! - [`nav`]: the navigation tree cache (`NavTree`) + reveal/scroll
//! - [`menu`]: context menus
//! - [`dnd`]: the drag & drop lifecycle
//! - [`ops`]: file operations (clipboard, delete, rename)
//! - [`ribbon`]: the ribbon commanding layer (context, shell commands)
//! - [`dialog`]: modal dialogs (confirmations, conflicts, properties,
//!   open with)
//! - [`fsevents`]: applying worker results to the model
//! - [`keys`]: keyboard bindings and type-ahead
//! - [`props`]: the properties dialog
//! - [`search`]: recursive name search
//! - [`tip`]: hover info tips
//! - [`undo`]: undo / redo of file operations
//! - [`format`]: date/size/type label formatting helpers
//! - [`tests`]: end-to-end drag & drop tests through the MVU loop

pub(crate) mod dialog;
mod dnd;
mod explorer;
mod fsevents;
mod keys;
pub(crate) mod props;
mod search;
mod tip;
mod undo;
mod folder;
mod format;
mod menu;
mod message;
mod nav;
mod ops;
mod ribbon;
#[cfg(test)]
mod tests;

pub(crate) use folder::ColReorder;
pub use explorer::Explorer;
pub use format::{format_date, format_size, type_label};
pub use dialog::{Confirm, Dialog, DialogMsg};
pub use message::{FrameStyle, Kind, Message, NavSection, Pane, SortBy};
