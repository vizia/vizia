use crate::context::TreeProps;
use crate::prelude::*;
use bitflags::bitflags;
use std::sync::Arc;

use crate::vg;

/// A model which can be used by views which contain a popup.
#[derive(Debug, Default, Clone)]
pub struct PopupData {
    /// The open state of the popup.
    pub is_open: bool,
}

impl From<PopupData> for bool {
    fn from(value: PopupData) -> Self {
        value.is_open
    }
}

impl Model for PopupData {
    fn event(&mut self, _: &mut EventContext, event: &mut Event) {
        event.map(|popup_event, meta| match popup_event {
            PopupEvent::Open => {
                self.is_open = true;
                meta.consume();
            }

            PopupEvent::Close => {
                self.is_open = false;
                meta.consume();
            }

            PopupEvent::Switch => {
                self.is_open ^= true;
                meta.consume();
            }
        });
    }
}

/// Events used by the [Popover] view.
#[derive(Debug)]
pub enum PopupEvent {
    /// Opens the popup.
    Open,
    /// Closes the popup.
    Close,
    /// Switches the state of the popup from closed to open or open to closed.
    Switch,
}

/// A view for displaying popup content.
pub struct Popover {
    placement: Signal<Placement>,
    show_arrow: Signal<bool>,
    arrow_size: Signal<Length>,
    should_reposition: Signal<bool>,
    on_blur: Option<Arc<dyn Fn(&mut EventContext)>>,
}

impl Popover {
    /// Creates a new [Popover] view.
    pub fn new(cx: &mut Context, content: impl FnOnce(&mut Context)) -> Handle<Self> {
        let placement = Signal::new(Placement::Bottom);
        let show_arrow = Signal::new(true);
        let arrow_size = Signal::new(Length::Value(LengthValue::Px(8.0)));
        let should_reposition = Signal::new(true);

        Self { placement, show_arrow, arrow_size, should_reposition, on_blur: None }
            .build(cx, |cx| {
                (content)(cx);
                Binding::new(cx, show_arrow, move |cx| {
                    let show_arrow = show_arrow.get();
                    if show_arrow {
                        Arrow::new(cx, placement, arrow_size);
                    }
                });
            })
            .position_type(PositionType::Absolute)
            .ignore_clipping(true)
            .space(Pixels(0.0))
    }
}

impl Popover {
    /// The size of the arrow in logical pixels, which is the default size if it is not a pixel length.
    fn arrow_size_px(&self) -> f32 {
        self.arrow_size.get().to_px().unwrap_or(8.0)
    }
}

impl View for Popover {
    fn element(&self) -> Option<&'static str> {
        Some("popup")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|window_event, meta| match window_event {
            WindowEvent::KeyDown(Code::Escape, _) => {
                if cx.focused().is_descendant_of(cx.tree, cx.current)
                    && let Some(on_blur) = &self.on_blur
                {
                    (on_blur)(cx);
                    meta.consume();
                }
            }
            // Reposition popup if there isn't enough room for it.
            WindowEvent::GeometryChanged(_) => {
                let parent_bounds = cx.parent_transformed_bounds();
                let bounds = cx.bounds();
                let window_bounds = cx.cache.get_bounds(cx.parent_window());
                let scale = cx.scale_factor();
                let arrow_size = self.arrow_size_px() * cx.scale_factor();

                let shift = if self.should_reposition.get() {
                    let mut available = AvailablePlacement::all();

                    let top_start_bounds = BoundingBox::from_min_max(
                        parent_bounds.left(),
                        parent_bounds.top() - bounds.height() - arrow_size,
                        parent_bounds.left() + bounds.width(),
                        parent_bounds.top(),
                    );

                    available.set(
                        AvailablePlacement::TOP_START,
                        window_bounds.contains(&top_start_bounds),
                    );

                    let top_bounds = BoundingBox::from_min_max(
                        parent_bounds.center().0 - bounds.width() / 2.0,
                        parent_bounds.top() - bounds.height() - arrow_size,
                        parent_bounds.center().0 + bounds.width() / 2.0,
                        parent_bounds.top(),
                    );

                    available.set(AvailablePlacement::TOP, window_bounds.contains(&top_bounds));

                    let top_end_bounds = BoundingBox::from_min_max(
                        parent_bounds.right() - bounds.width(),
                        parent_bounds.top() - bounds.height() - arrow_size,
                        parent_bounds.right(),
                        parent_bounds.top(),
                    );

                    available
                        .set(AvailablePlacement::TOP_END, window_bounds.contains(&top_end_bounds));

                    let bottom_start_bounds = BoundingBox::from_min_max(
                        parent_bounds.left(),
                        parent_bounds.bottom(),
                        parent_bounds.left() + bounds.width(),
                        parent_bounds.bottom() + bounds.height() + arrow_size,
                    );

                    available.set(
                        AvailablePlacement::BOTTOM_START,
                        window_bounds.contains(&bottom_start_bounds),
                    );

                    let bottom_bounds = BoundingBox::from_min_max(
                        parent_bounds.center().0 - bounds.width() / 2.0,
                        parent_bounds.bottom(),
                        parent_bounds.center().0 + bounds.width() / 2.0,
                        parent_bounds.bottom() + bounds.height() + arrow_size,
                    );

                    available
                        .set(AvailablePlacement::BOTTOM, window_bounds.contains(&bottom_bounds));

                    let bottom_end_bounds = BoundingBox::from_min_max(
                        parent_bounds.right() - bounds.width(),
                        parent_bounds.bottom(),
                        parent_bounds.right(),
                        parent_bounds.bottom() + bounds.height() + arrow_size,
                    );

                    available.set(
                        AvailablePlacement::BOTTOM_END,
                        window_bounds.contains(&bottom_end_bounds),
                    );

                    let left_start_bounds = BoundingBox::from_min_max(
                        parent_bounds.left() - bounds.width() - arrow_size,
                        parent_bounds.top(),
                        parent_bounds.left(),
                        parent_bounds.top() + bounds.height(),
                    );

                    available.set(
                        AvailablePlacement::LEFT_START,
                        window_bounds.contains(&left_start_bounds),
                    );

                    let left_bounds = BoundingBox::from_min_max(
                        parent_bounds.left() - bounds.width() - arrow_size,
                        parent_bounds.center().1 - bounds.height() / 2.0,
                        parent_bounds.left(),
                        parent_bounds.center().1 + bounds.height() / 2.0,
                    );

                    available.set(AvailablePlacement::LEFT, window_bounds.contains(&left_bounds));

                    let left_end_bounds = BoundingBox::from_min_max(
                        parent_bounds.left() - bounds.width() - arrow_size,
                        parent_bounds.bottom() - bounds.height(),
                        parent_bounds.left(),
                        parent_bounds.bottom(),
                    );

                    available.set(
                        AvailablePlacement::LEFT_END,
                        window_bounds.contains(&left_end_bounds),
                    );

                    let right_start_bounds = BoundingBox::from_min_max(
                        parent_bounds.right(),
                        parent_bounds.top(),
                        parent_bounds.right() + bounds.width() + arrow_size,
                        parent_bounds.top() + bounds.height(),
                    );

                    available.set(
                        AvailablePlacement::RIGHT_START,
                        window_bounds.contains(&right_start_bounds),
                    );

                    let right_bounds = BoundingBox::from_min_max(
                        parent_bounds.right(),
                        parent_bounds.center().1 - bounds.height() / 2.0,
                        parent_bounds.right() + bounds.width() + arrow_size,
                        parent_bounds.center().1 + bounds.height() / 2.0,
                    );

                    available.set(AvailablePlacement::RIGHT, window_bounds.contains(&right_bounds));

                    let right_end_bounds = BoundingBox::from_min_max(
                        parent_bounds.right(),
                        parent_bounds.bottom() - bounds.height(),
                        parent_bounds.right() + bounds.width() + arrow_size,
                        parent_bounds.bottom(),
                    );

                    available.set(
                        AvailablePlacement::RIGHT_END,
                        window_bounds.contains(&right_end_bounds),
                    );

                    self.placement.get().place(available)
                } else {
                    if let Some(first_child) = cx.tree.get_layout_first_child(cx.current) {
                        let mut child_bounds = cx.cache.get_bounds(first_child);
                        child_bounds.h = window_bounds.bottom()
                            - parent_bounds.bottom()
                            - arrow_size * scale
                            - 8.0;
                        cx.style.max_height.insert(first_child, Pixels(child_bounds.h / scale));
                    }
                    self.placement.get()
                };

                let arrow_size = self.arrow_size_px();

                let translate = match shift {
                    Placement::Top => (
                        -(bounds.width() - parent_bounds.width()) / (2.0 * scale),
                        -bounds.height() / scale - arrow_size,
                    ),
                    Placement::TopStart => (0.0, -bounds.height() / scale - arrow_size),
                    Placement::TopEnd => (
                        -(bounds.width() - parent_bounds.width()) / scale,
                        -bounds.height() / scale - arrow_size,
                    ),
                    Placement::Bottom => (
                        -(bounds.width() - parent_bounds.width()) / (2.0 * scale),
                        parent_bounds.height() / scale + arrow_size,
                    ),
                    Placement::BottomStart => (0.0, parent_bounds.height() / scale + arrow_size),
                    Placement::BottomEnd => (
                        -(bounds.width() - parent_bounds.width()) / scale,
                        parent_bounds.height() / scale + arrow_size,
                    ),
                    Placement::LeftStart => (-(bounds.width() / scale) - arrow_size, 0.0),
                    Placement::Left => (
                        -(bounds.width() / scale) - arrow_size,
                        -(bounds.height() - parent_bounds.height()) / (2.0 * scale),
                    ),
                    Placement::LeftEnd => (
                        -(bounds.width() / scale) - arrow_size,
                        -(bounds.height() - parent_bounds.height()) / scale,
                    ),
                    Placement::RightStart => ((parent_bounds.width() / scale) + arrow_size, 0.0),
                    Placement::Right => (
                        (parent_bounds.width() / scale) + arrow_size,
                        -(bounds.height() - parent_bounds.height()) / (2.0 * scale),
                    ),
                    Placement::RightEnd => (
                        (parent_bounds.width() / scale) + arrow_size,
                        -(bounds.height() - parent_bounds.height()) / scale,
                    ),

                    Placement::Cursor => {
                        let cursor_x = cx.mouse().cursor_x;
                        let cursor_y = cx.mouse().cursor_y;

                        let max_x = window_bounds.right() - bounds.width();
                        let max_y = window_bounds.bottom() - bounds.height();

                        let clamped_x = if max_x < window_bounds.left() {
                            window_bounds.left()
                        } else {
                            cursor_x.clamp(window_bounds.left(), max_x)
                        };

                        let clamped_y = if max_y < window_bounds.top() {
                            window_bounds.top()
                        } else {
                            cursor_y.clamp(window_bounds.top(), max_y)
                        };

                        ((clamped_x - bounds.x) / scale, (clamped_y - bounds.y) / scale)
                    }

                    _ => (0.0, 0.0),
                };
                cx.set_translate((Pixels(translate.0.round()), Pixels(translate.1.round())));
            }

            _ => {}
        });
    }
}

bitflags! {
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct AvailablePlacement: u16 {
        const TOP_START = 1 << 0;
        const TOP = 1 << 1;
        const TOP_END = 1 << 2;
        const LEFT_START = 1 << 3;
        const LEFT = 1 << 4;
        const LEFT_END = 1 << 5;
        const BOTTOM_START = 1 << 6;
        const BOTTOM = 1 << 7;
        const BOTTOM_END = 1 << 8;
        const RIGHT_START = 1 << 9;
        const RIGHT = 1 << 10;
        const RIGHT_END = 1 << 11;
    }
}

impl AvailablePlacement {
    fn can_place(&self, placement: Placement) -> bool {
        match placement {
            Placement::Bottom => self.contains(AvailablePlacement::BOTTOM),
            Placement::BottomStart => self.contains(AvailablePlacement::BOTTOM_START),
            Placement::BottomEnd => self.contains(AvailablePlacement::BOTTOM_END),
            Placement::Top => self.contains(AvailablePlacement::TOP),
            Placement::TopStart => self.contains(AvailablePlacement::TOP_START),
            Placement::TopEnd => self.contains(AvailablePlacement::TOP_END),
            Placement::Left => self.contains(AvailablePlacement::LEFT),
            Placement::LeftStart => self.contains(AvailablePlacement::LEFT_START),
            Placement::LeftEnd => self.contains(AvailablePlacement::LEFT_END),
            Placement::Right => self.contains(AvailablePlacement::RIGHT),
            Placement::RightStart => self.contains(AvailablePlacement::RIGHT_START),
            Placement::RightEnd => self.contains(AvailablePlacement::RIGHT_END),
            _ => false,
        }
    }
}

impl Placement {
    fn from_int(int: u16) -> Placement {
        match int {
            0 => Placement::TopStart,
            1 => Placement::Top,
            2 => Placement::TopEnd,
            3 => Placement::BottomStart,
            4 => Placement::Bottom,
            5 => Placement::BottomEnd,
            6 => Placement::RightStart,
            7 => Placement::Right,
            8 => Placement::RightEnd,
            9 => Placement::LeftStart,
            10 => Placement::Left,
            11 => Placement::LeftEnd,
            12 => Placement::Over,
            _ => Placement::Cursor,
        }
    }

    pub(crate) fn place(&self, available: AvailablePlacement) -> Placement {
        if *self == Placement::Over || *self == Placement::Cursor {
            return *self;
        }

        if available.is_empty() {
            return Placement::Over;
        }

        let mut placement = *self;

        while !available.can_place(placement) {
            placement = placement.next(*self);
        }

        placement
    }

    fn next(&self, original: Self) -> Self {
        const TOP_START: [u16; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        const TOP: [u16; 12] = [2, 0, 4, 5, 3, 7, 8, 6, 10, 11, 9, 12];
        const TOP_END: [u16; 12] = [5, 0, 1, 8, 3, 4, 11, 6, 7, 12, 9, 10];
        const BOTTOM_START: [u16; 12] = [1, 2, 6, 4, 5, 0, 7, 8, 9, 10, 11, 12];
        const BOTTOM: [u16; 12] = [2, 0, 7, 5, 3, 1, 8, 6, 10, 11, 9, 12];
        const BOTTOM_END: [u16; 12] = [8, 0, 1, 2, 3, 4, 11, 6, 7, 12, 9, 10];
        const LEFT_START: [u16; 12] = [1, 2, 12, 4, 5, 0, 7, 8, 3, 10, 11, 6];
        const LEFT: [u16; 12] = [2, 0, 12, 5, 3, 1, 8, 6, 4, 11, 9, 7];
        const LEFT_END: [u16; 12] = [12, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        const RIGHT_START: [u16; 12] = [1, 2, 12, 4, 5, 0, 7, 8, 9, 10, 11, 3];
        const RIGHT: [u16; 12] = [2, 0, 12, 5, 3, 1, 8, 6, 10, 11, 9, 4];
        const RIGHT_END: [u16; 12] = [12, 0, 1, 2, 3, 4, 11, 6, 7, 5, 9, 10];

        let states = match original {
            Placement::TopStart => TOP_START,
            Placement::Top => TOP,
            Placement::TopEnd => TOP_END,
            Placement::BottomStart => BOTTOM_START,
            Placement::Bottom => BOTTOM,
            Placement::BottomEnd => BOTTOM_END,
            Placement::RightStart => RIGHT_START,
            Placement::Right => RIGHT,
            Placement::RightEnd => RIGHT_END,
            Placement::LeftStart => LEFT_START,
            Placement::Left => LEFT,
            Placement::LeftEnd => LEFT_END,
            _ => unreachable!(),
        };

        Placement::from_int(states[*self as usize])
    }
}

/// Modifiers for configuring [Popover] behavior and positioning.
pub trait PopoverModifiers: Sized {
    /// Sets the position where the popup should appear relative to its parent element.
    /// Defaults to `Placement::Bottom`.
    fn placement(self, placement: impl Res<Placement> + 'static) -> Self;

    /// Sets whether the popup should include an arrow. Defaults to true.
    fn show_arrow(self, show_arrow: impl Res<bool> + 'static) -> Self;

    /// Sets the size of the popup arrow, or gap if the arrow is hidden.
    fn arrow_size<U: Into<Length> + Clone + 'static>(self, size: impl Res<U> + 'static) -> Self;

    /// Set to whether the popup should reposition to always be visible.
    fn should_reposition(self, should_reposition: impl Res<bool> + 'static) -> Self;

    /// Registers a callback for when the user clicks off of the popup, usually with the intent of
    /// closing it.
    fn on_blur<F>(self, f: F) -> Self
    where
        F: 'static + Fn(&mut EventContext);
}

impl PopoverModifiers for Handle<'_, Popover> {
    fn placement(self, placement: impl Res<Placement> + 'static) -> Self {
        let placement = placement.to_signal(self.cx);
        self.bind(placement, move |handle| {
            let placement = placement.get();
            handle.modify(|popup| {
                popup.placement.set(placement);
            });
        })
    }

    fn show_arrow(self, show_arrow: impl Res<bool> + 'static) -> Self {
        let show_arrow = show_arrow.to_signal(self.cx);
        self.bind(show_arrow, move |handle| {
            let show_arrow = show_arrow.get();
            handle.modify(|popup| popup.show_arrow.set(show_arrow));
        })
    }

    fn arrow_size<U: Into<Length> + Clone + 'static>(self, size: impl Res<U> + 'static) -> Self {
        let size = size.to_signal(self.cx);
        self.bind(size, move |handle| {
            let size = size.get();
            let size = size.into();
            handle.modify(|popup| popup.arrow_size.set(size));
        })
    }

    fn should_reposition(self, should_reposition: impl Res<bool> + 'static) -> Self {
        let should_reposition = should_reposition.to_signal(self.cx);
        self.bind(should_reposition, move |handle| {
            let should_reposition = should_reposition.get();
            handle.modify(|popup| popup.should_reposition.set(should_reposition));
        })
    }

    fn on_blur<F>(self, f: F) -> Self
    where
        F: 'static + Fn(&mut EventContext),
    {
        self.on_blur_filtered(f, |_| false)
    }
}

impl Handle<'_, Popover> {
    pub(crate) fn on_blur_filtered<F, E>(self, f: F, is_exempt: E) -> Self
    where
        F: 'static + Fn(&mut EventContext),
        E: 'static + Fn(&EventContext) -> bool,
    {
        let focus_event = Arc::new(f);
        let is_exempt = Arc::new(is_exempt);
        let popover = self.modify(|popover: &mut Popover| {
            popover.on_blur = Some(focus_event.clone());
        });
        let focus_event = focus_event.clone();
        let is_exempt = is_exempt.clone();
        popover.cx.with_current(popover.entity, |cx| {
            cx.add_listener(move |_: &mut Popover, cx, event| {
                event.map(|window_event, meta| match window_event {
                    WindowEvent::MouseDown(_) => {
                        if meta.origin != cx.current() {
                            // Check if the mouse was pressed outside of any descendants
                            if !cx.hovered.is_descendant_of(cx.tree, cx.current) && !(is_exempt)(cx)
                            {
                                (focus_event)(cx);
                                meta.consume();
                            }
                        }
                    }
                    WindowEvent::KeyDown(Code::Escape, _) => {
                        if !cx.focused().is_descendant_of(cx.tree, cx.current) {
                            (focus_event)(cx);
                        }
                    }
                    _ => {}
                });
            });
        });

        popover
    }
}

/// An arrow view used by the Popover view.
pub(crate) struct Arrow {
    placement: Signal<Placement>,
}

impl Arrow {
    pub(crate) fn new(
        cx: &mut Context,
        placement: Signal<Placement>,
        arrow_size: Signal<Length>,
    ) -> Handle<Self> {
        Self { placement }
            .build(cx, |_| {})
            .hidden(true)
            .position_type(PositionType::Absolute)
            .bind(placement, move |mut handle| {
                let placement = placement.get();
                let (t, b) = match placement {
                    Placement::TopStart | Placement::Top | Placement::TopEnd => {
                        (Percentage(100.0), Stretch(1.0))
                    }
                    Placement::BottomStart | Placement::Bottom | Placement::BottomEnd => {
                        (Stretch(1.0), Percentage(100.0))
                    }
                    _ => (Stretch(1.0), Stretch(1.0)),
                };

                let (l, r) = match placement {
                    Placement::LeftStart | Placement::Left | Placement::LeftEnd => {
                        (Percentage(100.0), Stretch(1.0))
                    }
                    Placement::RightStart | Placement::Right | Placement::RightEnd => {
                        (Stretch(1.0), Percentage(100.0))
                    }
                    Placement::TopStart | Placement::BottomStart => {
                        // TODO: Use border radius
                        (Pixels(8.0), Stretch(1.0))
                    }
                    Placement::TopEnd | Placement::BottomEnd => {
                        // TODO: Use border radius
                        (Stretch(1.0), Pixels(8.0))
                    }
                    _ => (Stretch(1.0), Stretch(1.0)),
                };

                handle = handle
                    .top(t)
                    .bottom(b)
                    .left(l)
                    .right(r)
                    .position_type(PositionType::Absolute)
                    .hoverable(false);

                handle.bind(arrow_size, move |handle| {
                    let arrow_size = arrow_size.get();
                    let arrow_size = arrow_size.to_px().unwrap_or(8.0);
                    let (w, h) = match placement {
                        Placement::Top
                        | Placement::Bottom
                        | Placement::TopStart
                        | Placement::BottomStart
                        | Placement::TopEnd
                        | Placement::BottomEnd => (Pixels(arrow_size * 2.0), Pixels(arrow_size)),

                        _ => (Pixels(arrow_size), Pixels(arrow_size * 2.0)),
                    };

                    handle.width(w).height(h);
                });
            })
    }
}

impl View for Arrow {
    fn element(&self) -> Option<&'static str> {
        Some("arrow")
    }
    fn draw(&self, cx: &mut DrawContext, canvas: &Canvas) {
        let bounds = cx.bounds();
        let mut path = vg::PathBuilder::new();
        match self.placement.get() {
            Placement::Bottom | Placement::BottomStart | Placement::BottomEnd => {
                path.move_to(bounds.bottom_left());
                path.line_to(bounds.center_top());
                path.line_to(bounds.bottom_right());
                path.line_to(bounds.bottom_left());
            }

            Placement::Top | Placement::TopStart | Placement::TopEnd => {
                path.move_to(bounds.top_left());
                path.line_to(bounds.center_bottom());
                path.line_to(bounds.top_right());
                path.line_to(bounds.top_left());
            }

            Placement::Left | Placement::LeftStart | Placement::LeftEnd => {
                path.move_to(bounds.top_left());
                path.line_to(bounds.center_right());
                path.line_to(bounds.bottom_left());
                path.line_to(bounds.top_left());
            }

            Placement::Right | Placement::RightStart | Placement::RightEnd => {
                path.move_to(bounds.top_right());
                path.line_to(bounds.center_left());
                path.line_to(bounds.bottom_right());
                path.line_to(bounds.top_right());
            }

            _ => {}
        }
        path.close();

        let bg = cx.background_color();
        let mut paint = vg::Paint::default();
        paint.set_color(bg);
        let path = path.detach().with_is_volatile(true);
        canvas.draw_path(&path, &paint);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::WindowState;
    use crate::events::EventManager;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    struct Fixture {
        cx: Context,
        popover: Entity,
        inside: Entity,
        outside: Entity,
        blurred: Arc<Mutex<usize>>,
    }

    /// Builds a popover with a button inside, a button outside it, and an ancestor of both which counts
    /// the escape keys that reach it with `escapes`.
    fn fixture(escapes: fn(&mut EventContext)) -> Fixture {
        let mut cx = Context::default();
        cx.add_built_in_styles();
        cx.windows.insert(Entity::root(), WindowState::default());
        let blurred = Arc::new(Mutex::new(0));
        let blurred_in = blurred.clone();
        let mut entities = Vec::new();

        let ancestor = VStack::new(&mut cx, |_| {}).entity();
        cx.with_current(ancestor, |cx| {
            Keymap::from(vec![(
                KeyChord::new(Modifiers::empty(), Code::Escape),
                KeymapEntry::new("Escape", escapes),
            )])
            .build(cx);

            let popover = Popover::new(cx, |cx| {
                entities.push(Button::new(cx, |cx| Label::new(cx, "Inside")).entity());
            })
            .on_blur(move |_| *blurred_in.lock().unwrap() += 1)
            .entity();
            entities.push(popover);
            entities.push(Button::new(cx, |cx| Label::new(cx, "Outside")).entity());
        });

        let mut fixture = Fixture {
            cx,
            inside: entities[0],
            popover: entities[1],
            outside: entities[2],
            blurred,
        };
        fixture.frame();
        fixture
    }

    impl Fixture {
        fn frame(&mut self) {
            vizia_reactive::Runtime::drain_pending_work();
            EventManager::new().flush_events(&mut self.cx, |_| {});
            crate::systems::style_system(&mut self.cx);
        }

        fn press_escape(&mut self, focused: Entity) {
            self.cx.focused = focused;
            self.cx.send_event(
                Event::new(WindowEvent::KeyDown(Code::Escape, None))
                    .origin(Entity::root())
                    .propagate(Propagation::Up),
            );
            self.frame();
        }

        fn blurred(&self) -> usize {
            *self.blurred.lock().unwrap()
        }
    }

    static ESCAPES_FROM_INSIDE: AtomicUsize = AtomicUsize::new(0);
    static ESCAPES_FROM_OUTSIDE: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn escape_inside_the_popup_closes_it_without_reaching_its_ancestors() {
        let mut fixture = fixture(|_| {
            ESCAPES_FROM_INSIDE.fetch_add(1, Ordering::SeqCst);
        });
        let inside = fixture.inside;
        fixture.press_escape(inside);
        assert_eq!(fixture.blurred(), 1);
        assert_eq!(ESCAPES_FROM_INSIDE.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn escape_outside_the_popup_still_closes_it_and_is_left_for_other_views() {
        let mut fixture = fixture(|_| {
            ESCAPES_FROM_OUTSIDE.fetch_add(1, Ordering::SeqCst);
        });
        let outside = fixture.outside;
        fixture.press_escape(outside);
        assert_eq!(fixture.blurred(), 1);
        assert_eq!(ESCAPES_FROM_OUTSIDE.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_decorative_arrow_is_hidden_from_assistive_technology() {
        let fixture = fixture(|_| {});
        let arrow = vizia_storage::TreeIterator::subtree(&fixture.cx.tree, fixture.popover)
            .find(|entity| {
                fixture.cx.views.get(entity).and_then(|view| view.element()) == Some("arrow")
            })
            .unwrap();
        assert_eq!(fixture.cx.style.hidden.get(arrow), Some(&true));
    }

    #[test]
    fn an_arrow_size_which_is_not_in_pixels_does_not_panic_when_positioning() {
        let mut cx = Context::default();
        cx.windows.insert(Entity::root(), WindowState::default());
        let popover =
            Popover::new(&mut cx, |_| {}).arrow_size(Length::Value(LengthValue::Em(1.0))).entity();
        vizia_reactive::Runtime::drain_pending_work();
        EventManager::new().flush_events(&mut cx, |_| {});
        let view = cx.views.get(&popover).unwrap().downcast_ref::<Popover>().unwrap();
        assert!(view.arrow_size.get().to_px().is_none(), "the arrow size is not in pixels");

        cx.emit_to(popover, WindowEvent::GeometryChanged(GeoChanged::WIDTH_CHANGED));
        EventManager::new().flush_events(&mut cx, |_| {});
    }
}
