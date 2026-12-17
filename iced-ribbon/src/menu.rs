//! Shared data-driven menu scenes and in-window hosts.
//!
//! Ribbon dropdowns and application context menus use the same geometry,
//! drawing, hit testing, and border-aware placement. Applications retain
//! ownership of menu construction and command dispatch.

use iced::Widget as _;
use iced::advanced::widget::{Tree, Widget};
use iced::advanced::{Layout, Shell, layout, overlay, renderer};
use iced::alignment::{Horizontal, Vertical};
use iced::mouse;
use iced::{Color, Element, Font, Length, Point, Rectangle, Size, Vector};

use crate::image::UiImage;
use crate::theme::Theme;
use crate::widget::scene::{Cmd, Fill, Node, Scene};
use crate::widget::state::Target;
use crate::widget::{draw_scene, text_measure};

#[derive(Clone, Debug)]
pub enum Entry {
    Separator,
    Item(Item),
}

#[derive(Clone, Debug)]
pub struct Item {
    /// Application or ribbon command carried by [`Target::MenuItem`].
    pub command: u32,
    pub label: String,
    pub shortcut: String,
    pub image: Option<UiImage>,
    pub enabled: bool,
    pub bold: bool,
    pub checked: bool,
    /// Ribbon-style separator attached to this item; unlike a standalone
    /// [`Entry::Separator`], this does not change submenu indices.
    pub separator_before: bool,
    pub children: Vec<Entry>,
    /// Optional ribbon command used for tooltips.
    pub tooltip: Option<u32>,
}

impl Item {
    pub fn new(command: u32, label: impl Into<String>) -> Self {
        Self {
            command,
            label: label.into(),
            shortcut: String::new(),
            image: None,
            enabled: true,
            bold: false,
            checked: false,
            separator_before: false,
            children: Vec::new(),
            tooltip: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub min_width: f32,
    pub item_height: f32,
    pub gutter: f32,
    pub icon_size: f32,
    pub separator_height: f32,
    pub pad_h: f32,
    pub font_size: f32,
    pub corner_radius: f32,
    pub border_width: f32,
    pub vertical_padding: f32,
    pub shortcut_gap: f32,
    pub submenu_arrow_width: f32,
    /// Draw the ribbon's vertical divider after the icon gutter.
    pub icon_rule: bool,
}

impl Default for Metrics {
    fn default() -> Self {
        Self {
            min_width: 120.0,
            item_height: 25.0,
            gutter: 30.0,
            icon_size: 16.0,
            separator_height: 4.0,
            pad_h: 4.0,
            font_size: 12.0,
            corner_radius: 2.0,
            border_width: 1.0,
            vertical_padding: 2.0,
            shortcut_gap: 18.0,
            submenu_arrow_width: 16.0,
            icon_rule: true,
        }
    }
}

impl Metrics {
    /// The shared menu layout used by ribbon dropdowns/context popups
    /// and application context menus.
    pub fn ribbon_popup(font_size: f32, border_width: f32) -> Self {
        Self {
            min_width: 120.0,
            font_size,
            border_width,
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MenuTheme {
    pub background: Color,
    pub border: Color,
    pub text: Color,
    pub text_disabled: Color,
    pub shortcut: Color,
    pub hover: Color,
    pub hover_border: Option<Color>,
    pub separator: Color,
    pub checked: Color,
    pub shadow: Color,
    pub border_width: f32,
}

impl MenuTheme {
    pub fn from_ribbon(theme: &Theme) -> Self {
        Self {
            background: theme.popup_bg,
            border: theme.popup_border,
            text: theme.text,
            text_disabled: theme.text_disabled,
            shortcut: theme.group_label,
            hover: theme.hover_bg,
            hover_border: theme.hover_border,
            separator: theme.group_separator,
            checked: theme.selection,
            shadow: Color::TRANSPARENT,
            border_width: theme.border_scale,
        }
    }
}

/// Events produced by the standalone menu widget/host. Returning `None`
/// from the mapper lets an application ignore events it does not use.
#[derive(Clone, Debug)]
pub enum Event {
    Hover(Option<Target>),
    Activate(Target),
    Close,
}

pub type Mapper<Message> = fn(Event) -> Option<Message>;

fn quad(scene: &mut Scene, rect: Rectangle, fill: Color, border: Option<(Color, f32)>, radius: f32) {
    scene.push(Node::new(
        rect,
        Cmd::Quad {
            fill: Fill::Color(fill),
            border,
            radius,
        },
    ));
}

fn text(
    scene: &mut Scene,
    rect: Rectangle,
    value: impl Into<String>,
    size: f32,
    color: Color,
    bold: bool,
) {
    scene.push(Node::new(
        rect,
        Cmd::Text {
            text: value.into(),
            size,
            color,
            halign: Horizontal::Left,
            valign: Vertical::Center,
            bold,
        },
    ));
}

fn height(entries: &[Entry], metrics: &Metrics) -> f32 {
    entries
        .iter()
        .map(|entry| match entry {
            Entry::Separator => metrics.separator_height,
            Entry::Item(item) => {
                metrics.item_height
                    + if item.separator_before { metrics.separator_height } else { 0.0 }
            }
        })
        .sum::<f32>()
        + 2.0 * metrics.vertical_padding
}

fn measure_width(
    entries: &[Entry],
    metrics: &Metrics,
    measure: &dyn Fn(&str, f32, bool) -> f32,
) -> f32 {
    let mut width = metrics.min_width;
    for entry in entries {
        let Entry::Item(item) = entry else { continue };
        let label = measure(&item.label, metrics.font_size, item.bold);
        let shortcut = if item.shortcut.is_empty() {
            0.0
        } else {
            metrics.shortcut_gap + measure(&item.shortcut, metrics.font_size, false)
        };
        let arrow = if item.children.is_empty() {
            0.0
        } else {
            metrics.submenu_arrow_width
        };
        let row = metrics.border_width
            + metrics.gutter
            + label
            + shortcut
            + arrow
            + metrics.pad_h * 2.0;
        width = width.max(row);
    }
    width.ceil()
}

/// Entry index at a menu-local y coordinate. Separators and padding do
/// not hover. This mirrors [`scene`] without allocating a scene.
pub fn hover_at(entries: &[Entry], y: f32, metrics: &Metrics) -> Option<usize> {
    let mut top = metrics.vertical_padding;
    for (index, entry) in entries.iter().enumerate() {
        let (item, separator_before) = match entry {
            Entry::Item(item) => (true, item.separator_before),
            Entry::Separator => (false, false),
        };
        let row_height = if item { metrics.item_height } else { metrics.separator_height };
        let extra = if separator_before { metrics.separator_height } else { 0.0 };
        if y >= top + extra && y < top + extra + row_height {
            return item.then_some(index);
        }
        top += row_height + extra;
    }
    None
}

/// Allocation-free adapter for applications with their own item model.
pub fn hover_at_by<T>(
    entries: &[T],
    y: f32,
    metrics: &Metrics,
    is_item: impl Fn(&T) -> bool,
) -> Option<usize> {
    let mut top = metrics.vertical_padding;
    for (index, entry) in entries.iter().enumerate() {
        let item = is_item(entry);
        let row_height = if item { metrics.item_height } else { metrics.separator_height };
        if y >= top && y < top + row_height {
            return item.then_some(index);
        }
        top += row_height;
    }
    None
}

struct SceneContext<'a> {
    metrics: &'a Metrics,
    theme: &'a MenuTheme,
    measure: &'a dyn Fn(&str, f32, bool) -> f32,
    hover: Option<&'a Target>,
}

fn draw_level(
    scene: &mut Scene,
    entries: &[Entry],
    origin: Point,
    width: f32,
    level: usize,
    open_path: &[usize],
    ctx: &SceneContext,
) {
    let metrics = ctx.metrics;
    let theme = ctx.theme;
    let measure = ctx.measure;
    let hover = ctx.hover;
    let panel = Rectangle::new(origin, Size::new(width, height(entries, metrics)));
    if theme.shadow.a > 0.0 {
        quad(
            scene,
            Rectangle::new(origin + Vector::new(2.0, 2.0), panel.size()),
            theme.shadow,
            None,
            metrics.corner_radius,
        );
    }
    quad(
        scene,
        panel,
        theme.background,
        Some((theme.border, theme.border_width)),
        metrics.corner_radius,
    );
    if metrics.icon_rule {
        quad(
            scene,
            Rectangle::new(
                Point::new(origin.x + metrics.gutter - 4.0, origin.y + metrics.vertical_padding),
                Size::new(
                    theme.border_width,
                    (panel.height - 2.0 * metrics.vertical_padding).max(0.0),
                ),
            ),
            theme.separator,
            None,
            0.0,
        );
    }

    let mut y = origin.y + metrics.vertical_padding;
    for (index, entry) in entries.iter().enumerate() {
        match entry {
            Entry::Separator => {
                let line_y = y + metrics.separator_height / 2.0;
                quad(
                    scene,
                    Rectangle::new(
                        Point::new(origin.x + metrics.border_width + metrics.gutter, line_y),
                        Size::new(
                            (width - metrics.gutter - metrics.pad_h - 2.0 * metrics.border_width)
                                .max(0.0),
                            theme.border_width,
                        ),
                    ),
                    theme.separator,
                    None,
                    0.0,
                );
                y += metrics.separator_height;
            }
            Entry::Item(item) => {
                if item.separator_before {
                    quad(
                        scene,
                        Rectangle::new(
                            Point::new(
                                origin.x + metrics.border_width + metrics.gutter,
                                y + metrics.separator_height / 2.0,
                            ),
                            Size::new(
                                (width - metrics.gutter - metrics.pad_h - 2.0 * metrics.border_width)
                                    .max(0.0),
                                theme.border_width,
                            ),
                        ),
                        theme.separator,
                        None,
                        0.0,
                    );
                    y += metrics.separator_height;
                }
                let row = Rectangle::new(
                    Point::new(origin.x + metrics.border_width, y),
                    Size::new(
                        (width - 2.0 * metrics.border_width).max(0.0),
                        metrics.item_height,
                    ),
                );
                let has_children = !item.children.is_empty();
                let target = if has_children {
                    Target::SubMenu(index, level)
                } else {
                    Target::MenuItem(item.command)
                };
                if item.enabled && hover == Some(&target) {
                    quad(
                        scene,
                        row,
                        theme.hover,
                        theme.hover_border.map(|color| (color, theme.border_width)),
                        0.0,
                    );
                }
                if item.enabled {
                    let mut node = Node::new(row, Cmd::Hit).target(target);
                    if let Some(tooltip) = item.tooltip {
                        node = node.tip(tooltip);
                    }
                    scene.push(node);
                }

                let icon_rect = Rectangle::new(
                    Point::new(
                        origin.x + metrics.border_width + (metrics.gutter - metrics.icon_size) / 2.0,
                        y + (metrics.item_height - metrics.icon_size) / 2.0,
                    ),
                    Size::new(metrics.icon_size, metrics.icon_size),
                );
                if item.checked {
                    scene.push(Node::new(
                        icon_rect,
                        Cmd::Text {
                            text: "✓".into(),
                            size: metrics.font_size,
                            color: theme.checked,
                            halign: Horizontal::Center,
                            valign: Vertical::Center,
                            bold: false,
                        },
                    ));
                } else if let Some(image) = &item.image {
                    scene.push(Node::new(
                        icon_rect,
                        Cmd::Svg {
                            image: image.clone(),
                            tint: None,
                            opacity: if item.enabled { 1.0 } else { 0.35 },
                        },
                    ));
                }

                let text_x = origin.x + metrics.border_width + metrics.gutter;
                let label_width = measure(&item.label, metrics.font_size, item.bold);
                text(
                    scene,
                    Rectangle::new(
                        Point::new(text_x, y),
                        Size::new(label_width, metrics.item_height),
                    ),
                    item.label.clone(),
                    metrics.font_size,
                    if item.enabled { theme.text } else { theme.text_disabled },
                    item.bold,
                );
                if !item.shortcut.is_empty() {
                    let shortcut_width = measure(&item.shortcut, metrics.font_size, false);
                    text(
                        scene,
                        Rectangle::new(
                            Point::new(text_x + label_width + metrics.shortcut_gap, y),
                            Size::new(shortcut_width, metrics.item_height),
                        ),
                        item.shortcut.clone(),
                        metrics.font_size,
                        theme.shortcut,
                        false,
                    );
                }
                if has_children {
                    scene.push(Node::new(
                        Rectangle::new(
                            Point::new(
                                origin.x + width - metrics.submenu_arrow_width,
                                y + (metrics.item_height - 10.0) / 2.0,
                            ),
                            Size::new(10.0, 10.0),
                        ),
                        Cmd::Svg {
                            image: UiImage::Icon("keytip_arrow"),
                            tint: None,
                            opacity: if item.enabled { 0.7 } else { 0.3 },
                        },
                    ));
                }
                y += metrics.item_height;
            }
        }
    }

    if let Some(&open_index) = open_path.first()
        && let Some(Entry::Item(parent)) = entries.get(open_index)
        && !parent.children.is_empty()
    {
        let mut parent_y = metrics.vertical_padding;
        for entry in &entries[..open_index] {
            parent_y += match entry {
                Entry::Separator => metrics.separator_height,
                Entry::Item(item) => {
                    metrics.item_height
                        + if item.separator_before { metrics.separator_height } else { 0.0 }
                }
            };
        }
        let child_width = measure_width(&parent.children, metrics, measure);
        draw_level(
            scene,
            &parent.children,
            origin + Vector::new(width, parent_y),
            child_width,
            level + 1,
            &open_path[1..],
            ctx,
        );
    }
}

/// Build the complete menu scene, including every open submenu level.
pub fn scene(
    entries: &[Entry],
    open_path: &[usize],
    hover: Option<&Target>,
    metrics: &Metrics,
    theme: &MenuTheme,
    measure: &dyn Fn(&str, f32, bool) -> f32,
) -> Scene {
    let mut scene = Scene::new(Size::ZERO);
    let ctx = SceneContext {
        metrics,
        theme,
        measure,
        hover,
    };
    draw_level(
        &mut scene,
        entries,
        Point::ORIGIN,
        measure_width(entries, metrics, measure),
        0,
        open_path,
        &ctx,
    );
    scene.size = scene.nodes.iter().fold(Size::ZERO, |size, node| {
        Size::new(
            size.width.max(node.rect.x + node.rect.width),
            size.height.max(node.rect.y + node.rect.height),
        )
    });
    scene
}

/// Flip at window edges and clamp oversized menus to the visible margin.
pub fn position(origin: Point, width_hint: f32, size: Size, window: Size) -> Point {
    const MARGIN: f32 = 2.0;
    let mut x = origin.x;
    let mut y = origin.y;
    if x + size.width > window.width - MARGIN {
        let right_aligned = origin.x + width_hint - size.width;
        x = if right_aligned >= MARGIN {
            right_aligned
        } else {
            window.width - size.width - MARGIN
        };
    }
    if y + size.height > window.height - MARGIN {
        let above = origin.y - size.height;
        y = if above >= MARGIN {
            above
        } else {
            window.height - size.height - MARGIN
        };
    }
    Point::new(
        x.clamp(MARGIN, (window.width - size.width - MARGIN).max(MARGIN)),
        y.clamp(MARGIN, (window.height - size.height - MARGIN).max(MARGIN)),
    )
}

fn publish<Message>(shell: &mut Shell<'_, Message>, mapper: Mapper<Message>, event: Event) {
    if let Some(message) = mapper(event) {
        shell.publish(message);
    }
}

fn update_scene<Message>(
    scene: &Scene,
    event: &iced::Event,
    layout: Layout,
    cursor: mouse::Cursor,
    shell: &mut Shell<'_, Message>,
    mapper: Mapper<Message>,
    click_through: bool,
) {
    let local = cursor.position().map(|p| Point::new(p.x - layout.position().x, p.y - layout.position().y));
    match event {
        iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
            let local = Point::new(position.x - layout.position().x, position.y - layout.position().y);
            let target = scene.hit(local).and_then(|node| node.target.clone());
            publish(shell, mapper, Event::Hover(target));
            shell.capture_event();
        }
        iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
        | iced::Event::Touch(iced::touch::Event::FingerPressed { .. }) => {
            let target = local.and_then(|p| scene.hit(p)).and_then(|node| node.target.clone());
            let inside = target.is_some();
            if let Some(target) = target {
                publish(shell, mapper, Event::Activate(target));
            } else {
                publish(shell, mapper, Event::Close);
            }
            if !click_through || inside {
                shell.capture_event();
            }
        }
        iced::Event::Mouse(_) | iced::Event::Touch(_) => shell.capture_event(),
        _ => {}
    }
}

/// A laid-out scene widget used by the default stacked menu layer.
pub struct MenuWidget<Message> {
    scene: Scene,
    ribbon_theme: Theme,
    font: Font,
    mapper: Mapper<Message>,
}

impl<Message> MenuWidget<Message> {
    pub fn new(
        scene: Scene,
        ribbon_theme: Theme,
        font: Font,
        mapper: Mapper<Message>,
    ) -> Self {
        Self { scene, ribbon_theme, font, mapper }
    }
}

impl<Message> iced::advanced::widget::Meta for MenuWidget<Message> {}

impl<Message: Clone + 'static> Widget<Message, iced::Theme, iced::Renderer> for MenuWidget<Message> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.scene.size.width), Length::Fixed(self.scene.size.height))
    }

    fn layout(&mut self, tree: &mut Tree, _renderer: &iced::Renderer, _limits: &layout::Limits) {
        tree.size = self.scene.size;
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        layout: Layout,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        draw_scene(
            &self.scene,
            renderer,
            layout.position(),
            viewport,
            &self.ribbon_theme,
            self.font,
            1.0,
        );
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &iced::Event,
        layout: Layout,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        update_scene(&self.scene, event, layout, cursor, shell, self.mapper, false);
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let Some(position) = cursor.position() else { return mouse::Interaction::None };
        let local = Point::new(position.x - layout.position().x, position.y - layout.position().y);
        if self.scene.hit(local).is_some() {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }
}

/// Modal shield for the default stacked layer.
pub struct Shield<Message> {
    pub on_close: Mapper<Message>,
    pub click_through: bool,
}

impl<Message> iced::advanced::widget::Meta for Shield<Message> {}

impl<Message: Clone + 'static> Widget<Message, iced::Theme, iced::Renderer> for Shield<Message> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, tree: &mut Tree, _renderer: &iced::Renderer, limits: &layout::Limits) {
        tree.size = limits.resolve(Length::Fill, Length::Fill, Size::ZERO);
    }

    fn draw(
        &self,
        _tree: &Tree,
        _renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        _layout: Layout,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &iced::Event,
        _layout: Layout,
        _cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        match event {
            iced::Event::Mouse(mouse::Event::ButtonPressed(_))
            | iced::Event::Touch(iced::touch::Event::FingerPressed { .. }) => {
                if !shell.is_event_captured() {
                    publish(shell, self.on_close, Event::Close);
                }
                if !self.click_through {
                    shell.capture_event();
                }
            }
            iced::Event::Mouse(_) | iced::Event::Touch(_) => shell.capture_event(),
            _ => {}
        }
    }
}

/// Default stacked menu with a modal shield and bounds-aware translation.
pub fn layer<'a, Message: Clone + 'static>(
    scene: Scene,
    origin: Point,
    ribbon_theme: Theme,
    font: Font,
    mapper: Mapper<Message>,
    click_through: bool,
) -> Element<'a, Message> {
    let menu = iced::widget::float(MenuWidget::new(scene, ribbon_theme, font, mapper)).translate(
        move |bounds, viewport| {
            let position = position(origin, 0.0, bounds.size(), viewport.size());
            Vector::new(position.x - bounds.x, position.y - bounds.y)
        },
    );
    iced::widget::stack![
        Shield {
            on_close: mapper,
            click_through,
        }
        .boxed(),
        menu,
    ]
    .boxed()
}

/// Owned menu data for an independent overlay host.
pub struct Menu {
    pub entries: Vec<Entry>,
    pub open_path: Vec<usize>,
    pub hover: Option<Target>,
    pub origin: Point,
    pub metrics: Metrics,
    pub theme: MenuTheme,
    pub ribbon_theme: Theme,
}

/// Independent iced overlay host.
pub fn host<'a, Message: Clone + 'static>(
    menu: Menu,
    font: Font,
    mapper: Mapper<Message>,
    click_through: bool,
) -> Element<'a, Message> {
    Host {
        menu,
        font,
        mapper,
        click_through,
    }
    .boxed()
}

struct Host<Message> {
    menu: Menu,
    font: Font,
    mapper: Mapper<Message>,
    click_through: bool,
}

impl<Message> iced::advanced::widget::Meta for Host<Message> {}

impl<Message: Clone + 'static> Widget<Message, iced::Theme, iced::Renderer> for Host<Message> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(0.0), Length::Fixed(0.0))
    }

    fn layout(&mut self, tree: &mut Tree, _renderer: &iced::Renderer, _limits: &layout::Limits) {
        tree.size = Size::ZERO;
    }

    fn draw(
        &self,
        _tree: &Tree,
        _renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        _layout: Layout,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
    }

    fn overlay<'b>(
        &'b mut self,
        _tree: &'b mut Tree,
        _layout: Layout,
        renderer: &iced::Renderer,
        _viewport: &Rectangle,
        _translation: Vector,
        window: Size,
    ) -> Vec<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        let measure = |text: &str, size: f32, _bold: bool| text_measure(renderer, text, size, self.font);
        let menu = &self.menu;
        let scene = scene(
            &menu.entries,
            &menu.open_path,
            menu.hover.as_ref(),
            &menu.metrics,
            &menu.theme,
            &measure,
        );
        let position = position(menu.origin, 0.0, scene.size, window);
        let scene_size = scene.size;
        vec![overlay::Element::new(Box::new(MenuOverlay {
            scene,
            ribbon_theme: &menu.ribbon_theme,
            font: self.font,
            layout: Layout::new(scene_size).move_to(position),
            window,
            mapper: self.mapper,
            click_through: self.click_through,
        }))]
    }
}

struct MenuOverlay<'a, Message> {
    scene: Scene,
    ribbon_theme: &'a Theme,
    font: Font,
    layout: Layout,
    window: Size,
    mapper: Mapper<Message>,
    click_through: bool,
}

impl<Message: Clone> overlay::Overlay<Message, iced::Theme, iced::Renderer>
    for MenuOverlay<'_, Message>
{
    fn draw(
        &self,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        cursor: mouse::Cursor,
    ) {
        let _ = cursor;
        draw_scene(
            &self.scene,
            renderer,
            self.layout.position(),
            &Rectangle::with_size(self.window),
            self.ribbon_theme,
            self.font,
            1.0,
        );
    }

    fn update(
        &mut self,
        event: &iced::Event,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        shell: &mut Shell<'_, Message>,
    ) {
        update_scene(
            &self.scene,
            event,
            self.layout,
            cursor,
            shell,
            self.mapper,
            self.click_through,
        );
    }

    fn mouse_interaction(&self, cursor: mouse::Cursor, _renderer: &iced::Renderer) -> mouse::Interaction {
        let Some(position) = cursor.position() else { return mouse::Interaction::None };
        let local = Point::new(position.x - self.layout.position().x, position.y - self.layout.position().y);
        if self.scene.hit(local).is_some() {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_flips_and_clamps() {
        let window = Size::new(800.0, 600.0);
        let size = Size::new(200.0, 100.0);
        assert_eq!(position(Point::new(790.0, 590.0), 0.0, size, window), Point::new(590.0, 490.0));
        assert_eq!(
            position(Point::new(10.0, 10.0), 0.0, Size::new(900.0, 700.0), window),
            Point::new(2.0, 2.0)
        );
    }

    #[test]
    fn hover_matches_separators_and_padding() {
        let metrics = Metrics::default();
        let entries = vec![
            Entry::Item(Item::new(1, "one")),
            Entry::Separator,
            Entry::Item(Item::new(2, "two")),
        ];
        assert_eq!(hover_at(&entries, metrics.vertical_padding + 0.5, &metrics), Some(0));
        assert_eq!(hover_at(&entries, metrics.vertical_padding + metrics.item_height + 0.5, &metrics), None);
        assert_eq!(
            hover_at(
                &entries,
                metrics.vertical_padding + metrics.item_height + metrics.separator_height + 0.5,
                &metrics,
            ),
            Some(2)
        );
    }
}
