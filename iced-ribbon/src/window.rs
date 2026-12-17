//! Self-drawn Win8, Win8.1, and Win10 window chrome.
//!
//! The module owns frame geometry, caption buttons, title-bar layout, and
//! resize zones. Applications supply their own message type, icons, and colors.

use iced::Widget as _;
use iced::widget::{Space, button, container, mouse_area, row, stack, text};
use iced::{Color, Element, Length, Point, Size};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FrameStyle {
    Win8,
    Win10,
    Win81,
}

/// Application messages emitted by the reusable window chrome.
#[derive(Clone)]
pub struct Events<Message> {
    pub start_resize: fn(ResizeDir) -> Message,
    pub caption_hover: fn(u8, bool) -> Message,
    pub minimize: Message,
    pub maximize: Message,
    pub close: Message,
    pub titlebar_press: Message,
    pub titlebar_double_click: Message,
    pub block_press: fn(usize) -> Message,
    pub qat_command: fn(u32) -> Message,
    pub toggle_qat_dock: Message,
    pub cursor_at: fn(Point) -> Message,
}

/// Base colors shared by all frame styles, plus the Win8.1 chrome theme.
#[derive(Clone, Copy, Debug)]
pub struct WindowTheme {
    pub accent: Color,
    pub accent_dark: Color,
    pub close_idle: Color,
    pub close_hover: Color,
    pub close_pressed: Color,
    pub title_text: Color,
    pub glass_ghost: Color,
    pub glass_sheen: Color,
    pub win81: Win81Theme,
}

/// Colors and metrics for the Win8.1 frame. `serde(default)` permits partial
/// application configuration files while preserving the standard appearance.
#[derive(Clone, Copy, Debug)]
pub struct Win81Theme {
    pub border_opacity: f32,
    pub window_accent: Color,
    pub outline: Color,
    pub close_idle: Color,
    pub close_hover: Color,
    pub close_pressed: Color,
    pub close_glyph: Color,
    pub glyph_idle: Color,
    pub glyph_hover: Color,
    pub hover_bg: Color,
    pub hover_pressed: Color,
    pub title_size: f32,
}

impl Default for Win81Theme {
    fn default() -> Self {
        let mut hover_pressed = Color::from_rgb8(0x36, 0x65, 0xb3);
        hover_pressed.a *= 0.7;
        Self {
            border_opacity: 0.9,
            window_accent: Color::from_rgb8(0x5a, 0x83, 0xbb),
            outline: Color::from_rgb8(0x45, 0x64, 0x8f),
            close_idle: Color::from_rgb8(0xc7, 0x50, 0x50),
            close_hover: Color::from_rgb8(0xe0, 0x43, 0x43),
            close_pressed: Color::from_rgb8(0xe0, 0x43, 0x43),
            close_glyph: Color::WHITE,
            glyph_idle: Color::BLACK,
            glyph_hover: Color::WHITE,
            hover_bg: Color::from_rgb8(0x36, 0x65, 0xb3),
            hover_pressed,
            title_size: 14.0,
        }
    }
}

impl Win81Theme {
    pub fn opacity(self) -> f32 {
        self.border_opacity.clamp(0.0, 1.0)
    }

    pub fn title_size(self) -> f32 {
        self.title_size.max(1.0)
    }

    pub fn accent(self) -> Color {
        Color { a: self.opacity(), ..self.window_accent }
    }

    pub fn outline(self) -> Color {
        Color { a: self.opacity(), ..self.outline }
    }
}

/// A contextual tab-set block positioned above its ribbon tabs.
#[derive(Clone, Debug)]
pub struct ContextualBlock {
    pub label: String,
    pub color: Color,
    pub x: f32,
    pub w: f32,
    pub first_tab: usize,
    pub last_tab: usize,
}

pub struct QatButton<Message> {
    pub command: u32,
    pub icon: Element<'static, Message>,
}

/// Application-provided content and state needed to lay out a title bar.
pub struct Titlebar<Message> {
    pub self_border: bool,
    pub style: FrameStyle,
    pub maximized: bool,
    pub window_width: f32,
    pub border_width: f32,
    pub ribbon_visible: bool,
    pub qat_visible: bool,
    pub qat_buttons: Vec<QatButton<Message>>,
    pub qat_toggle_icon: Element<'static, Message>,
    pub location_icon: Element<'static, Message>,
    pub title: String,
    pub title_size: f32,
    pub title_base_size: f32,
    pub block_size: f32,
    pub blocks: Vec<ContextualBlock>,
    pub selected_tab: usize,
    pub theme: WindowTheme,
}

fn hex(c: Color) -> String {
    format!("#{:02x}{:02x}{:02x}", (c.r * 255.0) as u8, (c.g * 255.0) as u8, (c.b * 255.0) as u8)
}

fn bg(color: Color) -> impl Fn(&iced::Theme) -> container::Style + 'static {
    move |_| container::Style {
        background: Some(color.into()),
        ..Default::default()
    }
}

fn elide(s: &str, max_w: f32, per_char: f32) -> String {
    let w = s.chars().count() as f32 * per_char;
    if w <= max_w {
        return s.to_string();
    }
    let keep = ((max_w / per_char).max(1.0) as usize).saturating_sub(3);
    let take = keep / 2;
    let start: String = s.chars().take(take).collect();
    let tail: String = s
        .chars()
        .rev()
        .take(keep.saturating_sub(take))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("{}\u{2026}{}", start, tail)
}

/// Seed the application's cursor position on a press without capturing it.
/// The enclosing block handler still receives its activation message.
fn cursor_seed<'a, Message, W>(
    content: W,
    cursor_at: fn(Point) -> Message,
) -> Element<'a, Message>
where
    Message: Clone + 'a,
    W: iced::advanced::Widget<Message, iced::Theme, iced::Renderer> + 'a,
{
    struct CursorSeed<'a, Message> {
        content: Element<'a, Message>,
        cursor_at: fn(Point) -> Message,
    }

    impl<Message> iced::advanced::widget::Meta for CursorSeed<'_, Message> {}

    impl<'a, Message: Clone> iced::advanced::Widget<Message, iced::Theme, iced::Renderer>
        for CursorSeed<'a, Message>
    {
        fn size(&self) -> iced::Size<iced::Length> {
            self.content.size()
        }
        fn tag(&self) -> iced::advanced::widget::tree::Tag {
            self.content.tag()
        }
        fn state(&self) -> iced::advanced::widget::tree::State {
            self.content.state()
        }
        fn diff(&mut self, tree: &mut iced::advanced::widget::Tree) {
            self.content.diff(tree);
        }
        fn layout(
            &mut self,
            tree: &mut iced::advanced::widget::Tree,
            renderer: &iced::Renderer,
            limits: &iced::advanced::layout::Limits,
        ) {
            self.content.layout(tree, renderer, limits)
        }
        fn draw(
            &self,
            tree: &iced::advanced::widget::Tree,
            renderer: &mut iced::Renderer,
            theme: &iced::Theme,
            style: &iced::advanced::renderer::Style,
            layout: iced::advanced::Layout,
            cursor: iced::advanced::mouse::Cursor,
            viewport: &iced::Rectangle,
        ) {
            self.content.draw(tree, renderer, theme, style, layout, cursor, viewport);
        }
        fn operate(
            &mut self,
            tree: &mut iced::advanced::widget::Tree,
            layout: iced::advanced::Layout,
            viewport: &iced::Rectangle,
            renderer: &iced::Renderer,
            operation: &mut dyn iced::advanced::widget::Operation,
        ) {
            self.content.operate(tree, layout, viewport, renderer, operation);
        }
        fn update(
            &mut self,
            tree: &mut iced::advanced::widget::Tree,
            event: &iced::Event,
            layout: iced::advanced::Layout,
            cursor: iced::advanced::mouse::Cursor,
            renderer: &iced::Renderer,
            shell: &mut iced::advanced::Shell<'_, Message>,
            viewport: &iced::Rectangle,
        ) {
            self.content
                .update(tree, event, layout, cursor, renderer, shell, viewport);
            if matches!(
                event,
                iced::Event::Mouse(iced::mouse::Event::ButtonPressed(
                    iced::mouse::Button::Left | iced::mouse::Button::Right
                ))
            ) && !shell.is_event_captured()
                && let Some(p) = cursor.position_over(layout.bounds())
            {
                shell.publish((self.cursor_at)(p));
            }
        }
        fn mouse_interaction(
            &self,
            tree: &iced::advanced::widget::Tree,
            layout: iced::advanced::Layout,
            cursor: iced::advanced::mouse::Cursor,
            viewport: &iced::Rectangle,
            renderer: &iced::Renderer,
        ) -> iced::mouse::Interaction {
            self.content.mouse_interaction(tree, layout, cursor, viewport, renderer)
        }
        fn overlay<'b>(
            &'b mut self,
            tree: &'b mut iced::advanced::widget::Tree,
            layout: iced::advanced::Layout,
            renderer: &iced::Renderer,
            viewport: &iced::Rectangle,
            translation: iced::Vector,
            window: iced::Size,
        ) -> Vec<iced::advanced::overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
            self.content
                .overlay(tree, layout, renderer, viewport, translation, window)
        }
    }

    CursorSeed {
        content: content._boxed(),
        cursor_at,
    }
    .boxed()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ResizeDir {
    N,
    S,
    E,
    W,
    Ne,
    Nw,
    Se,
    Sw,
}

impl ResizeDir {
    pub fn direction(self) -> iced::window::Direction {
        use iced::window::Direction;
        match self {
            ResizeDir::N => Direction::North,
            ResizeDir::S => Direction::South,
            ResizeDir::E => Direction::East,
            ResizeDir::W => Direction::West,
            ResizeDir::Ne => Direction::NorthEast,
            ResizeDir::Nw => Direction::NorthWest,
            ResizeDir::Se => Direction::SouthEast,
            ResizeDir::Sw => Direction::SouthWest,
        }
    }

    fn cursor(self) -> iced::mouse::Interaction {
        use iced::mouse::Interaction;
        match self {
            ResizeDir::E | ResizeDir::W => Interaction::ResizingHorizontally,
            ResizeDir::N | ResizeDir::S => Interaction::ResizingVertically,
            ResizeDir::Ne | ResizeDir::Sw => Interaction::ResizingDiagonallyUp,
            ResizeDir::Nw | ResizeDir::Se => Interaction::ResizingDiagonallyDown,
        }
    }
}


/// An invisible resize zone aligned to one window edge/corner. The outer
/// container spans the whole window (transparent to events); only the inner
/// strip/corner reacts.
fn resize_zone<Message: Clone + 'static>(
    dir: ResizeDir,
    w: Length,
    h: Length,
    ax: Option<iced::Alignment>,
    ay: Option<iced::Alignment>,
    events: &Events<Message>,
) -> Element<'static, Message> {
    let zone = mouse_area(
        container(Space::new().width(w).height(h))
            .style(|_: &iced::Theme| container::Style::default()),
    )
    .interaction(dir.cursor())
    .on_press((events.start_resize)(dir));
    let mut c = container(zone).width(Length::Fill).height(Length::Fill);
    if let Some(x) = ax {
        c = c.align_x(x);
    }
    if let Some(y) = ay {
        c = c.align_y(y);
    }
    c.boxed()
}

/// Window frame (exposed border):
///  - Win8: 3px accent border at the window edge; content is inset 3px
///    (internal calculation follows the exposed outer border).
///  - Win10: single 1px dark border; content inset 1px.
///
/// Frame thickness (top, right, bottom, left). Win8: thin top, THICK
/// sides+bottom (the classic sizing border); Win10: 1px all around.
/// The internal content is inset by exactly these amounts - the "virtual
/// window" shrinks, the frame never covers content.
/// The frame's published insets (top, right, bottom, left) — the border
/// module's message to the internal layout: the available-space origin
/// and size for every non-frame widget (model splitter math, view layout,
/// menu anchors). Maximizer-aware: the maximized frame draws fewer
/// borders, so the available space grows.
pub fn frame_insets(
    self_border: bool,
    style: FrameStyle,
    maximized: bool,
    border_width: f32,
) -> (f32, f32, f32, f32) {
    if !self_border {
        return (0.0, 0.0, 0.0, 0.0);
    }
    match style {
        // Win8: the top stays a 1px hairline, but the thick sizing
        // border on the sides and bottom is ordinary UI geometry and
        // follows the DPI
        FrameStyle::Win8 => (border_width, 6.0, 6.0, 6.0),
        FrameStyle::Win10 => (border_width, border_width, border_width, border_width),
        // Win8.1: per side 1px outer outline +
        // 6px border + 1px inner outline. The 1px outlines keep a
        // constant physical width (never DPI-scaled, like every 1px
        // border in the app); the 6px border follows the DPI. The top
        // holds only the outer outline — the 29px title bar and the
        // top inner outline are content-level rows.
        FrameStyle::Win81 if !maximized => {
            (border_width, 6.0 + 2.0 * border_width, 6.0 + 2.0 * border_width, 6.0 + 2.0 * border_width)
        }
        // maximized: the outer outline, the 6px side/bottom border and
        // the side inner outlines are omitted — the available space
        // extends to the window edges on all four sides; only the 1px
        // inner outline under the 29px title bar remains (drawn at the
        // content level, not part of the insets)
        FrameStyle::Win81 => (0.0, 0.0, 0.0, 0.0),
    }
}

pub fn frame_color(style: FrameStyle, theme: &WindowTheme) -> Color {
    match style {
        FrameStyle::Win8 => theme.accent,
        FrameStyle::Win10 => theme.accent_dark,
        FrameStyle::Win81 => theme.accent,
    }
}

/// Inputs for composing a self-drawn frame around application content.
pub struct Frame<'a, Message> {
    pub self_border: bool,
    pub style: FrameStyle,
    pub maximized: bool,
    pub window_size: Size,
    pub border_width: f32,
    pub content: Element<'a, Message>,
    /// Separate title bar for a non-maximized Win8.1 frame, whose accent
    /// strips sit beside it. Other styles already include it in `content`.
    pub titlebar: Option<Element<'a, Message>>,
    pub contextual_extenders: Vec<(f32, f32, Color)>,
    pub theme: WindowTheme,
}

/// Compose the Win8, Win8.1, or Win10 frame around application content.
pub fn frame<'a, Message: Clone + 'static>(config: Frame<'a, Message>) -> Element<'a, Message> {
    if !config.self_border {
        return config.content;
    }
    let (ft, fr, fb, fl) = frame_insets(
        true,
        config.style,
        config.maximized,
        config.border_width,
    );
    match config.style {
        FrameStyle::Win8 => container(
            container(config.content)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(iced::Padding {
                    top: ft - 1.0,
                    right: fr - 1.0,
                    bottom: fb - 1.0,
                    left: fl - 1.0,
                })
                .style(bg(config.theme.accent)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(1.0)
        .style(bg(config.theme.accent_dark))
        .boxed(),
        FrameStyle::Win10 => container(config.content)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(iced::Padding {
                top: ft,
                right: fr,
                bottom: fb,
                left: fl,
            })
            .style(bg(frame_color(config.style, &config.theme)))
            .boxed(),
        FrameStyle::Win81 => {
            let outline_w = config.border_width;
            let strip = |y: f32, h: f32, l: f32, r: f32, c: Color| -> Element<'a, Message> {
                container(
                    container(Space::new().width(Length::Fill))
                        .width(Length::Fill)
                        .height(Length::Fixed(h))
                        .style(bg(c)),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(iced::Padding {
                    top: y,
                    right: r,
                    left: l,
                    ..Default::default()
                })
                .boxed()
            };
            let vstrip = |x: f32, w: f32, t: f32, b: f32, c: Color| -> Element<'a, Message> {
                container(
                    container(Space::new().height(Length::Fill))
                        .width(Length::Fixed(w))
                        .height(Length::Fill)
                        .style(bg(c)),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(iced::Padding {
                    left: x,
                    top: t,
                    bottom: b,
                    ..Default::default()
                })
                .boxed()
            };
            let framed: Element<'a, Message> = if config.maximized {
                container(config.content).width(Length::Fill).height(Length::Fill).boxed()
            } else {
                // Flattened strips ensure translucent frame regions are drawn
                // exactly once rather than compounding nested alpha layers.
                let side = 6.0;
                let o = outline_w;
                let h = config.window_size.height;
                let bar_bottom = ft + win81_bar_h(false);
                let titled = container(config.titlebar.unwrap_or_else(|| Space::new().boxed()))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .padding(iced::Padding {
                        top: ft,
                        right: fr,
                        left: fl,
                        ..Default::default()
                    });
                let body = container(config.content)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .padding(iced::Padding {
                        top: ft + titlebar_h(FrameStyle::Win81, false, config.border_width),
                        right: fr,
                        bottom: fb,
                        left: fl,
                    });
                stack![
                    titled,
                    body,
                    vstrip(0.0, o, o, o, config.theme.win81.outline()),
                    vstrip(config.window_size.width - o, o, o, o, config.theme.win81.outline()),
                    strip(0.0, o, 0.0, 0.0, config.theme.win81.outline()),
                    strip(h - o, o, 0.0, 0.0, config.theme.win81.outline()),
                    vstrip(o, side + o, ft, h - bar_bottom, config.theme.win81.accent()),
                    vstrip(
                        config.window_size.width - o - side - o,
                        side + o,
                        ft,
                        h - bar_bottom,
                        config.theme.win81.accent(),
                    ),
                    vstrip(o, side, bar_bottom, o + side, config.theme.win81.accent()),
                    vstrip(
                        config.window_size.width - o - side,
                        side,
                        bar_bottom,
                        o + side,
                        config.theme.win81.accent(),
                    ),
                    strip(h - o - side, side, o, o, config.theme.win81.accent()),
                    vstrip(o + side, o, bar_bottom, fb - o, config.theme.win81.outline()),
                    vstrip(
                        config.window_size.width - o - side - o,
                        o,
                        bar_bottom,
                        fb - o,
                        config.theme.win81.outline(),
                    ),
                    strip(h - fb, o, o + side + o, o + side + o, config.theme.win81.outline()),
                ]
                .boxed()
            };
            let (line_y, line_l, line_r) = if config.maximized {
                (win81_bar_h(true), 0.0, 0.0)
            } else {
                (ft + win81_bar_h(false), fl, fr)
            };
            let mut layers = vec![
                strip(line_y, outline_w, line_l, line_r, config.theme.win81.outline()),
                framed,
            ];
            if !config.maximized {
                for (x, w, color) in config.contextual_extenders {
                    layers.push(strip(
                        line_y,
                        outline_w,
                        x,
                        config.window_size.width - x - w,
                        color,
                    ));
                }
            }
            iced::widget::Stack::with_children(layers).boxed()
        }
    }
}

// ---------------------------------------------------------------------------
// caption glyphs
//
// The ONLY hard-coded icons in the app (the D14 exception): the caption
// buttons are window chrome — they follow the frame style and the
// title-bar colors, not the icon pack (a Breeze user still gets the
// Win8/Win10 frame buttons). Every other icon resolves through the
// icon registry.

/// One caption button in both frame variants. The Win8 glyphs are drawn
/// pixel-per-pixel from a real Win8 capture (ratios against the 21px
/// button height, rendered in a 16-unit box); `{title}` is the title-bar
/// text color (dark on the light-blue Win8 bar). The Win10 glyphs are
/// white on the dark title bar.
struct CaptionGlyph {
    /// Win8 frame; `{title}` = title-bar text color.
    win8: &'static str,
    /// Win10 frame (white on the title bar).
    win10: &'static str,
}

/// `_` `[]` `X` — index-parallel to the caption button row in
/// [`caption_overlay`].
static CAPTION_GLYPHS: [CaptionGlyph; 3] = [
    CaptionGlyph {
        // minimize: 7.3 x 2.1 px low bar
        win8: "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'>\
               <rect x='3.5' y='11.4' width='9' height='2.6' fill='{title}'/></svg>",
        win10: "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'>\
                <line x1='3' y1='8' x2='13' y2='8' stroke='#ffffff' stroke-width='1.4'/></svg>",
    },
    CaptionGlyph {
        // maximize: 10.5 x 8.4 px outline, top bar 2.1 px, sides/bottom
        // 1.05 px (a mini window with a thicker title bar)
        win8: "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'>\
               <rect x='1.55' y='2.85' width='12.9' height='2.6' fill='{title}'/>\
               <rect x='1.55' y='2.85' width='1.3' height='10.35' fill='{title}'/>\
               <rect x='13.15' y='2.85' width='1.3' height='10.35' fill='{title}'/>\
               <rect x='1.55' y='11.9' width='12.9' height='1.3' fill='{title}'/></svg>",
        win10: "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'>\
                <rect x='3' y='3' width='10' height='10' fill='none' stroke='#ffffff' stroke-width='1.4'/></svg>",
    },
    CaptionGlyph {
        // close: 8.4 x 7.3 px, stroke 2.1, flat butt ends cut short of
        // the corners (win10: thinner X)
        win8: "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'>\
               <line x1='2.85' y1='3.5' x2='13.15' y2='12.55' stroke='#ffffff' stroke-width='2.6'/>\
               <line x1='13.15' y1='3.5' x2='2.85' y2='12.55' stroke='#ffffff' stroke-width='2.6'/></svg>",
        win10: "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'>\
                <line x1='3.5' y1='3.5' x2='12.5' y2='12.5' stroke='#ffffff' stroke-width='1.5'/>\
                <line x1='12.5' y1='3.5' x2='3.5' y2='12.5' stroke='#ffffff' stroke-width='1.5'/></svg>",
    },
];

/// Win8.1 frame chrome (colors + border opacity), owned by
/// win81theme.yaml — a user copy at ~/.config/explorer/win81theme.yaml
/// overrides the embedded one (same pattern as theme.yaml). The
/// defaults are the "colour for example" set; every
/// key falls back to its default, so a partial override file works.
/// Win8.1 caption glyphs: proper stroke paths in a
/// viewBox spanning the WHOLE button area (25x20 / 45x20), so the glyphs
/// keep the exact measured centering (e.g. 8+8+9 = 25px for the
/// minimize glyph). `{glyph}` = the minimize/maximize fill color (black at
/// rest, white on hover — the close glyph is always white per the spec).
static CAPTION_GLYPHS_81: [&str; 4] = [
    // minimize: solid 8x2 bar (the bottom two rows of the 8x8 glyph)
    "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 25 20'>\
     <rect x='8.5' y='12' width='8' height='2' fill='{glyph}'/></svg>",
    // maximize (normal): 10x8 outline — 2px top bar, 1px sides/bottom,
    // one even-odd path (outer rect minus the hollow interior)
    "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 25 20'>\
     <path fill='{glyph}' fill-rule='evenodd' d='M8 6 H18 V14 H8 Z M9 8 H17 V13 H9 Z'/></svg>",
    // close: 8x7 X, 2px strokes with square caps (solid connecting
    // squares at the corners, no gaps); the stroke takes {glyph} (the
    // close glyph color, white by default)
    "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 45 20'>\
     <line x1='18.5' y1='6.5' x2='26.5' y2='13.5' stroke='{glyph}' stroke-width='2' stroke-linecap='square'/>\
     <line x1='26.5' y1='6.5' x2='18.5' y2='13.5' stroke='{glyph}' stroke-width='2' stroke-linecap='square'/></svg>",
    // maximize (maximized window): 10x10 restore glyph — the back window
    // as one L-shaped path (top bar + right column), the front window as
    // an even-odd outline
    "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 25 20'>\
     <path fill='{glyph}' d='M9.5 5 H18.5 V15 H17.5 V6 H9.5 Z'/>\
     <path fill='{glyph}' fill-rule='evenodd' d='M7.5 7 H15.5 V15 H7.5 Z M8.5 9 H14.5 V14 H8.5 Z'/></svg>",
];

/// Render a caption glyph for the frame style: `{title}` takes the
/// title-bar text color (Win8); `{glyph}` takes the button's glyph color
/// (Win8.1 min/max: black at rest, white on hover — the close glyph takes
/// win81theme.yaml `close_glyph`). Templates without tokens (Win10) are
/// white as authored.
fn caption_svg(
    template: &'static str,
    theme: WindowTheme,
    glyph: Color,
) -> iced::widget::svg::Handle {
    let mut doc = template.replace("{glyph}", &hex(glyph));
    if doc.contains("{title}") {
        doc = doc.replace("{title}", &hex(theme.title_text));
    }
    iced::widget::svg::Handle::from_memory(doc.into_bytes())
}

/// Caption buttons (_ [] X) as an overlay at the window's top-right corner:
/// they contact the top edge (Win8: over the frame) and the right edge.
/// Win8: min/max width = 60% of close width, short (20px), thin glyphs.
/// Win10: uniform 46px, nearly full title-bar height.
pub fn caption_overlay<Message: Clone + 'static>(
    style: FrameStyle,
    maximized: bool,
    cap_hover: u8,
    border_width: f32,
    theme: WindowTheme,
    events: &Events<Message>,
) -> Element<'static, Message> {
    // Pixel ratios from the real Win8 capture (/tmp/user-win8cap.png):
    // buttons hang below the top frame (y=2), height 21 = 69% of the 30px
    // title bar; adjacent, no gaps; min/max w = 1.33x h, close w = 2.24x h;
    // glyph baseline at ~70% of the button height.
    let outline = border_width;
    let (mw, cw, h, glyph, y, right_pad) = match style {
        FrameStyle::Win8 => (28.0, 47.0, 21.0, 13.0, 1.0, 6.0),
        FrameStyle::Win10 => (46.0, 46.0, 29.0, 15.0, 1.0, 1.0),
        // (measured at 100% dpi): 20px buttons just
        // below the 1px outer outline; 6px in front of the right inner
        // outline; 25/25/45 widths with 1px (never DPI-scaled) gaps.
        // The Win8.1 SVGs span the whole button area (their viewBox
        // bakes in the exact glyph centering).
        // maximized: the outer outline is omitted (buttons shift up to
        // y=0) and the buttons shift right 3px (half the side width),
        // leaving 3px + the 1px outline in front of them
        FrameStyle::Win81 if maximized => {
            (25.0, 45.0, 20.0, 20.0, 0.0, 3.0 + outline)
        }
        FrameStyle::Win81 => (25.0, 45.0, 20.0, 20.0, outline, 6.0 + outline),
    };
    let glyphs: [&'static str; 3] = match style {
        FrameStyle::Win8 => [
            CAPTION_GLYPHS[0].win8,
            CAPTION_GLYPHS[1].win8,
            CAPTION_GLYPHS[2].win8,
        ],
        FrameStyle::Win10 => [
            CAPTION_GLYPHS[0].win10,
            CAPTION_GLYPHS[1].win10,
            CAPTION_GLYPHS[2].win10,
        ],
        FrameStyle::Win81 => [
            CAPTION_GLYPHS_81[0],
            // the maximize button shows the restore glyph on a
            // maximized window
            if maximized {
                CAPTION_GLYPHS_81[3]
            } else {
                CAPTION_GLYPHS_81[1]
            },
            CAPTION_GLYPHS_81[2],
        ],
    };
    // glyph bottoms share one baseline at ~70% of the button height
    let one = move |glyph_tpl: &'static str,
                    w: f32,
                    msg: Message,
                    hover_bg: Color,
                    pressed_bg: Color,
                    close_hover: Color,
                    close_pressed: Color,
                    solid: bool,
                    glyph_color: Color,
                    hover_bit: Option<u8>|
          -> Element<'static, Message> {
        // at-rest background: Win8 buttons are opaque (titlebar blue /
        // close red) so the frame's top edge never shows through them;
        // Win10 shows the accent bar through; the Win8.1 close button is
        // red at rest from the configured Win8.1 colors
        let rest: Option<Color> = match (style, solid) {
            (FrameStyle::Win8, true) => Some(theme.close_idle),
            (FrameStyle::Win8, false) => Some(theme.accent),
            (FrameStyle::Win10, _) => None,
            (FrameStyle::Win81, true) => Some(theme.win81.close_idle),
            (FrameStyle::Win81, false) => None,
        };
        let blend_white = |c: Color, a: f32| Color {
            r: c.r + (1.0 - c.r) * a,
            g: c.g + (1.0 - c.g) * a,
            b: c.b + (1.0 - c.b) * a,
            a: 1.0,
        };
        // Win8.1: the svg covers the whole button; otherwise a centered
        // square glyph box
        let (gw, gh) = if style == FrameStyle::Win81 {
            (w, h)
        } else {
            (glyph, glyph)
        };
        // maximized Win8.1 close button: the space between the
        // button and the window edge (the 3px shift + outline) belongs
        // to it — the hit area extends to the corner, the glyph stays.
        // A maximized window can't be edge-resized, so the corner
        // hotspot is the close hover instead (like real Windows).
        let hit_extra = if style == FrameStyle::Win81 && solid && maximized {
            right_pad
        } else {
            0.0
        };
        let hit_w = w + hit_extra;
        let mut content = container(
            iced::widget::svg(caption_svg(glyph_tpl, theme, glyph_color))
                .width(Length::Fixed(gw))
                .height(Length::Fixed(gh)),
        )
        .width(Length::Fixed(hit_w))
        .height(Length::Fixed(h))
        .center_y(Length::Fixed(hit_w));
        content = if hit_extra > 0.0 {
            content.align_x(iced::Alignment::Start)
        } else {
            content.center_x(Length::Fixed(hit_w))
        };
        let btn = button(content)
        .width(Length::Fixed(hit_w))
        .height(Length::Fixed(h))
        .padding(0)
        .style(move |_t, status| button::Style {
            background: match (solid, status) {
                (true, button::Status::Hovered) => Some(close_hover.into()),
                (true, button::Status::Pressed) => Some(close_pressed.into()),
                (true, _) => rest.map(Into::into),
                (false, button::Status::Hovered) => Some(match rest {
                    Some(c) => blend_white(c, 0.18).into(),
                    None => hover_bg.into(),
                }),
                (false, button::Status::Pressed) => Some(match rest {
                    Some(c) => blend_white(c, 0.32).into(),
                    None => pressed_bg.into(),
                }),
                (false, _) => rest.map(Into::into),
            },
            text_color: Color::WHITE,
            border: Default::default(),
            shadow: Default::default(),
            snap: true,
        })
        .on_press(msg)
        .boxed();
        // Win8.1 min/max: the glyph turns white on hover, which the
        // button style can't do to an svg — track enter/exit explicitly
        match hover_bit {
            Some(bit) => mouse_area(btn)
                .on_enter((events.caption_hover)(bit, true))
                .on_exit((events.caption_hover)(bit, false))
                .boxed(),
            None => btn,
        }
    };
    let ghost = theme.glass_ghost;
    let captions = if style == FrameStyle::Win81 {
        // 1px gaps between the buttons, never DPI-scaled; the min/max
        // glyphs are black at rest and white on hover; all colors come
        // from the supplied Win8.1 theme
        let w81c = theme.win81;
        let min_glyph = if cap_hover & 1 != 0 {
            w81c.glyph_hover
        } else {
            w81c.glyph_idle
        };
        let max_glyph = if cap_hover & 2 != 0 {
            w81c.glyph_hover
        } else {
            w81c.glyph_idle
        };
        row![
            one(
                glyphs[0],
                mw,
                events.minimize.clone(),
                w81c.hover_bg,
                w81c.hover_pressed,
                w81c.close_hover,
                w81c.close_pressed,
                false,
                min_glyph,
                Some(0)
            ),
            Space::new()
                .width(Length::Fixed(outline))
                .height(Length::Fixed(h)),
            one(
                glyphs[1],
                mw,
                events.maximize.clone(),
                w81c.hover_bg,
                w81c.hover_pressed,
                w81c.close_hover,
                w81c.close_pressed,
                false,
                max_glyph,
                Some(1)
            ),
            Space::new()
                .width(Length::Fixed(outline))
                .height(Length::Fixed(h)),
            one(
                glyphs[2],
                cw,
                events.close.clone(),
                w81c.close_hover,
                w81c.close_hover,
                w81c.close_hover,
                w81c.close_pressed,
                true,
                w81c.close_glyph,
                None
            ),
        ]
        .height(Length::Fixed(h))
    } else {
        // the Win8 glyphs take the title-bar text color; Win10 white
        let mm_glyph = if style == FrameStyle::Win8 {
            theme.title_text
        } else {
            Color::WHITE
        };
        row![
            one(
                glyphs[0],
                mw,
                events.minimize.clone(),
                ghost,
                ghost.scale_alpha(0.7),
                theme.close_hover,
                theme.close_pressed,
                false,
                mm_glyph,
                None
            ),
            one(
                glyphs[1],
                mw,
                events.maximize.clone(),
                ghost,
                ghost.scale_alpha(0.7),
                theme.close_hover,
                theme.close_pressed,
                false,
                mm_glyph,
                None
            ),
            one(
                glyphs[2],
                cw,
                events.close.clone(),
                theme.close_hover,
                theme.close_hover,
                theme.close_hover,
                theme.close_pressed,
                true,
                Color::WHITE,
                None
            ),
        ]
        .height(Length::Fixed(h))
    };
    container(
        captions,
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .padding(iced::Padding {
        top: y,
        right: right_pad,
        ..Default::default()
    })
    .align_x(iced::Alignment::End)
    .align_y(iced::Alignment::Start)
    .boxed()
}

/// Invisible resize ring around the window edges (custom border mode).
/// `top_zones` false omits the top edge + top corners: a maximized
/// window can't be edge-resized, so the zones would only show a dead
/// resize cursor over the caption corner.
pub fn resize_frame<Message: Clone + 'static>(
    margin: f32,
    top_zones: bool,
    events: &Events<Message>,
) -> Element<'static, Message> {
    use iced::Alignment;
    let m = Length::Fixed(margin);
    let c = Length::Fixed(margin * 2.0);
    let fill = Length::Fill;
    let mut zones: Vec<Element<'static, Message>> = Vec::new();
    if top_zones {
        zones.push(resize_zone(ResizeDir::N, fill, m, None, None, events));
        zones.push(resize_zone(ResizeDir::Nw, c, c, None, None, events));
        zones.push(resize_zone(ResizeDir::Ne, c, c, Some(Alignment::End), None, events));
    }
    zones.push(resize_zone(ResizeDir::S, fill, m, None, Some(Alignment::End), events));
    zones.push(resize_zone(ResizeDir::W, m, fill, None, None, events));
    zones.push(resize_zone(ResizeDir::E, m, fill, Some(Alignment::End), None, events));
    // corners on top (they overlap the edge strips)
    zones.push(resize_zone(ResizeDir::Sw, c, c, None, Some(Alignment::End), events));
    zones.push(resize_zone(ResizeDir::Se, c, c, Some(Alignment::End), Some(Alignment::End), events));
    iced::widget::Stack::with_children(zones).boxed()
}

// ---------------- title bar ----------------

/// Title bar height — the ribbon no longer merges its tab row into the
/// title bar (the rs-ribbon widget owns the tab strip), so the bar is a
/// plain drag band: window icon, centered title, caption space.
pub(crate) const TITLEBAR_H: f32 = 30.0;

/// Height of the Win8.1 title-bar region between the outlines
/// 20px caption buttons + the space below them —
/// 9px normally, 3px maximized (the bar's bottom line rises when the
/// outer outline is omitted).
pub fn win81_bar_h(maximized: bool) -> f32 {
    if maximized {
        23.0
    } else {
        29.0
    }
}

/// Height of the title-bar WIDGET; the 1px inner outline beneath the
/// Win8.1 bar is a frame-level row, not part of the bar.
pub fn bar_h(style: FrameStyle, maximized: bool) -> f32 {
    match style {
        FrameStyle::Win81 => win81_bar_h(maximized),
        _ => TITLEBAR_H,
    }
}

/// Height the model reserves below the frame's top inset for the title
/// bar: the bar plus, for the Win8.1 frame, the 1px inner-outline row
/// under it (kept at a constant physical width, never DPI-scaled).
pub fn titlebar_h(style: FrameStyle, maximized: bool, border_width: f32) -> f32 {
    match style {
        FrameStyle::Win81 => win81_bar_h(maximized) + border_width,
        _ => TITLEBAR_H,
    }
}

/// Pastel tint applied to a contextual block accent (shared with the
/// frame-level tails, see `contextual_extenders`).
fn tint(c: Color, t: f32) -> Color {
    Color::from_rgb(
        c.r + (1.0 - c.r) * t,
        c.g + (1.0 - c.g) * t,
        c.b + (1.0 - c.b) * t,
    )
}

/// 1px "tails" continuing each visible Win8.1 contextual block over
/// the inner outline below the title bar: (x, w, color) in window
/// coordinates, drawn at frame level AFTER the outline so they
/// override it. Empty when the ribbon is sacrificed (no tabs, no
/// blocks) or no contextual set is visible.
pub fn contextual_extenders(
    fl: f32,
    ribbon_visible: bool,
    selected_tab: usize,
    blocks: &[ContextualBlock],
) -> Vec<(f32, f32, Color)> {
    if !ribbon_visible {
        return Vec::new();
    }
    blocks
        .iter()
        .map(|b| {
            let active = selected_tab >= b.first_tab && selected_tab <= b.last_tab;
            (fl + b.x, b.w, tint(b.color, if active { 0.45 } else { 0.62 }))
        })
        .collect()
}

/// Contextual tab-set blocks (Win8): a pastel accent block per visible
/// contextual set, bottom-aligned in the title bar, positioned exactly
/// above its ribbon tabs (geometry published by the ribbon widget).
fn contextual_blocks<Message: Clone + 'static>(
    config: &Titlebar<Message>,
    events: &Events<Message>,
) -> Element<'static, Message> {
    if !config.ribbon_visible {
        return Space::new().width(Length::Fixed(0.0)).height(Length::Fixed(0.0)).boxed();
    }
    let selected = config.selected_tab;
    let bar_h = bar_h(config.style, config.maximized);
    let mut r: iced::widget::Row<Element<'_, Message>> = row![].height(Length::Fixed(bar_h));
    let mut prev_end = 0.0f32;
    for b in &config.blocks {
        // the block spans exactly its tab run on the strip below
        let bx = b.x;
        let bw = b.w;
        let gap = (bx - prev_end).max(0.0);
        if gap > 0.0 {
            r = r.push(Space::new().width(Length::Fixed(gap)).boxed());
        }
        prev_end = bx + bw;
        let accent = b.color;
        let active = selected >= b.first_tab && selected <= b.last_tab;
        let label_color = Color::from_rgb(accent.r * 0.6, accent.g * 0.6, accent.b * 0.6);
        // Win8.1: the 26px block continues 1 physical px below the bar
        // as a frame-level "tail" over the inner outline (see
        // contextual_extenders); other frames keep the 24px block.
        // Both cap at the bar height (maximized Win8.1: 23px).
        let block_h = bar_h.min(match config.style {
            FrameStyle::Win81 => 26.0,
            _ => 24.0,
        });
        let solid = container(
            container(
                text(b.label.clone()).size(config.block_size).color(label_color).width(Length::Shrink),
            )
            .width(Length::Fixed(bw))
            .height(Length::Fixed(block_h))
            .center_x(Length::Fixed(bw))
            .center_y(Length::Fixed(block_h)),
        )
        .width(Length::Fixed(bw))
        .height(Length::Fixed(block_h))
        .style(move |_| container::Style {
            background: Some(tint(accent, if active { 0.45 } else { 0.62 }).into()),
            ..Default::default()
        });
        let block = container(solid)
            .width(Length::Fixed(bw))
            .height(Length::Fixed(bar_h))
            .align_y(iced::Alignment::End);
        r = r.push(
            // cursor_seed: block_press arms the caption-drag threshold
            // at Explorer::cursor, which idle moves no longer refresh
            mouse_area(cursor_seed(block, events.cursor_at))
                .on_press((events.block_press)(b.first_tab))
                .boxed(),
        );
    }
    r.boxed()
}

/// Title-bar QAT ("show above the ribbon"): icon buttons right of the
/// window icon, framed by thin separators; the chevron docks the QAT
/// back below the command pane.
fn titlebar_qat<Message: Clone + 'static>(
    buttons: Vec<QatButton<Message>>,
    toggle_icon: Element<'static, Message>,
    theme: WindowTheme,
    border_width: f32,
    events: &Events<Message>,
) -> Element<'static, Message> {
    let sheen = theme.glass_sheen;
    let vline = || {
        container(
            container(Space::new().width(Length::Fixed(border_width)).height(Length::Fixed(15.0)))
                .style(move |_| container::Style {
                    background: Some(sheen.into()),
                    ..Default::default()
                }),
        )
        .width(Length::Fixed(6.0))
        .center_x(Length::Fixed(6.0))
    };
    let mut qat: iced::widget::Row<Element<'static, Message>> = row![].spacing(2).align_y(iced::Alignment::Center);
    qat = qat.push(vline().boxed());
    for button in buttons {
        qat = qat.push(
            mouse_area(
                container(button.icon)
                    .width(Length::Fixed(22.0))
                    .height(Length::Fixed(22.0))
                    .center_x(Length::Fixed(22.0))
                    .center_y(Length::Fixed(22.0)),
            )
            .on_press((events.qat_command)(button.command))
            .boxed(),
        );
    }
    qat = qat.push(
        mouse_area(
            container(toggle_icon)
                .width(Length::Fixed(14.0))
                .height(Length::Fixed(22.0))
                .center_x(Length::Fixed(14.0))
                .center_y(Length::Fixed(22.0)),
        )
        .on_press(events.toggle_qat_dock.clone())
        .boxed(),
    );
    qat = qat.push(vline().boxed());
    container(qat).height(Length::Fill).center_y(Length::Fill).boxed()
}

pub fn titlebar<Message: Clone + 'static>(
    config: Titlebar<Message>,
    events: &Events<Message>,
) -> Element<'static, Message> {
    let theme = config.theme;
    let contextual = contextual_blocks(&config, events);
    let icon_zone_w: f32 = 28.0; // window icon zone at the bar's left
    let bar_h = bar_h(config.style, config.maximized);
    // maximized Win8.1: the 6px side border is omitted, so the bar's
    // left-aligned content shifts left by those 6px (only the 1px
    // outline position stays) and the caption buttons shift right by
    // 3px (half the side width) — the reserved captions zone grows 3px
    let (left_pad, captions_w) = match config.style {
        FrameStyle::Win8 => (0.0, 28.0 + 28.0 + 47.0 + 6.0),
        FrameStyle::Win10 => (0.0, 46.0 * 3.0),
        // 25 + 1 + 25 + 1 + 45 buttons, then 6px + the 1px inner
        // outline in front of the right border (1px widths never
        // DPI-scaled)
        FrameStyle::Win81 => {
            let base = 25.0 * 2.0 + 45.0 + 6.0 + 3.0 * config.border_width;
            if config.maximized {
                (config.border_width, base + 3.0)
            } else {
                (0.0, base)
            }
        }
    };
    let (_, fr, _, fl) = frame_insets(
        config.self_border,
        config.style,
        config.maximized,
        config.border_width,
    );
    let content_w = (config.window_width - fr - fl).max(240.0);
    let qat_visible = config.qat_visible;
    // QAT head width when docked at the top: two separators, the
    // chevron and n 22px buttons with 2px row spacing
    // (mirrors titlebar_qat).
    let head_w = icon_zone_w
        + if qat_visible {
            24.0 * config.qat_buttons.len() as f32 + 30.0
        } else {
            0.0
        };
    // the centered title must clear the contextual blocks (they sit
    // above the ribbon tabs, left of the title area) and the QAT head
    let blocks_right = config
        .blocks
        .iter()
        .map(|b| b.x + b.w)
        .fold(0.0f32, f32::max);
    let title_left = (blocks_right + 8.0).max(head_w);
    let title_w = (content_w - title_left - captions_w - 16.0).max(60.0);
    // the Win8.1 bar takes its caption size from win81theme.yaml
    // (taller chrome — see default_title_size); the 8.75 elision width
    // is calibrated for the shared 12px title, so scale it with the size
    let title_size = config.title_size;
    let char_w = 8.75 * title_size / config.title_base_size.max(1.0);
    let drag_title: Element<Message> = mouse_area(
        container(
            text(elide(&config.title, title_w, char_w))
                .size(title_size)
                .color(theme.title_text)
                .width(Length::Shrink),
        )
        .width(Length::Fixed(title_w))
        .height(Length::Fill)
        .center_x(Length::Fixed(title_w))
        .center_y(Length::Fill),
    )
    .on_press(events.titlebar_press.clone())
    .on_double_click(events.titlebar_double_click.clone())
    .boxed();
    // the gap between the QAT head and the title (where the contextual
    // blocks float) is title-bar too: dragging there moves the window
    let gap_w = (title_left - head_w).max(0.0);
    let gap_drag = mouse_area(
        Space::new()
            .width(Length::Fixed(gap_w))
            .height(Length::Fixed(bar_h)),
    )
    .on_press(events.titlebar_press.clone())
    .on_double_click(events.titlebar_double_click.clone());
    let mut head = row![
        // the window icon follows the current folder (16x16)
        container(config.location_icon)
            .width(Length::Fixed(icon_zone_w))
            .height(Length::Fill)
            .center_x(Length::Fixed(icon_zone_w))
            .center_y(Length::Fill),
    ];
    if qat_visible {
        head = head.push(titlebar_qat(
            config.qat_buttons,
            config.qat_toggle_icon,
            theme,
            config.border_width,
            events,
        ));
    }
    // The Win8.1 title bar uses the configured window accent.
    let bar_bg = match config.style {
        FrameStyle::Win81 => theme.win81.accent(),
        _ => theme.accent,
    };
    let base = container(
        row![
            Space::new().width(Length::Fixed(left_pad)),
            head,
            gap_drag,
            drag_title,
            mouse_area(Space::new().width(Length::Fill).height(Length::Fixed(bar_h)))
                .on_press(events.titlebar_press.clone())
                .on_double_click(events.titlebar_double_click.clone()),
            Space::new().width(Length::Fixed(captions_w)),
        ]
        .height(Length::Fixed(bar_h)),
    )
    .width(Length::Fill)
    .height(Length::Fixed(bar_h))
    .style(bg(bar_bg));
    stack![base, contextual].boxed()
}

#[cfg(test)]
mod tests {
    // Every caption glyph template must be valid SVG once its color
    // tokens are substituted — a document usvg can't parse renders as
    // nothing (blank caption buttons).
    #[test]
    fn caption_glyph_templates_parse() {
        use super::{CAPTION_GLYPHS, CAPTION_GLYPHS_81};
        let opt = resvg::usvg::Options::default();
        let check = |t: &str| {
            let doc = t.replace("{glyph}", "#000000").replace("{title}", "#000000");
            let tree = resvg::usvg::Tree::from_str(&doc, &opt)
                .unwrap_or_else(|e| panic!("caption glyph failed to parse: {e}\n{doc}"));
            assert!(tree.size().width() > 0.0 && tree.size().height() > 0.0);
        };
        for t in CAPTION_GLYPHS_81 {
            check(t);
        }
        for g in CAPTION_GLYPHS.iter() {
            check(g.win8);
            check(g.win10);
        }
    }

}
