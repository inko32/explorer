//! Explorer adapter for `iced-ribbon`'s self-drawn window chrome.

use iced::{Color, Element};

use crate::model::{Explorer, Message};
use crate::ui_common::{icon, skin};

pub use iced_ribbon::window::{FrameStyle, ResizeDir};
use iced_ribbon::window::{self, Events, QatButton, Titlebar, WindowTheme};

fn events() -> Events<Message> {
    Events {
        start_resize: Message::StartResize,
        caption_hover: Message::CaptionHover,
        minimize: Message::Minimize,
        maximize: Message::Maximize,
        close: Message::Close,
        titlebar_press: Message::TitlebarPress,
        titlebar_double_click: Message::TitlebarDoubleClick,
        block_press: Message::BlockPress,
        qat_command: |command| {
            Message::Ribbon(crate::ribbon::RibbonEvent::Execute {
                command,
                verb: crate::ribbon::enums::ExecutionVerb::Execute,
                key: None,
                value: None,
            })
        },
        toggle_qat_dock: Message::ToggleQatDock,
        cursor_at: Message::CursorAt,
    }
}

fn window_theme(skin: skin::Skin) -> WindowTheme {
    WindowTheme {
        accent: skin.accent,
        accent_dark: skin.accent_dark,
        close_idle: skin.close_idle,
        close_hover: skin.close_hover,
        close_pressed: skin.close_pressed,
        title_text: skin.title_text,
        glass_ghost: skin.glass_ghost,
        glass_sheen: skin.glass_sheen,
        win81: *win81::theme(),
    }
}

pub fn frame_insets_pub(
    self_border: bool,
    style: FrameStyle,
    maximized: bool,
) -> (f32, f32, f32, f32) {
    window::frame_insets(self_border, style, maximized, crate::theme::border_w(1.0))
}

pub(crate) fn frame_insets(state: &Explorer) -> (f32, f32, f32, f32) {
    frame_insets_pub(state.self_border, state.frame_style, state.maximized)
}

pub(crate) fn caption_overlay(state: &Explorer, skin: skin::Skin) -> Element<'static, Message> {
    window::caption_overlay(
        state.frame_style,
        state.maximized,
        state.cap_hover,
        crate::theme::border_w(1.0),
        window_theme(skin),
        &events(),
    )
}

pub(crate) fn resize_frame(margin: f32, top_zones: bool) -> Element<'static, Message> {
    window::resize_frame(margin, top_zones, &events())
}

pub(crate) fn titlebar_h(style: FrameStyle, maximized: bool) -> f32 {
    window::titlebar_h(style, maximized, crate::theme::border_w(1.0))
}

fn ribbon_visible(state: &Explorer) -> bool {
    let (_, fr, _, fl) = frame_insets(state);
    state.win_w - fl - fr >= state.ribbon.sacrifice().0 * state.dpi_multiplier()
}

pub(crate) fn contextual_extenders(state: &Explorer) -> Vec<(f32, f32, Color)> {
    let (_, _, _, fl) = frame_insets(state);
    window::contextual_extenders(
        fl,
        ribbon_visible(state),
        state.ribbon.framework().view().selected_tab(),
        &state.ribbon.contextual_blocks(),
    )
}

pub(crate) fn titlebar(state: &Explorer, skin: skin::Skin) -> Element<'static, Message> {
    let ribbon_visible = ribbon_visible(state);
    let qat_buttons = state
        .ribbon
        .qat_buttons()
        .into_iter()
        .map(|(command, icon_name, _)| QatButton {
            command,
            icon: crate::icon::view(&icon_name, 16.0, &skin),
        })
        .collect();
    let title_size = if state.frame_style == FrameStyle::Win81 {
        win81::theme().title_size()
    } else {
        state.fonts.titlebar.title
    };
    window::titlebar(
        Titlebar {
            self_border: state.self_border,
            style: state.frame_style,
            maximized: state.maximized,
            window_width: state.win_w,
            border_width: crate::theme::border_w(1.0),
            ribbon_visible,
            qat_visible: ribbon_visible && state.ribbon.qat_docked_top(),
            qat_buttons,
            qat_toggle_icon: icon("chevron_down", 10.0, skin),
            location_icon: icon(state.location_icon(), 16.0, skin),
            title: state.title(),
            title_size,
            title_base_size: state.fonts.titlebar.title,
            block_size: state.fonts.titlebar.block,
            blocks: state.ribbon.contextual_blocks(),
            selected_tab: state.ribbon.framework().view().selected_tab(),
            theme: window_theme(skin),
        },
        &events(),
    )
}

pub(crate) fn frame<'a>(
    state: &Explorer,
    skin: skin::Skin,
    content: Element<'a, Message>,
) -> Element<'a, Message> {
    let titlebar_element = (state.self_border
        && state.frame_style == FrameStyle::Win81
        && !state.maximized)
        .then(|| titlebar(state, skin));
    window::frame(window::Frame {
        self_border: state.self_border,
        style: state.frame_style,
        maximized: state.maximized,
        window_size: iced::Size::new(state.win_w, state.win_h),
        border_width: crate::theme::border_w(1.0),
        content,
        titlebar: titlebar_element,
        contextual_extenders: if state.self_border {
            contextual_extenders(state)
        } else {
            Vec::new()
        },
        theme: window_theme(skin),
    })
}

/// Explorer-owned Win8.1 YAML loading; the reusable values live in
/// `iced_ribbon::window::Win81Theme`.
pub(crate) mod win81 {
    use iced::Color;
    use iced_ribbon::window::Win81Theme;

    const THEME_EMBEDDED: &str = include_str!("../assets/win81theme.yaml");

    #[derive(serde::Deserialize)]
    #[serde(default)]
    struct Config {
        border_opacity: f32,
        window_accent: crate::theme::Hex,
        outline: crate::theme::Hex,
        close_idle: crate::theme::Hex,
        close_hover: crate::theme::Hex,
        close_pressed: crate::theme::Hex,
        close_glyph: crate::theme::Hex,
        glyph_idle: crate::theme::Hex,
        glyph_hover: crate::theme::Hex,
        hover_bg: crate::theme::Hex,
        hover_pressed: crate::theme::Hex,
        title_size: f32,
    }

    impl Default for Config {
        fn default() -> Self {
            fn hex(v: u32) -> crate::theme::Hex {
                crate::theme::Hex(Color::from_rgb8(
                    (v >> 16) as u8,
                    (v >> 8) as u8,
                    v as u8,
                ))
            }
            let mut hover_pressed = hex(0x3665b3);
            hover_pressed.0.a *= 0.7;
            Self {
                border_opacity: 0.9,
                window_accent: hex(0x5a83bb),
                outline: hex(0x45648f),
                close_idle: hex(0xc75050),
                close_hover: hex(0xe04343),
                close_pressed: hex(0xe04343),
                close_glyph: hex(0xffffff),
                glyph_idle: hex(0x000000),
                glyph_hover: hex(0xffffff),
                hover_bg: hex(0x3665b3),
                hover_pressed,
                title_size: 14.0,
>>>>>>> f8f142d (ribbon: extract iced-ribbon and unify menus and window chrome)
            }
        }
    }

    impl From<Config> for Win81Theme {
        fn from(c: Config) -> Self {
            Self {
                border_opacity: c.border_opacity,
                window_accent: c.window_accent.0,
                outline: c.outline.0,
                close_idle: c.close_idle.0,
                close_hover: c.close_hover.0,
                close_pressed: c.close_pressed.0,
                close_glyph: c.close_glyph.0,
                glyph_idle: c.glyph_idle.0,
                glyph_hover: c.glyph_hover.0,
                hover_bg: c.hover_bg.0,
                hover_pressed: c.hover_pressed.0,
                title_size: c.title_size,
            }
        }
    }

    pub fn theme() -> &'static Win81Theme {
        static THEME: std::sync::OnceLock<Win81Theme> = std::sync::OnceLock::new();
        THEME.get_or_init(|| {
            let user = crate::config::user_file("win81theme.yaml");
            if let Some(p) = user
                && let Ok(text) = std::fs::read_to_string(&p)
            {
                match serde_yaml::from_str::<Config>(&text) {
                    Ok(t) => return t.into(),
                    Err(e) => eprintln!("win81theme: ignoring {}: {e}", p.display()),
                }
            }
            serde_yaml::from_str::<Config>(THEME_EMBEDDED)
                .expect("embedded assets/win81theme.yaml must parse")
                .into()
        })
    }

    pub fn opacity() -> f32 {
        theme().opacity()
    }

    #[cfg(test)]
    mod tests {
        use super::{Config, THEME_EMBEDDED};

        #[test]
        fn embedded_win81theme_parses() {
            let t: Config = serde_yaml::from_str(THEME_EMBEDDED).unwrap();
            assert!((0.0..=1.0).contains(&t.border_opacity));
            assert!(t.title_size >= 1.0);
        }
    }
}
