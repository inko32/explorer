//! The iced ribbon widget.
//!
//! ```rust,ignore
//! let ribbon = rs_ribbon::widget::Ribbon::new(&framework)
//!     .on_event(Message::Ribbon);
//! ```

pub mod layout;
pub mod popup;
pub mod scene;
pub mod state;

use std::time::{Duration, Instant};

use iced::advanced::layout::{self as ilayout, Layout};
use iced::advanced::renderer;
use iced::advanced::svg;
use iced::advanced::text;
use iced::advanced::widget::Tree;
use iced::advanced::{Shell, Widget};
use iced::keyboard;
use iced::mouse;
use iced::overlay;
use iced::{
    Background, Color, Font, Length, Point, Rectangle, Size,
    Theme as IcedTheme, Vector,
};

use crate::enums::{EventLocation, EventType, ExecutionVerb};
use crate::framework::RibbonFramework;
use crate::prop::{PropertyKey, PropValue};
use crate::spec::ControlSpec;
use crate::theme::Theme;
use crate::RibbonEvent;

pub use state::{close_all_popups, EditState, Popup, PopupKind, State, SwatchSel, Target};

use layout::Ctx;
use scene::{Cmd, Fill, Scene};
use state::Target::*;


/// Font sizes in px at 100% scaling. Applications can construct these from
/// their own configuration without making the ribbon crate load global files.
#[derive(Clone, Copy, Debug)]
pub struct FontSizes {
    pub tab: f32,
    pub button_large: f32,
    pub button_small: f32,
    pub group_label: f32,
    pub keytip: f32,
    pub menu: f32,
    pub glyph: f32,
}

impl Default for FontSizes {
    fn default() -> Self {
        Self {
            tab: 12.0,
            button_large: 12.0,
            button_small: 12.0,
            group_label: 12.0,
            keytip: 12.0,
            menu: 12.0,
            glyph: 12.0,
        }
    }
}

/// Hover dwell time before a tooltip appears.
const TOOLTIP_DELAY: Duration = Duration::from_millis(600);
/// The ribbon widget.
impl<'a, Message, Th, Renderer> iced::advanced::widget::Meta for Ribbon<'a, Message, Th, Renderer> {}

pub struct Ribbon<'a, Message, Th = IcedTheme, Renderer = iced::Renderer> {
    fw: &'a RibbonFramework,
    theme: Theme,
    /// Font sizes (assets/fonts.yaml); defaults are all 12px.
    fonts: FontSizes,
    font: Font,
    fade_ms: u64,
    double_click_ms: u64,
    on_event: Option<Box<dyn Fn(RibbonEvent) -> Message + 'a>>,
    /// When false the ribbon is inert: no input, no hover feedback, no
    /// overlays (unfocused window).
    responsive: bool,
    /// Let the application host popups in native off-window surfaces
    /// (e.g. Wayland `xdg_popup`) instead of in-window overlays.
    native_popups: bool,
    _phantom: std::marker::PhantomData<(Th, Renderer)>,
}

impl<'a, Message, Th, Renderer> Ribbon<'a, Message, Th, Renderer> {
    /// A ribbon bound to a loaded [`RibbonFramework`].
    pub fn new(fw: &'a RibbonFramework) -> Self {
        Self {
            fw,
            theme: Theme::windows10(),
            fonts: FontSizes::default(),
            font: Font::DEFAULT,
            fade_ms: 300,
            double_click_ms: 400,
            on_event: None,
            responsive: true,
            native_popups: false,
            _phantom: std::marker::PhantomData,
        }
    }

    /// Whether the ribbon processes input (false while the window is
    /// unfocused and ribbon.yaml `ignore_input_when_unfocused` holds).
    pub fn responsive(mut self, responsive: bool) -> Self {
        self.responsive = responsive;
        self
    }

    /// Enable off-window native popup hosting through [`crate::RibbonView`].
    pub fn native_popups(mut self, enabled: bool) -> Self {
        self.native_popups = enabled;
        self
    }

    /// Use a custom [`Theme`] instead of the Windows 10 default.
    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = theme;
        self
    }

    /// Font sizes for every ribbon text run.
    pub fn fonts(mut self, fonts: FontSizes) -> Self {
        self.fonts = fonts;
        self
    }

    /// Font family used for text and measurement.
    pub fn font(mut self, font: Font) -> Self {
        self.font = font;
        self
    }

    /// Focus-loss popup fade and double-click/preview timing.
    pub fn timings(mut self, fade_ms: u64, double_click_ms: u64) -> Self {
        self.fade_ms = fade_ms;
        self.double_click_ms = double_click_ms;
        self
    }

    /// Map ribbon events into the application message type
    /// (the `IUIApplication`/`IUICommandHandler` callbacks).
    pub fn on_event(
        mut self,
        f: impl Fn(RibbonEvent) -> Message + 'a,
    ) -> Self {
        self.on_event = Some(Box::new(f));
        self
    }

}

impl<'a, Message, Th, Renderer> Widget<Message, Th, Renderer>
    for Ribbon<'a, Message, Th, Renderer>
where
    Message: Clone + 'a,
    Renderer: iced::advanced::Renderer
        + text::Renderer
        + svg::Renderer
        + iced::advanced::image::Renderer<Handle = iced::widget::image::Handle>,
{
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &Renderer,
        limits: &ilayout::Limits,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let width = if limits.bounds().width.is_finite() {
            limits.bounds().width
        } else {
            960.0
        };
        let (scene, tabs_layout) = {
            let cache = &state.measure_cache;
            let renderer_ref = &_renderer;
            let measure = &|s: &str, size: f32| {
                let key = (s.to_string(), (size * 4.0).round() as u32);
                if let Some(w) = cache.borrow().get(&key) {
                    return *w;
                }
                let w = text_measure(*renderer_ref, s, size, self.font);
                cache.borrow_mut().insert(key, w);
                w
            };
            let ctx = Ctx {
                fw: self.fw,
                theme: &self.theme,
                state,
                fonts: &self.fonts,
                measure,
            };
            layout::ribbon_scene(&ctx, width)
        };
        self.fw.view().set_tab_rects(
            tabs_layout
                .iter()
                .map(|t| (t.index, t.rect.x, t.rect.width))
                .collect(),
        );
        let size = scene.size;
        state.ribbon_width = size.width;
        state.scene = Some(scene);
        tree.size = size;
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Th,
        _style: &renderer::Style,
        layout: Layout,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        if let Some(scene) = &state.scene {
            draw_scene(
                scene,
                renderer,
                layout.position(),
                viewport,
                &self.theme,
                self.font,
                1.0,
            );
        }
    }

    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<State>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(State::default())
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let event = event.clone();
        let state = tree.state.downcast_mut::<State>();
        state.double_click_ms = self.double_click_ms;
        let origin = layout.position();
        let bounds = layout.bounds();

        // publish popup-visibility transitions to the framework handle:
        // app views gray the folder/nav panes while a popup is open;
        // the message forces a view
        // rebuild. Checked here so every open/close path is covered.
        sync_popup_visibility(self.fw, state, shell, self.on_event.as_deref());
        if self.native_popups
            && self.fw.view().native_popup().is_some()
            && matches!(
                event,
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::key::Key::Named(keyboard::key::Named::Escape),
                    ..
                })
            )
        {
            self.fw.view().close_native_popup();
            sync_popup_visibility(self.fw, state, shell, self.on_event.as_deref());
            shell.capture_event();
            return;
        }

        // Unfocused window (ribbon.yaml `ignore_input_when_unfocused`):
        // the ribbon is fully inert — no input, no hover work, no
        // tooltip arming (CPU saving).
        if !self.responsive {
            // stale transient state is dropped on the first event
            if state.hover.is_some()
                || state.pressed.is_some()
                || state.tooltip.is_some()
            {
                state.hover = None;
                state.hover_since = None;
                state.pressed = None;
                state.tooltip = None;
                state.tooltip_anchor = None;
                shell.request_redraw();
            }
            // an open popup fades out (theme.yaml `fade_ms`, 0 =
            // instant), then closes; overlay() renders the fade
            if state.popup.is_some() {
                let fade = Duration::from_millis(self.fade_ms);
                let start = state.popup_fade_start.get_or_insert_with(Instant::now);
                if start.elapsed() >= fade {
                    close_all_popups(state);
                    state.popup_fade_start = None;
                }
                // drive the animation frames; stops once closed above
                shell.request_redraw();
            }
            return;
        }
        state.popup_fade_start = None;

        // consume IUIContextualUI requests
        if let Some((cmd, x, y)) = self.fw.view().take_pending_popup() {
            state.popup = Some(Popup {
                kind: PopupKind::ContextMenu { cmd, path: Vec::new() },
                origin: Point::new(x, y),
                width_hint: 0.0,
                scroll: 0,
                hover: None,
                size: Size::ZERO,
                parent: None,
            });
            // make the popup visible in this same event cycle
            shell.invalidate_layout();
            shell.request_redraw();
        }

        // Press/move/release logic shared by mouse and touch: the first
        // finger plays the pointer role (touch events carry their own
        // position; mouse reads the cursor).
        let fw = self.fw;
        let theme = &self.theme;
        let on_event = &self.on_event;
        let native_popups = self.native_popups;

        // Minimized ribbon: tab tooltips don't exist — release the
        // hover-dwell arming (and a tooltip already showing) carried
        // over from the expanded ribbon, else it would pop over the
        // collapsed strip
        if fw.view().minimized()
            && (state.tooltip.is_some() || state.hover_since.is_some())
        {
            state.tooltip = None;
            state.tooltip_anchor = None;
            state.hover_since = None;
            shell.request_redraw();
        }
        let move_to = |state: &mut State, position: Point, shell: &mut Shell<'_, Message>| {
            state.hover_pos = position;
            let local = Point::new(position.x - origin.x, position.y - origin.y);
            let hit = state
                .scene
                .as_ref()
                .and_then(|s| s.hit(local).cloned());
            let new_hover = hit.as_ref().and_then(|n| n.target.clone());
            if state.hover != new_hover {
                state.hover = new_hover.clone();
                state.hover_since = Some(Instant::now());
                state.tooltip = None;
                state.tooltip_anchor = None;
                // the hover fill is baked into the scene at layout
                // time — invalidate so the highlight shows with the
                // entering move, not one event later
                shell.invalidate_layout();
                shell.request_redraw();
            }
            // tooltip (minimized strip shows none — the dwell
            // arming below is released at minimize time)
            if !fw.view().minimized()
                && let Some(node) = &hit
                && let (Some(tip), Some(since)) = (node.tip, state.hover_since)
                && since.elapsed() > TOOLTIP_DELAY
                && state.tooltip.is_none()
            {
                state.tooltip = Some(tip);
                state.tooltip_anchor = Some(translate_rect(node.rect, origin));
                shell.request_redraw();
                fw.view_log(
                    EventType::TooltipShown,
                    if matches!(new_hover, Some(Qat(_))) {
                        EventLocation::Qat
                    } else {
                        EventLocation::Ribbon
                    },
                    tip,
                );
            }
            // gallery preview (strip + dropdown popup)
            let mut events = Vec::new();
            if let Some(at) = update_gallery_preview(state, &mut events) {
                shell.request_redraw_at(at);
            }
            for ev in events {
                publish(shell, on_event.as_deref(), ev);
            }
        };
        let press_at = |state: &mut State, position: Point, shell: &mut Shell<'_, Message>| {
            state.keytips = false;
            state.keytip_buffer.clear();
            // close popups on click-away (the overlay passes through)
            let mut closed_min_tab = None;
            if let Some((pop_origin, pop_size)) = state.popup_bounds {
                let r = Rectangle::new(pop_origin, pop_size);
                if pop_size.width > 0.0 && r.contains(position) {
                    return; // overlay handles it
                }
                // a minimized tab's own popup: a press on that same tab
                // is a dismiss — the release must not reopen it
                if let Some(p) = &state.popup
                    && let PopupKind::MinimizedTab(i) = &p.kind
                {
                    closed_min_tab = Some(*i);
                }
                close_all_popups(state);
                state.popup_bounds = None;
                shell.request_redraw();
            }
            let local = Point::new(position.x - origin.x, position.y - origin.y);
            let hit = state.scene.as_ref().and_then(|s| s.hit(local).cloned());
            // A press can land with no preceding move at this position
            // (an open popup captures the moves), leaving `hover` frozen
            // on the tab clicked before the popup — sync it so that tab
            // doesn't keep its hover fill
            let press_hover = hit.as_ref().and_then(|n| n.target.clone());
            if state.hover != press_hover {
                state.hover = press_hover.clone();
                state.hover_since = Some(Instant::now());
                state.tooltip = None;
                state.tooltip_anchor = None;
                // the hover fill is baked into the scene at layout time
                shell.invalidate_layout();
                shell.request_redraw();
            }
            if let Some(i) = closed_min_tab
                && let Some(Target::Tab(t)) = &press_hover
                && *t == i
            {
                state.dismiss_tab_on_release = Some(i);
            }
            if let Some(node) = &hit {
                if let Some(t) = &node.target {
                    if let Target::Tab(i) = t {
                        // Double-click detection: two clicks on the
                        // SAME tab inside the theme's double-click
                        // window with no other interaction between.
                        // A window is unavoidable — a double-click and
                        // two spaced single clicks are structurally
                        // identical.
                        // can span nearly a second.
                        if let Some(arm) = state.last_tab_click.take()
                            && arm.tab == *i
                            && arm.at.elapsed()
                                <= Duration::from_millis(self.double_click_ms)
                        {
                            let view = fw.view();
                            if view.minimized() {
                                // double-click while minimized: switch
                                // to the clicked tab, then restore
                                view.select_tab(*i);
                                if let Ok(spec) = fw.spec() {
                                    let id = spec
                                        .tabs
                                        .get(*i)
                                        .map(|t| t.id.clone())
                                        .unwrap_or_default();
                                    publish(
                                        shell,
                                        on_event.as_deref(),
                                        RibbonEvent::TabActivated { tab: id },
                                    );
                                }
                                fw.view_log(
                                    EventType::TabActivated,
                                    EventLocation::Ribbon,
                                    0,
                                );
                            }
                            if view.minimized() || arm.was_selected {
                                // minimized: any tab's double-click
                                // restores; maximized: only the ACTIVE
                                // tab's double-click minimizes. The
                                // early return leaves `pressed` unset,
                                // so this double-click's own trailing
                                // release has no target and cannot
                                // toggle back or re-arm the detector.
                                let mut events = Vec::new();
                                activate(
                                    fw,
                                    theme,
                                    state,
                                    &Target::Minimize,
                                    translate_rect(node.rect, origin),
                                    origin,
                                    &mut events,
                                );
                                for ev in events {
                                    publish(shell, on_event.as_deref(), ev);
                                }
                                shell.capture_event();
                                return;
                            }
                            // maximized, previously-inactive tab: the
                            // first click already switched to it — the
                            // second click is just "switch" again
                        }
                        // remember the selection for the release's
                        // double-click arming (a first click on an
                        // inactive tab must not minimize on the second)
                        state.cur_tab_press_selected = fw.view().selected_tab();
                    } else {
                        // a press on anything else breaks the
                        // consecutive-same-tab pair
                        state.last_tab_click = None;
                    }
                    state.pressed = Some(t.clone());
                    shell.invalidate_layout();
                    shell.request_redraw();
                    // entering edit mode?
                    match t {
                        SpinnerText(cmd) => {
                            let text = format_spinner(fw, *cmd);
                            state.edit = Some(EditState {
                                cmd: *cmd,
                                text,
                                numeric: true,
                            });
                        }
                        ComboMain(cmd) => {
                            let text = fw
                                .cached(*cmd, PropertyKey::StringValue)
                                .and_then(|v| v.as_str().map(str::to_owned))
                                .unwrap_or_default();
                            state.edit = Some(EditState {
                                cmd: *cmd,
                                text,
                                numeric: false,
                            });
                        }
                        _ => {
                            if state.edit.is_some() {
                                state.edit = None;
                            }
                        }
                    }
                }
            } else if state.edit.is_some() {
                state.edit = None;
            }
        };
        let release_at = |state: &mut State, position: Point, shell: &mut Shell<'_, Message>| {
            let local = Point::new(position.x - origin.x, position.y - origin.y);
            let hit = state.scene.as_ref().and_then(|s| s.hit(local).cloned());
            let pressed = state.pressed.take();
            // a press that closed this tab's own minimized popup turns
            // the release into a pure dismiss: reactivating would
            // reopen the popup it just closed (and must not count
            // toward a double-click either)
            let dismiss_tab = state.dismiss_tab_on_release.take();
            let dismissed = matches!(
                (dismiss_tab, &pressed),
                (Some(i), Some(Target::Tab(t))) if *t == i
            );
            if !dismissed
                && let (Some(node), Some(t)) = (&hit, &pressed)
                && node.target.as_ref() == Some(t)
            {
                let anchor = translate_rect(node.rect, origin);
                let mut events = Vec::new();
                activate(fw, theme, state, t, anchor, origin, &mut events);
                for ev in events {
                    publish(shell, on_event.as_deref(), ev);
                }
                if native_popups {
                    handoff_native_popup(fw, state, anchor, origin);
                    sync_popup_visibility(fw, state, shell, on_event.as_deref());
                }
                // Popup openings and view-state changes must be visible
                // in the SAME event cycle: capturing the event drops the
                // cached overlay, so revalidate the layout and redraw.
                shell.invalidate_layout();
                shell.request_redraw();
                if let Target::Tab(i) = t {
                    // arm the double-click detector: the next press
                    // on this same tab within the double-click window
                    // (with no other interaction between) is a
                    // double-click
                    state.last_tab_click = Some(state::TabClickArm {
                        tab: *i,
                        was_selected: state.cur_tab_press_selected == *i,
                        at: Instant::now(),
                    });
                }
                shell.capture_event();
            } else if dismissed {
                shell.capture_event();
            }
        };

        match event {
            iced::Event::Mouse(mouse::Event::CursorMoved { position })
            | iced::Event::Touch(iced::touch::Event::FingerMoved { position, .. }) => {
                move_to(state, position, shell);
            }
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                // While a popup overlay is open, iced levitates the
                // cursor for the base tree (cursor.position() is None)
                // because the overlay reports a mouse interaction — but
                // the overlay passes click-aways through on purpose so
                // the base widget can act on them (e.g. a tab-strip
                // press must count toward a tab double-click). Fall
                // back to the last tracked cursor position.
                let position = cursor.position().unwrap_or(state.hover_pos);
                press_at(state, position, shell);
            }
            iced::Event::Touch(iced::touch::Event::FingerPressed { position, .. }) => {
                press_at(state, position, shell);
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                // same levitated-cursor fallback as the press above
                let position = cursor.position().unwrap_or(state.hover_pos);
                release_at(state, position, shell);
            }
            iced::Event::Touch(iced::touch::Event::FingerLifted { position, .. }) => {
                release_at(state, position, shell);
            }
            iced::Event::Touch(iced::touch::Event::FingerLost { .. }) => {
                state.pressed = None;
            }
            iced::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                state.last_tab_click = None;
                let Some(position) = cursor.position() else {
                    return;
                };
                let local = Point::new(position.x - origin.x, position.y - origin.y);
                let hit = state.scene.as_ref().and_then(|s| s.hit(local));
                if let Some(node) = hit
                    && let Some(GalleryItem { cmd, .. }) = &node.target
                {
                    let dy = match delta {
                        mouse::ScrollDelta::Lines { y, .. } => y,
                        mouse::ScrollDelta::Pixels { y, .. } => y / 40.0,
                    };
                    if dy.abs() > 0.01 {
                        let entry = state.gallery_scroll.entry(*cmd).or_insert(0);
                        let new = (*entry as i32 - dy.signum() as i32).max(0) as usize;
                        *entry = new;
                        shell.capture_event();
                    }
                }
            }
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modifiers,
                text: key_text,
                ..
            }) => {
                handle_keyboard(
                    self.fw,
                    &self.theme,
                    state,
                    &key,
                    modifiers,
                    key_text.as_deref(),
                    origin,
                    bounds,
                    shell,
                    self.on_event.as_deref(),
                    self.native_popups,
                )
            }
            iced::Event::Mouse(mouse::Event::CursorLeft) => {
                // pointer left the window (including into an off-window
                // native popup): drop the stale hover fill and tooltip
                if state.hover.is_some()
                    || state.hover_since.is_some()
                    || state.tooltip.is_some()
                {
                    state.hover = None;
                    state.hover_since = None;
                    state.tooltip = None;
                    state.tooltip_anchor = None;
                    shell.invalidate_layout();
                    shell.request_redraw();
                }
            }
            // Redraw armed by the hover-dwell timer: show the tooltip
            // if the pointer has stayed put long enough (no CursorMoved
            // needed).
            iced::Event::Window(iced::window::Event::RedrawRequested(_)) => {
                // gallery preview dwell: start the armed preview once
                // the double-click window has elapsed
                let mut events = Vec::new();
                if let Some(at) = fire_gallery_preview(state, &mut events) {
                    shell.request_redraw_at(at);
                }
                for ev in events {
                    publish(shell, self.on_event.as_deref(), ev);
                }
                let Some(since) = state.hover_since else { return };
                if state.tooltip.is_some() || state.popup.is_some() || fw.view().minimized() {
                    return;
                }
                if since.elapsed() < TOOLTIP_DELAY {
                    // too early — re-arm
                    shell.request_redraw_at(since + TOOLTIP_DELAY);
                    return;
                }
                let local = Point::new(
                    state.hover_pos.x - origin.x,
                    state.hover_pos.y - origin.y,
                );
                if let Some(node) =
                    state.scene.as_ref().and_then(|s| s.hit(local).cloned())
                    && let Some(tip) = node.tip
                {
                    state.tooltip = Some(tip);
                    state.tooltip_anchor =
                        Some(translate_rect(node.rect, origin));
                    shell.request_redraw();
                    self.fw.view_log(
                        EventType::TooltipShown,
                        if matches!(state.hover, Some(Qat(_))) {
                            EventLocation::Qat
                        } else {
                            EventLocation::Ribbon
                        },
                        tip,
                    );
                }
            }
            _ => {},
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        _layout: Layout,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<State>();
        if state.edit.is_some() {
            mouse::Interaction::Text
        } else if state.hover.is_some() {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout,
        _renderer: &Renderer,
        _viewport: &Rectangle,
        translation: Vector,
        window: Size,
    ) -> Vec<overlay::Element<'b, Message, Th, Renderer>> {
        let state = tree.state.downcast_mut::<State>();
        // Inert ribbon (unfocused window): no tooltips, no new popups;
        // an open popup keeps rendering while it fades out
        // (theme.yaml `fade_ms`), update() closes it at the end.
        let mut alpha = 1.0_f32;
        if !self.responsive {
            let fade = Duration::from_millis(self.fade_ms);
            alpha = match (state.popup_fade_start, state.popup.is_some()) {
                (Some(start), true) if fade.as_millis() > 0 => {
                    1.0 - (start.elapsed().as_secs_f32() / fade.as_secs_f32()).min(1.0)
                }
                _ => 0.0,
            };
            if alpha <= 0.0 {
                return Vec::new();
            }
        }

        // context popup requested via IUIContextualUI
        if let Some((cmd, x, y)) = self.fw.view().take_pending_popup() {
            state.popup = Some(Popup {
                kind: PopupKind::ContextMenu { cmd, path: Vec::new() },
                origin: Point::new(x, y),
                width_hint: 0.0,
                scroll: 0,
                hover: None,
                size: Size::ZERO,
                parent: None,
            });
        }

        let popup_clone = state.popup.clone();
        if let Some(popup) = &popup_clone {
            let cache = &state.measure_cache;
            let renderer_ref = &_renderer;
            let measure = &|s: &str, size: f32| {
                let key = (s.to_string(), (size * 4.0).round() as u32);
                if let Some(w) = cache.borrow().get(&key) {
                    return *w;
                }
                let w = text_measure(*renderer_ref, s, size, self.font);
                cache.borrow_mut().insert(key, w);
                w
            };
            state.popup_drawing = true;
            let (scene, origin) = {
                let ctx = Ctx {
                    fw: self.fw,
                    theme: &self.theme,
                    state,
                    fonts: &self.fonts,
                    measure,
                };
                match popup::session_scene(&ctx, popup) {
                    Some(pair) => pair,
                    None => {
                        state.popup_drawing = false;
                        close_all_popups(state);
                        state.popup_bounds = None;
                        return Vec::new();
                    }
                }
            };
            state.popup_drawing = false;
            if let Some(p) = &mut state.popup {
                p.size = scene.size;
            }
            state.popup_bounds = Some((origin, scene.size));
            let width_hint = popup.width_hint;
            let mut overlay =
                popup::RibbonOverlay::<Message, Th, Renderer> {
                    fw: self.fw,
                    theme: &self.theme,
                    font: self.font,
                    state,
                    scene,
                    tooltip: false,
                    origin,
                    width_hint,
                    layout: Layout::new(Size::ZERO),
                    window,
                    alpha,
                    mapper: self.on_event.as_deref(),
                    _phantom: std::marker::PhantomData,
                };
            overlay.position();
            return vec![overlay::Element::new(Box::new(overlay))];
        }

        // tooltip overlay
        if let Some(tip) = state.tooltip
            && state.popup.is_none()
        {
            let cache = &state.measure_cache;
            let renderer_ref = &_renderer;
            let measure = &|s: &str, size: f32| {
                let key = (s.to_string(), (size * 4.0).round() as u32);
                if let Some(w) = cache.borrow().get(&key) {
                    return *w;
                }
                let w = text_measure(*renderer_ref, s, size, self.font);
                cache.borrow_mut().insert(key, w);
                w
            };
            let scene = {
                let ctx = Ctx {
                    fw: self.fw,
                    theme: &self.theme,
                    state,
                    fonts: &self.fonts,
                    measure,
                };
                popup::tooltip_scene(&ctx, tip)
            };
            // top = bottom of the command pane, left = the related
            // button's left side
            let ribbon_bottom =
                layout.position().y + crate::widget::layout::ribbon_height(&self.fw.view());
            let tooltip_origin = Point::new(
                state
                    .tooltip_anchor
                    .map(|r| r.x)
                    .unwrap_or(state.hover_pos.x),
                ribbon_bottom + 1.0,
            );
            let mut overlay =
                popup::RibbonOverlay::<Message, Th, Renderer> {
                    fw: self.fw,
                    theme: &self.theme,
                    font: self.font,
                    state,
                    scene,
                    tooltip: true,
                    origin: tooltip_origin,
                    width_hint: 0.0,
                    layout: Layout::new(Size::ZERO),
                    window,
                    alpha: 1.0,
                    mapper: self.on_event.as_deref(),
                    _phantom: std::marker::PhantomData,
                };
            overlay.position();
            return vec![overlay::Element::new(Box::new(overlay))];
        }
        let _ = (layout, translation);
        Vec::new()
    }
}



/// Accurate text width via the renderer's paragraph shaper.
pub(crate) fn text_measure<Renderer>(
    _renderer: &Renderer,
    content: &str,
    size: f32,
    font: Font,
) -> f32
where
    Renderer: text::Renderer,
{
    use iced::advanced::text::Paragraph as _;
    let paragraph = Renderer::Paragraph::with_text(text::Text {
        content,
        bounds: Size::new(f32::INFINITY, f32::INFINITY),
        size: size.into(),
        line_height: text::LineHeight::Absolute((size * 1.2).into()),
        font,
        align_x: iced::alignment::Horizontal::Left.into(),
        align_y: iced::alignment::Vertical::Top,
        shaping: text::Shaping::Basic,
        wrapping: text::Wrapping::None,
        ellipsis: text::Ellipsis::default(),
        hint_factor: None,
    });
    paragraph.min_bounds().width
}

// ---------------------------------------------------------------------------
// shared helpers

pub(crate) fn translate_rect(rect: Rectangle, origin: Point) -> Rectangle {
    Rectangle {
        x: rect.x + origin.x,
        y: rect.y + origin.y,
        ..rect
    }
}

pub(crate) fn publish<Message>(
    shell: &mut Shell<'_, Message>,
    mapper: Option<&dyn Fn(RibbonEvent) -> Message>,
    ev: RibbonEvent,
) {
    if let Some(f) = mapper {
        shell.publish(f(ev));
    }
}

fn sync_popup_visibility<Message>(
    fw: &RibbonFramework,
    state: &State,
    shell: &mut Shell<'_, Message>,
    mapper: Option<&dyn Fn(RibbonEvent) -> Message>,
) {
    let view = fw.view();
    let popup_open = state.popup.is_some() || view.native_popup().is_some();
    if popup_open != view.popup_open() {
        view.set_popup_open(popup_open);
        publish(shell, mapper, RibbonEvent::PopupVisibility { open: popup_open });
    }
}

/// Move a newly opened popup out of the widget tree and into the
/// application's off-window host (native popup surface).
fn handoff_native_popup(
    fw: &RibbonFramework,
    state: &mut State,
    anchor: Rectangle,
    widget_origin: Point,
) {
    let Some(popup) = state.popup.take() else { return };
    if matches!(popup.kind, PopupKind::MinimizedTab(_) | PopupKind::ContextMenu { .. }) {
        state.popup = Some(popup);
        return;
    }
    fw.view().open_native_popup(crate::framework::NativePopupRequest {
        popup,
        anchor,
        widget_origin,
        ribbon_width: state.ribbon_width,
    });
}

fn format_spinner(fw: &RibbonFramework, cmd: u32) -> String {
    let value = fw
        .cached(cmd, PropertyKey::DecimalValue)
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let places = fw
        .cached(cmd, PropertyKey::DecimalPlaces)
        .and_then(|v| v.as_u32())
        .unwrap_or(0);
    let format = fw
        .cached(cmd, PropertyKey::FormatString)
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "{0}".into());
    let fmt = format!("{:.*}", places as usize, value);
    let fmt = fmt.trim_end_matches('.').to_string();
    format.replace("{0}", &fmt)
}

/// The gallery item under the cursor: the strip hover, or the hover
/// inside an open gallery popup.
fn gallery_hover(state: &State) -> Option<(u32, usize)> {
    let target = if state.popup.is_some() {
        state.popup_hover()
    } else {
        state.hover.as_ref()
    };
    match target {
        Some(GalleryItem { cmd, index, .. }) => Some((*cmd, *index)),
        _ => None,
    }
}

/// Hover dwell before a preview starts: the double-click window
/// (clicking through the gallery must not flash previews).
fn preview_dwell(state: &State) -> std::time::Duration {
    std::time::Duration::from_millis(state.double_click_ms)
}

/// A committed gallery click suppresses previewing for the
/// double-click window; returns whether that window is still running.
fn preview_cooldown_active(state: &mut State) -> bool {
    let Some(at) = state.preview_cooldown else { return false };
    if at.elapsed() < preview_dwell(state) {
        true
    } else {
        state.preview_cooldown = None;
        false
    }
}

fn preview_event(verb: ExecutionVerb, cmd: u32, index: usize) -> RibbonEvent {
    RibbonEvent::Execute {
        command: cmd,
        verb,
        key: Some(PropertyKey::SelectedItem),
        value: Some(PropValue::UInt(index as u32)),
    }
}

/// Gallery preview state machine (cursor-move path), shared by the
/// in-ribbon strip and the dropdown gallery popup: entering an item
/// arms the preview; it starts only once the double-click window has
/// elapsed ([`fire_gallery_preview`]). While a preview is live,
/// moving to another item previews immediately and leaving cancels.
pub(crate) fn update_gallery_preview(
    state: &mut State,
    events: &mut Vec<RibbonEvent>,
) -> Option<Instant> {
    if preview_cooldown_active(state) {
        state.gallery_dwell_since = None;
        return None;
    }
    let hit = gallery_hover(state);
    if state.previewed.is_some() {
        if hit != state.previewed {
            if let Some((cmd, index)) = state.previewed.take() {
                events.push(preview_event(ExecutionVerb::CancelPreview, cmd, index));
            }
            if let Some((cmd, index)) = hit {
                state.previewed = Some((cmd, index));
                events.push(preview_event(ExecutionVerb::Preview, cmd, index));
            }
        }
        return None;
    }
    match hit {
        Some(_) => {
            let dwell = preview_dwell(state);
            state
                .gallery_dwell_since
                .get_or_insert_with(Instant::now)
                .checked_add(dwell)
        }
        None => {
            state.gallery_dwell_since = None;
            None
        }
    }
}

/// Dwell expiry (RedrawRequested): start the armed preview.
fn fire_gallery_preview(
    state: &mut State,
    events: &mut Vec<RibbonEvent>,
) -> Option<Instant> {
    let since = state.gallery_dwell_since?;
    if since.elapsed() < preview_dwell(state) {
        return since.checked_add(preview_dwell(state));
    }
    state.gallery_dwell_since = None;
    if preview_cooldown_active(state) || state.previewed.is_some() {
        return None;
    }
    if let Some((cmd, index)) = gallery_hover(state) {
        state.previewed = Some((cmd, index));
        events.push(preview_event(ExecutionVerb::Preview, cmd, index));
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn handle_keyboard<Message>(
    fw: &RibbonFramework,
    theme: &Theme,
    state: &mut State,
    key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
    key_text: Option<&str>,
    origin: Point,
    _bounds: Rectangle,
    shell: &mut Shell<'_, Message>,
    mapper: Option<&dyn Fn(RibbonEvent) -> Message>,
    native_popups: bool,
) {
    use keyboard::key::{Key, Named};
    // typing breaks a consecutive-same-tab pair
    state.last_tab_click = None;
    match key {
        Key::Named(Named::Alt) | Key::Named(Named::F10) => {
            state.keytips = !state.keytips;
            state.keytips_strip = true;
            state.keytip_buffer.clear();
            shell.capture_event();
        }
        Key::Named(Named::Escape) => {
            if state.edit.take().is_some() {
                shell.capture_event();
            } else if state.keytips {
                if state.keytips_strip {
                    state.keytips = false;
                } else {
                    state.keytips_strip = true;
                }
                state.keytip_buffer.clear();
                shell.capture_event();
            }
        }
        _ => {
            // Ctrl+F1 minimizes the ribbon (Windows behavior)
            if modifiers.control()
                && matches!(key, Key::Named(Named::F1))
            {
                let view = fw.view();
                let minimized = !view.minimized();
                view.set_minimized(minimized);
                close_all_popups(state);
                publish(
                    shell,
                    mapper,
                    RibbonEvent::MinimizedChanged { minimized },
                );
                fw.view_log(
                    if minimized {
                        EventType::RibbonMinimized
                    } else {
                        EventType::RibbonExpanded
                    },
                    EventLocation::Ribbon,
                    0,
                );
                shell.capture_event();
            }

            // inline editing
            if let Some(edit) = state.edit.clone() {
                match key {
                    Key::Named(Named::Enter) => {
                        let value = if edit.numeric {
                            PropValue::Decimal(edit.text.parse().unwrap_or(0.0))
                        } else {
                            PropValue::Str(edit.text.clone())
                        };
                        let key_prop = if edit.numeric {
                            PropertyKey::DecimalValue
                        } else {
                            PropertyKey::StringValue
                        };
                        state.edit = None;
                        publish(
                            shell,
                            mapper,
                            RibbonEvent::Execute {
                                command: edit.cmd,
                                verb: ExecutionVerb::Execute,
                                key: Some(key_prop),
                                value: Some(value),
                            },
                        );
                        shell.capture_event();
                    }
                    Key::Named(Named::Backspace) => {
                        if let Some(e) = state.edit.as_mut() {
                            e.text.pop();
                        }
                        shell.capture_event();
                    }
                    Key::Named(Named::Escape) => {
                        state.edit = None;
                        shell.capture_event();
                    }
                    _ => {
                        if let Some(t) = key_text {
                            for ch in t.chars() {
                                if (!edit.numeric
                                    || ch.is_ascii_digit()
                                    || (ch == '.' || ch == '-') && !edit.text.contains(ch))
                                    && let Some(e) = state.edit.as_mut()
                                {
                                    e.text.push(ch);
                                }
                            }
                        }
                        shell.capture_event();
                    }
                }
                return;
            }

            // keytips
            if state.keytips
                && let Some(t) = key_text
            {
                    for ch in t.chars().filter(|c| !c.is_control()) {
                        state.keytip_buffer.push(ch.to_ascii_uppercase());
                    }
                    if let Some(scene) = &state.scene {
                        let candidates = scene.keytips(state.keytips_strip);
                        let buf = state.keytip_buffer.clone();
                        if let Some((_, target)) =
                            candidates.iter().find(|(k, _)| *k == buf)
                            && let Some(node) = scene
                                .nodes
                                .iter()
                                .find(|n| n.target.as_ref() == Some(target))
                        {
                            let anchor = translate_rect(node.rect, origin);
                            let target = target.clone();
                            state.keytip_buffer.clear();
                            let mut events = Vec::new();
                            activate(fw, theme, state, &target, anchor, origin, &mut events);
                            for ev in events {
                                publish(shell, mapper, ev);
                            }
                            if native_popups {
                                handoff_native_popup(fw, state, anchor, origin);
                                sync_popup_visibility(fw, state, shell, mapper);
                            }
                            shell.invalidate_layout();
                            shell.request_redraw();
                            shell.capture_event();
                            return;
                        }
                        let any_prefix = candidates
                            .iter()
                            .any(|(k, _)| k.starts_with(&buf) && !buf.is_empty());
                        if !any_prefix && buf.len() > 1 {
                            // retry with just the last character
                            let last = buf.chars().last().unwrap().to_string();
                            state.keytip_buffer = last.clone();
                            if let Some((_, target)) =
                                candidates.iter().find(|(k, _)| **k == last)
                                && let Some(node) = scene
                                    .nodes
                                    .iter()
                                    .find(|n| n.target.as_ref() == Some(target))
                            {
                                let anchor = translate_rect(node.rect, origin);
                                let target = target.clone();
                                state.keytip_buffer.clear();
                                let mut events = Vec::new();
                                activate(fw, theme, state, &target, anchor, origin, &mut events);
                                for ev in events {
                                    publish(shell, mapper, ev);
                                }
                                if native_popups {
                                    handoff_native_popup(fw, state, anchor, origin);
                                    sync_popup_visibility(fw, state, shell, mapper);
                                }
                                shell.invalidate_layout();
                                shell.request_redraw();
                            }
                        } else if !any_prefix {
                            state.keytip_buffer.clear();
                        }
                    }
                    shell.capture_event();
                }
        }
    }
}

// ---------------------------------------------------------------------------
// activation (one place for widget + overlay)

fn open_popup(
    state: &mut State,
    kind: PopupKind,
    pos: Point,
    width_hint: f32,
) {
    // Opening a dropdown from inside a panel popup (collapsed group,
    // minimized tab) stacks it: closing the dropdown returns to the
    // panel instead of dropping back to the ribbon.
    let parent = match &state.popup {
        Some(p)
            if matches!(
                p.kind,
                PopupKind::OverflowGroup { .. } | PopupKind::MinimizedTab(_)
            ) =>
        {
            // opened from the panel itself
            Some(Box::new(p.clone()))
        }
        // opened from a dropdown inside the panel: keep the panel
        Some(p) => p.parent.clone(),
        None => None,
    };
    state.popup = Some(Popup {
        kind,
        origin: pos,
        width_hint,
        scroll: 0,
        hover: None,
        size: Size::ZERO,
        parent,
    });
    state.keytips = false;
    state.keytip_buffer.clear();
}

/// What kind of dropdown a command opens.
enum DropKind {
    Menu,
    Font,
    Gallery,
    Color,
}

fn drop_kind(fw: &RibbonFramework, cmd: u32) -> DropKind {
    fn find(controls: &[ControlSpec], cmd: u32) -> Option<DropKind> {
        for c in controls {
            match c {
                ControlSpec::FontControl(b)
                    if matches!(&b.command, Some(crate::spec::CommandRef::Id(id)) if *id == cmd) =>
                {
                    return Some(DropKind::Font)
                }
                ControlSpec::InRibbonGallery(g)
                    if g.popup
                        && matches!(&g.command, Some(crate::spec::CommandRef::Id(id)) if *id == cmd) =>
                {
                    return Some(DropKind::Gallery)
                }
                ControlSpec::ColorPicker(c)
                    if matches!(&c.command, Some(crate::spec::CommandRef::Id(id)) if *id == cmd) =>
                {
                    return Some(DropKind::Color)
                }
                ControlSpec::ControlGroup { controls } => {
                    if let Some(k) = find(controls, cmd) {
                        return Some(k);
                    }
                }
                _ => {}
            }
        }
        None
    }
    if let Ok(spec) = fw.spec() {
        for tab in &spec.tabs {
            for group in &tab.groups {
                if let Some(k) = find(&group.controls, cmd) {
                    return k;
                }
            }
        }
    }
    DropKind::Menu
}

/// Execute the semantic action behind a [`Target`].
///
/// `anchor` is the target node's rectangle in window coordinates,
/// `origin` the ribbon widget's top-left in window coordinates.
pub(crate) fn activate(
    fw: &RibbonFramework,
    theme: &Theme,
    state: &mut State,
    target: &Target,
    anchor: Rectangle,
    origin: Point,
    events: &mut Vec<RibbonEvent>,
) {
    let view = fw.view();
    let below = Point::new(anchor.x, anchor.y + anchor.height + 1.0);
    // disabled commands never execute and their dropdowns never open
    // (their buttons still show tooltips)
    let gated = match target {
        Qat(c) | Exec(c) | SplitMain(c) | Help(c) | Toggle(c) | MenuItem(c)
        | SplitDrop(c) | DropDown(c) => Some(*c),
        _ => None,
    };
    if let Some(c) = gated
        && !fw.command_enabled(c)
    {
        return;
    }
    match target {
        AppMenu => {
            open_popup(state, PopupKind::AppMenu, below, anchor.width);
            fw.view_log(EventType::ApplicationMenuOpened, EventLocation::ApplicationMenu, 0);
        }
        Tab(i) => {
            view.select_tab(*i);
            if let Ok(spec) = fw.spec() {
                let id = spec.tabs.get(*i).map(|t| t.id.clone()).unwrap_or_default();
                events.push(RibbonEvent::TabActivated { tab: id });
            }
            fw.view_log(EventType::TabActivated, EventLocation::Ribbon, 0);
            if view.minimized() {
                let width = state
                    .scene
                    .as_ref()
                    .map(|s| s.size.width)
                    .unwrap_or(800.0);
                open_popup(
                    state,
                    PopupKind::MinimizedTab(*i),
                    Point::new(
                        origin.x,
                        anchor.y + anchor.height - popup::MINIMIZED_POPUP_OVERLAP,
                    ),
                    width,
                );
            }
        }
        Qat(cmd) | Exec(cmd) | SplitMain(cmd) | Help(cmd) => {
            events.push(RibbonEvent::Execute {
                command: *cmd,
                verb: ExecutionVerb::Execute,
                key: None,
                value: None,
            });
            close_all_popups(state);
        }
        Toggle(cmd) => {
            let cur = fw
                .cached(*cmd, PropertyKey::BooleanValue)
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            events.push(RibbonEvent::Execute {
                command: *cmd,
                verb: ExecutionVerb::Execute,
                key: Some(PropertyKey::BooleanValue),
                value: Some(PropValue::Bool(!cur)),
            });
            close_all_popups(state);
        }
        SplitDrop(cmd) | DropDown(cmd) => {
            let kind = match drop_kind(fw, *cmd) {
                DropKind::Menu => PopupKind::Menu { cmd: *cmd, path: Vec::new() },
                DropKind::Font => PopupKind::Font { cmd: *cmd },
                DropKind::Gallery => PopupKind::Gallery { cmd: *cmd },
                DropKind::Color => PopupKind::Color { cmd: *cmd },
            };
            open_popup(state, kind, below, anchor.width);
            fw.view_log(EventType::MenuOpened, EventLocation::Ribbon, *cmd);
        }
        SubMenu(idx, depth) => {
            if let Some(p) = state.popup.as_mut() {
                match &mut p.kind {
                    PopupKind::Menu { path, .. }
                    | PopupKind::ContextMenu { path, .. } => {
                        path.truncate(*depth);
                        if path.last() == Some(idx) {
                            path.pop();
                        } else {
                            path.push(*idx);
                        }
                    }
                    _ => {}
                }
            }
        }
        MenuItem(cmd) => {
            events.push(RibbonEvent::Execute {
                command: *cmd,
                verb: ExecutionVerb::Execute,
                key: None,
                value: None,
            });
            close_all_popups(state);
            fw.view_log(EventType::CommandExecuted, EventLocation::Ribbon, *cmd);
        }
        RecentItem(cmd, i) => {
            events.push(RibbonEvent::Execute {
                command: *cmd,
                verb: ExecutionVerb::Execute,
                key: Some(PropertyKey::SelectedItem),
                value: Some(PropValue::UInt(*i as u32)),
            });
            close_all_popups(state);
        }
        RecentPin(cmd, i) => {
            // the handler toggles the pin state of row `i`
            events.push(RibbonEvent::Execute {
                command: *cmd,
                verb: ExecutionVerb::Execute,
                key: Some(PropertyKey::Pinned),
                value: Some(PropValue::UInt(*i as u32)),
            });
        }
        ComboMain(cmd) => {
            let text = fw
                .cached(*cmd, PropertyKey::StringValue)
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            state.edit = Some(EditState {
                cmd: *cmd,
                text,
                numeric: false,
            });
        }
        ComboDrop(cmd) => {
            open_popup(state, PopupKind::Combo { cmd: *cmd }, below, anchor.width);
            fw.view_log(EventType::MenuOpened, EventLocation::Ribbon, *cmd);
        }
        ComboItem(cmd, i) => {
            let label = fw
                .cached(*cmd, PropertyKey::ItemsSource)
                .and_then(|v| v.as_collection().cloned())
                .and_then(|c| c.lock().ok()?.label_of(*i))
                .unwrap_or_default();
            events.push(RibbonEvent::Execute {
                command: *cmd,
                verb: ExecutionVerb::Execute,
                key: Some(PropertyKey::SelectedItem),
                value: Some(PropValue::UInt(*i as u32)),
            });
            events.push(RibbonEvent::Execute {
                command: *cmd,
                verb: ExecutionVerb::Execute,
                key: Some(PropertyKey::StringValue),
                value: Some(PropValue::Str(label)),
            });
            close_all_popups(state);
        }
        SpinnerUp(cmd) | SpinnerDown(cmd) => {
            let sign = if matches!(target, SpinnerUp(_)) { 1.0 } else { -1.0 };
            let value = fw
                .cached(*cmd, PropertyKey::DecimalValue)
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let increment = fw
                .cached(*cmd, PropertyKey::Increment)
                .and_then(|v| v.as_f64())
                .unwrap_or(1.0);
            let min = fw
                .cached(*cmd, PropertyKey::MinValue)
                .and_then(|v| v.as_f64())
                .unwrap_or(f64::MIN);
            let max = fw
                .cached(*cmd, PropertyKey::MaxValue)
                .and_then(|v| v.as_f64())
                .unwrap_or(f64::MAX);
            let new = (value + sign * increment).clamp(min, max);
            events.push(RibbonEvent::Execute {
                command: *cmd,
                verb: ExecutionVerb::Execute,
                key: Some(PropertyKey::DecimalValue),
                value: Some(PropValue::Decimal(new)),
            });
        }
        SpinnerText(cmd) => {
            let text = format_spinner(fw, *cmd);
            state.edit = Some(EditState {
                cmd: *cmd,
                text,
                numeric: true,
            });
        }
        GalleryItem { cmd, index, popup } => {
            events.push(RibbonEvent::Execute {
                command: *cmd,
                verb: ExecutionVerb::Execute,
                key: Some(PropertyKey::SelectedItem),
                value: Some(PropValue::UInt(*index as u32)),
            });
            // a committed switch cancels a live preview and disables
            // previewing for the double-click window
            if let Some((c, i)) = state.previewed.take() {
                events.push(preview_event(ExecutionVerb::CancelPreview, c, i));
            }
            state.gallery_dwell_since = None;
            state.preview_cooldown = Some(Instant::now());
            if *popup {
                close_all_popups(state);
            }
        }
        GalleryScrollH(cmd, delta) => {
            let entry = state.gallery_scroll.entry(*cmd).or_insert(0);
            *entry = (*entry as i32 + delta).max(0) as usize;
        }
        GalleryScrollV(_, delta) => {
            if let Some(p) = state.popup.as_mut() {
                p.scroll = (p.scroll as i32 + delta).max(0) as usize;
            }
        }
        FontFamily(cmd, family) => {
            let mut props = fw
                .cached(*cmd, PropertyKey::FontProperties)
                .and_then(|v| v.as_font().cloned())
                .unwrap_or_default();
            props.family = Some(family.clone());
            events.push(RibbonEvent::Execute {
                command: *cmd,
                verb: ExecutionVerb::Execute,
                key: Some(PropertyKey::FontProperties),
                value: Some(PropValue::Font(Box::new(props))),
            });
        }
        FontSize(cmd, size) => {
            let mut props = fw
                .cached(*cmd, PropertyKey::FontProperties)
                .and_then(|v| v.as_font().cloned())
                .unwrap_or_default();
            props.size = size.parse().ok();
            events.push(RibbonEvent::Execute {
                command: *cmd,
                verb: ExecutionVerb::Execute,
                key: Some(PropertyKey::FontProperties),
                value: Some(PropValue::Font(Box::new(props))),
            });
        }
        FontToggle(cmd, which) => {
            let mut props = fw
                .cached(*cmd, PropertyKey::FontProperties)
                .and_then(|v| v.as_font().cloned())
                .unwrap_or_default();
            props.toggle(*which);
            events.push(RibbonEvent::Execute {
                command: *cmd,
                verb: ExecutionVerb::Execute,
                key: Some(PropertyKey::FontProperties),
                value: Some(PropValue::Font(Box::new(props))),
            });
        }
        FontGrow(cmd) | FontShrink(cmd) => {
            let grow = matches!(target, FontGrow(_));
            events.push(RibbonEvent::Execute {
                command: *cmd,
                verb: ExecutionVerb::Execute,
                key: Some(PropertyKey::FontPropertiesDeltaSize),
                value: Some(PropValue::UInt(
                    if grow {
                        crate::enums::FontDeltaSize::Grow as u32
                    } else {
                        crate::enums::FontDeltaSize::Shrink as u32
                    },
                )),
            });
        }
        ColorMain(cmd) => {
            let color = fw
                .cached(*cmd, PropertyKey::Color)
                .and_then(|v| v.as_color())
                .unwrap_or(0xC00000);
            events.push(RibbonEvent::Execute {
                command: *cmd,
                verb: ExecutionVerb::Execute,
                key: Some(PropertyKey::Color),
                value: Some(PropValue::UInt(color)),
            });
            close_all_popups(state);
        }
        ColorDrop(cmd) => {
            open_popup(state, PopupKind::Color { cmd: *cmd }, below, anchor.width);
        }
        ColorSwatch { cmd, sel } => {
            match sel {
                SwatchSel::Automatic => {
                    events.push(RibbonEvent::Execute {
                        command: *cmd,
                        verb: ExecutionVerb::Execute,
                        key: Some(PropertyKey::ColorType),
                        value: Some(PropValue::UInt(
                            crate::enums::SwatchColorType::Automatic as u32,
                        )),
                    });
                }
                SwatchSel::NoColor => {
                    events.push(RibbonEvent::Execute {
                        command: *cmd,
                        verb: ExecutionVerb::Execute,
                        key: Some(PropertyKey::ColorType),
                        value: Some(PropValue::UInt(
                            crate::enums::SwatchColorType::NoColor as u32,
                        )),
                    });
                }
                SwatchSel::MoreColors => {
                    events.push(RibbonEvent::Execute {
                        command: *cmd,
                        verb: ExecutionVerb::Execute,
                        key: None,
                        value: None,
                    });
                }
                other => {
                    let rgb = resolve_swatch(fw, *cmd, state, other);
                    if let Some(rgb) = rgb {
                        state
                            .color_recent
                            .entry(*cmd)
                            .or_default()
                            .retain(|c| *c != rgb);
                        let recents = state.color_recent.entry(*cmd).or_default();
                        recents.insert(0, rgb);
                        recents.truncate(10);
                        events.push(RibbonEvent::Execute {
                            command: *cmd,
                            verb: ExecutionVerb::Execute,
                            key: Some(PropertyKey::Color),
                            value: Some(PropValue::UInt(rgb)),
                        });
                    }
                }
            }
            close_all_popups(state);
        }
        Overflow => {
            open_popup(state, PopupKind::Overflow, below, anchor.width);
        }
        OverflowGroup(tab, group) => {
            // A popup opened from the overflow « menu flies out to the
            // right of its row; a collapsed (popup-scale) group button
            // drops down below the ribbon like a gallery.
            let is_overflow_row = matches!(
                &state.popup,
                Some(p) if matches!(p.kind, PopupKind::Overflow)
            );
            let pos = if is_overflow_row {
                Point::new(anchor.x + anchor.width + 2.0, anchor.y)
            } else {
                below
            };
            open_popup(
                state,
                PopupKind::OverflowGroup {
                    tab: *tab,
                    group: *group,
                },
                pos,
                0.0,
            );
        }
        QatMenu => {
            open_popup(state, PopupKind::QatMenu, below, anchor.width);
        }
        QatMenuItem(cmd) => {
            let mut qat = view.qat_commands();
            if let Some(pos) = qat.iter().position(|c| c == cmd) {
                qat.remove(pos);
            } else {
                qat.push(*cmd);
            }
            view.set_qat_commands(qat.clone());
            events.push(RibbonEvent::QatChanged { commands: qat });
        }
        QatDockToggle => {
            let dock = if view.qat_dock() == crate::enums::ControlDock::Top {
                crate::enums::ControlDock::Bottom
            } else {
                crate::enums::ControlDock::Top
            };
            view.set_qat_dock(dock);
            close_all_popups(state);
        }
        Minimize => {
            let minimized = !view.minimized();
            view.set_minimized(minimized);
            close_all_popups(state);
            events.push(RibbonEvent::MinimizedChanged { minimized });
            fw.view_log(
                if minimized {
                    EventType::RibbonMinimized
                } else {
                    EventType::RibbonExpanded
                },
                EventLocation::Ribbon,
                0,
            );
        }
    }
    let _ = theme;
}

fn resolve_swatch(
    fw: &RibbonFramework,
    cmd: u32,
    state: &State,
    sel: &SwatchSel,
) -> Option<u32> {
    let theme_colors = fw
        .cached(cmd, PropertyKey::ThemeColors)
        .and_then(|v| match v {
            PropValue::ColorList(c) => Some(c),
            _ => None,
        })
        .unwrap_or_else(|| crate::theme::THEME_COLORS.to_vec());
    let standard_colors = fw
        .cached(cmd, PropertyKey::StandardColors)
        .and_then(|v| match v {
            PropValue::ColorList(c) => Some(c),
            _ => None,
        })
        .unwrap_or_else(|| crate::theme::STANDARD_COLORS.to_vec());
    match sel {
        SwatchSel::Theme(i) => theme_colors.get(*i).copied(),
        SwatchSel::Standard(i) => standard_colors.get(*i).copied(),
        SwatchSel::Recent(i) => state
            .color_recent
            .get(&cmd)
            .and_then(|c| c.get(*i).copied()),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// scene drawing

/// Draw a scene at `origin` (widget position within the window).
pub fn draw_scene<Renderer>(
    scene: &Scene,
    renderer: &mut Renderer,
    origin: Point,
    viewport: &Rectangle,
    theme: &Theme,
    font: Font,
    alpha: f32,
) where
    Renderer: iced::advanced::Renderer
        + text::Renderer
        + svg::Renderer
        + iced::advanced::image::Renderer<Handle = iced::widget::image::Handle>,
{
    renderer.with_layer(*viewport, |renderer| {
        for node in &scene.nodes {
            let rect = Rectangle {
                x: node.rect.x + origin.x,
                y: node.rect.y + origin.y,
                ..node.rect
            };
            match &node.cmd {
                Cmd::Quad {
                    fill,
                    border,
                    radius,
                } => {
                    let background: Background = match fill {
                        Fill::Color(c) => Background::Color(c.scale_alpha(alpha)),
                        Fill::Gradient(top, bottom) => {
                            Background::Gradient(iced::Gradient::Linear(
                                iced::gradient::Linear::new(
                                    std::f32::consts::FRAC_PI_2,
                                )
                                .add_stop(0.0, top.scale_alpha(alpha))
                                .add_stop(1.0, bottom.scale_alpha(alpha)),
                            ))
                        }
                        Fill::GradientV(top, bottom) => {
                            Background::Gradient(iced::Gradient::Linear(
                                iced::gradient::Linear::new(std::f32::consts::PI)
                                    .add_stop(0.0, top.scale_alpha(alpha))
                                    .add_stop(1.0, bottom.scale_alpha(alpha)),
                            ))
                        }
                    };
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: rect,
                            border: iced::Border {
                                color: border
                                    .map(|(c, _)| c.scale_alpha(alpha))
                                    .unwrap_or(Color::TRANSPARENT),
                                width: border.map(|(_, w)| w).unwrap_or(0.0),
                                radius: (*radius).into(),
                            },
                            shadow: iced::Shadow::default(),
                            snap: true,
                        },
                        background,
                    );
                }
                Cmd::Text {
                    text: content,
                    size,
                    color,
                    halign,
                    valign,
                    bold,
                } => {
                    if content.is_empty() {
                        continue;
                    }
                    // never let a label spill outside its box
                    let clip = rect.expand(2.0).intersection(viewport).unwrap_or(rect);
                    // iced's cached-text pipeline treats `position` as the
                    // alignment anchor: for Center/Right (and Center/
                    // Bottom vertical) the point must be the box edge/
                    // center the text should align to.
                    let anchor = Point::new(
                        match halign {
                            iced::alignment::Horizontal::Left => rect.x,
                            iced::alignment::Horizontal::Center => {
                                rect.x + rect.width / 2.0
                            }
                            iced::alignment::Horizontal::Right => rect.x + rect.width,
                        },
                        match valign {
                            iced::alignment::Vertical::Top => rect.y,
                            iced::alignment::Vertical::Center => {
                                rect.y + rect.height / 2.0
                            }
                            iced::alignment::Vertical::Bottom => {
                                rect.y + rect.height
                            }
                        },
                    );
                    let passes: &[f32] = if *bold { &[0.0, 0.4] } else { &[0.0] };
                    for dx in passes {
                        renderer.fill_text(
                            text::Text {
                                content: content.clone(),
                                bounds: rect.size(),
                                size: (*size).into(),
                                line_height: text::LineHeight::Absolute(
                                    (*size * 1.2).into(),
                                ),
                                font,
                                align_x: (*halign).into(),
                                align_y: *valign,
                                shaping: text::Shaping::Basic,
                                wrapping: text::Wrapping::None,
                                ellipsis: text::Ellipsis::default(),
                                hint_factor: None,
                            },
                            Point::new(anchor.x + dx, anchor.y),
                            color.scale_alpha(alpha),
                            clip,
                        );
                    }
                }
                Cmd::Svg {
                    image,
                    tint,
                    opacity,
                } => {
                    let clip = rect.intersection(viewport).unwrap_or(rect);
                    // icons drawn dimmed are disabled ones: in the
                    // "gray_scaled_faded" style they are additionally
                    // desaturated
                    // disabled detection uses the original opacity (the
                    // fade-out alpha must not gray every icon)
                    let gray =
                        *opacity < 1.0 && theme.grayscale_disabled;
                    let opacity = *opacity * alpha;
                    let handle = if gray {
                        image.handle_gray(rect.height as u32)
                    } else {
                        image.handle(rect.height as u32)
                    };
                    match handle {
                        crate::image::IconHandle::Svg(handle) => {
                            renderer.draw_svg(
                                svg::Svg {
                                    handle,
                                    color: *tint,
                                    rotation: iced::Radians(0.0),
                                    opacity,
                                },
                                rect,
                                clip,
                            );
                        }
                        crate::image::IconHandle::Raster(handle) => {
                            // Image: pub fields now (no builder methods)
                            let mut image = iced::advanced::image::Image::new(handle);
                            image.opacity = opacity;
                            renderer.draw_image(
                                image,
                                rect,
                                clip,
                            );
                        }
                    }
                }
                Cmd::KeytipBadge { text: k, anchor } => {
                    let badge = Rectangle::new(
                        Point::new(anchor.x + origin.x, anchor.y + origin.y),
                        Size::new(17.0, 13.0),
                    );
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: badge,
                            border: iced::Border {
                                color: crate::theme::shade(theme.keytip_bg, 0.7),
                                width: theme.border_scale,
                                radius: theme.button_radius.into(),
                            },
                            shadow: iced::Shadow::default(),
                            snap: true,
                        },
                        Background::Color(theme.keytip_bg),
                    );
                    renderer.fill_text(
                        text::Text {
                            content: k.clone(),
                            bounds: badge.size(),
                            size: 9.0.into(),
                            line_height: text::LineHeight::Absolute(11.0.into()),
                            font,
                            align_x: iced::alignment::Horizontal::Center.into(),
                            align_y: iced::alignment::Vertical::Center,
                            shaping: text::Shaping::Basic,
                            wrapping: text::Wrapping::None,
                            ellipsis: text::Ellipsis::default(),
                            hint_factor: None,
                        },
                        badge.position(),
                        theme.keytip_text,
                        *viewport,
                    );
                }
                Cmd::Hit => {}
            }
        }
    });
}
