//! A Rust/iced implementation of the Windows Ribbon Framework API.
//!
//! The ribbon is declared in YAML and loaded with [`RibbonFramework::load_ui`].
//! [`widget::Ribbon`] is the iced widget; applications provide command handlers,
//! fonts, timing, and optional named-image resolution at the integration boundary.

pub mod collection;
pub mod enums;
pub mod framework;
pub mod icons;
pub mod image;
pub mod menu;
pub mod prop;
pub mod spec;
pub mod theme;
pub mod widget;
pub mod window;

#[cfg(test)]
mod framework_tests;

pub use collection::{OnCollectionChanged, UiCollection};
pub use enums::*;
pub use framework::{
    CommandHandler, ContextualUi, NativePopupRequest, RibbonError, RibbonEvent, RibbonFramework,
    RibbonView, UiApplication,
};
pub use image::{IconHandle, UiImage};
pub use prop::{FontProps, PropertyKey, PropertySet, PropValue, SimplePropertySet};
pub use spec::{
    AppMenuSpec, ControlSpec, CtrlSize, GroupSpec, MenuItemSpec, QatSpec, RibbonSpec, TabSpec,
};
pub use theme::{ContextualColor, Theme, hsb_to_rgb};
pub use widget::FontSizes;
pub use window::{ContextualBlock, FrameStyle, Win81Theme, WindowTheme};

pub type Result<T> = std::result::Result<T, RibbonError>;
