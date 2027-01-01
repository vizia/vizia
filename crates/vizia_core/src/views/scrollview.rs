use std::sync::Arc;

use accesskit::{ActionData, ScrollUnit};

use crate::prelude::*;

/// The distance in pixels scrolled by an arrow key press, or by a single item scroll action.
const LINE_SCROLL: f32 = 40.0;
/// The fraction of the visible area scrolled by a page key press.
const PAGE_SCROLL_FRACTION: f32 = 0.875;

/// Keep fractional physical pixels for both the content transform and geometry changes.
fn scroll_offset(inner: f32, container: f32, progress: f32) -> f32 {
    (inner - container).max(0.0) * progress
}

/// Unapplied wheel distance on one axis, in physical pixels.
#[derive(Default)]
struct WheelScroll {
    remaining: f32,
}

impl WheelScroll {
    fn push(&mut self, pixels: f32, position: f32, overflow: f32) {
        // Reversals start at the displayed offset, not the previous destination.
        if self.remaining * pixels < 0.0 {
            self.remaining = 0.0;
        }
        self.remaining = (self.remaining + pixels).clamp(-position, overflow - position);
    }

    fn pending(&self) -> bool {
        self.remaining != 0.0
    }

    fn advance(&mut self, seconds: f32) -> f32 {
        // Exponential decay keeps the response independent of the timer frequency.
        let before = self.remaining;
        self.remaining *= (-seconds / 0.03).exp();
        if self.remaining.abs() < 0.05 {
            self.remaining = 0.0;
        }
        before - self.remaining
    }
}

/// Advances the wheel animation of a scrollview.
struct WheelTick;

/// A scroll requested with the keyboard or an assistive technology.
#[derive(Debug, PartialEq)]
enum RequestedScroll {
    /// Scroll by a number of physical pixels, where positive values are right and down.
    By { x: f32, y: f32 },
    /// Scroll to a position between 0 and 1, from the start to the end of an axis.
    To { x: Option<f32>, y: Option<f32> },
}

/// Maps a key press to a scroll, given the overflow and visible size of the scrollview in pixels.
fn key_scroll(
    code: Code,
    shift: bool,
    overflow: (f32, f32),
    container: (f32, f32),
) -> Option<RequestedScroll> {
    let (can_scroll_x, can_scroll_y) = (overflow.0 > 0.0, overflow.1 > 0.0);
    let page = |down: bool| {
        // Paging follows the vertical axis, falling back to the horizontal axis.
        let sign = if down { 1.0 } else { -1.0 };
        if can_scroll_y {
            Some(RequestedScroll::By { x: 0.0, y: sign * container.1 * PAGE_SCROLL_FRACTION })
        } else if can_scroll_x {
            Some(RequestedScroll::By { x: sign * container.0 * PAGE_SCROLL_FRACTION, y: 0.0 })
        } else {
            None
        }
    };
    let jump = |position: f32| {
        if can_scroll_y {
            Some(RequestedScroll::To { x: None, y: Some(position) })
        } else if can_scroll_x {
            Some(RequestedScroll::To { x: Some(position), y: None })
        } else {
            None
        }
    };

    match code {
        Code::ArrowUp if can_scroll_y => Some(RequestedScroll::By { x: 0.0, y: -LINE_SCROLL }),
        Code::ArrowDown if can_scroll_y => Some(RequestedScroll::By { x: 0.0, y: LINE_SCROLL }),
        Code::ArrowLeft if can_scroll_x => Some(RequestedScroll::By { x: -LINE_SCROLL, y: 0.0 }),
        Code::ArrowRight if can_scroll_x => Some(RequestedScroll::By { x: LINE_SCROLL, y: 0.0 }),
        Code::PageUp => page(false),
        Code::PageDown => page(true),
        Code::Space => page(!shift),
        Code::Home => jump(0.0),
        Code::End => jump(1.0),
        _ => None,
    }
}

/// Events for setting the properties of a scroll view.
pub enum ScrollEvent {
    /// Sets the progress of scroll position between 0 and 1 for the x axis
    SetX(f32),
    /// Sets the progress of scroll position between 0 and 1 for the y axis
    SetY(f32),
    /// Adds given progress to scroll position for the x axis and clamps between 0 and 1
    ScrollX(f32),
    /// Adds given progress to scroll position for the y axis and clamps between 0 and 1
    ScrollY(f32),
    /// Sets the size for the inner scroll-content view which holds the content
    ChildGeo(f32, f32),

    ScrollToView(Entity),
}

/// A container a view which allows the user to scroll any overflowed content.
pub struct ScrollView {
    /// Progress of scroll position between 0 and 1 for the x axis
    pub scroll_x: Signal<f32>,
    /// Progress of scroll position between 0 and 1 for the y axis
    pub scroll_y: Signal<f32>,
    /// Callback called when the scrollview is scrolled.
    pub on_scroll: Option<Arc<dyn Fn(&mut EventContext, f32, f32) + Send + Sync>>,
    /// Width of the inner VStack which holds the content (typically bigger than container_width)
    pub inner_width: Signal<f32>,
    /// Height of the inner VStack which holds the content (typically bigger than container_height)
    pub inner_height: Signal<f32>,
    /// Width of the outer `ScrollView` which wraps the inner (typically smaller than inner_width)
    pub container_width: Signal<f32>,
    /// Height of the outer `ScrollView` which wraps the inner (typically smaller than inner_height)
    pub container_height: Signal<f32>,
    /// Whether the scrollbar should move to the cursor when pressed.
    pub scroll_to_cursor: Signal<bool>,
    /// Whether the horizontal scrollbar should be visible.
    pub show_horizontal_scrollbar: Signal<bool>,
    /// Whether the vertical scrollbar should be visible.
    pub show_vertical_scrollbar: Signal<bool>,
    /// Whether the scrollview can be scrolled with the keyboard, and be focused while its content overflows.
    pub keyboard_scrollable: Signal<bool>,
    direction: Signal<Direction>,
    smooth_scroll: bool,
    wheel_x: WheelScroll,
    wheel_y: WheelScroll,
    last_tick: Option<Instant>,
}

impl ScrollView {
    fn map_scroll_x_to_physical(scroll_x: f32, direction: Direction) -> f32 {
        if direction == Direction::RightToLeft { 1.0 - scroll_x } else { scroll_x }
    }

    fn map_scroll_x_from_physical(scroll_x: f32, direction: Direction) -> f32 {
        if direction == Direction::RightToLeft { 1.0 - scroll_x } else { scroll_x }
    }

    /// Creates a new [ScrollView].
    pub fn new<F>(cx: &mut Context, content: F) -> Handle<Self>
    where
        F: 'static + FnOnce(&mut Context),
    {
        let scroll_to_cursor = Signal::new(false);
        let scroll_x = Signal::new(0.0_f32);
        let scroll_y = Signal::new(0.0_f32);
        let inner_width = Signal::new(0.0_f32);
        let inner_height = Signal::new(0.0_f32);
        let container_width = Signal::new(0.0_f32);
        let container_height = Signal::new(0.0_f32);
        let show_horizontal_scrollbar = Signal::new(true);
        let show_vertical_scrollbar = Signal::new(true);
        let keyboard_scrollable = Signal::new(true);
        let direction = cx.environment().direction;
        let vertical_ratio: Memo<f32> = Memo::new(move |_| {
            let inner = inner_height.get();
            if inner == 0.0_f32 {
                0.0_f32
            } else {
                (container_height.get() / inner).clamp(0.0_f32, 1.0_f32)
            }
        });

        let horizontal_ratio: Memo<f32> = Memo::new(move |_| {
            let inner = inner_width.get();
            if inner == 0.0_f32 {
                0.0_f32
            } else {
                (container_width.get() / inner).clamp(0.0_f32, 1.0_f32)
            }
        });

        let has_h_scroll = Memo::new(move |_| container_width.get() < inner_width.get());
        let has_v_scroll = Memo::new(move |_| container_height.get() < inner_height.get());
        let focusable = Memo::new(move |_| {
            keyboard_scrollable.get() && (has_h_scroll.get() || has_v_scroll.get())
        });

        let horizontal_scrollbar_value: Memo<f32> = Memo::new(move |_| {
            ScrollView::map_scroll_x_to_physical(scroll_x.get(), direction.get())
        });

        let scroll_state = Memo::new(move |_| {
            (
                scroll_x.get(),
                scroll_y.get(),
                inner_width.get(),
                inner_height.get(),
                container_width.get(),
                container_height.get(),
                direction.get(),
            )
        });
        let scroll_state_signal = scroll_state;

        Self {
            scroll_to_cursor,
            scroll_x,
            scroll_y,
            on_scroll: None,
            inner_width,
            inner_height,
            container_width,
            container_height,
            show_horizontal_scrollbar,
            show_vertical_scrollbar,
            keyboard_scrollable,
            direction,
            smooth_scroll: false,
            wheel_x: WheelScroll::default(),
            wheel_y: WheelScroll::default(),
            last_tick: None,
        }
        .build(cx, move |cx| {
            // Apply scroll offset as a translation transform on scroll_content.
            ScrollContent::new(cx, content).bind(scroll_state, move |mut handle| {
                let (
                    scroll_x,
                    scroll_y,
                    inner_width,
                    inner_height,
                    container_width,
                    container_height,
                    direction,
                ) = scroll_state_signal.get();
                let scale_factor = handle.context().scale_factor();
                let top = scroll_offset(inner_height, container_height, scroll_y) / scale_factor;
                let left = scroll_offset(inner_width, container_width, scroll_x) / scale_factor;

                let tx = if direction == Direction::RightToLeft { left } else { -left };

                handle.translate(Translate {
                    x: LengthOrPercentage::Length(Length::px(tx)),
                    y: LengthOrPercentage::Length(Length::px(-top)),
                });
            });

            Binding::new(cx, show_vertical_scrollbar, move |cx| {
                if show_vertical_scrollbar.get() {
                    Scrollbar::new(
                        cx,
                        scroll_y,
                        vertical_ratio,
                        Orientation::Vertical,
                        |cx, value| {
                            cx.emit(ScrollEvent::SetY(value));
                        },
                    )
                    .position_type(PositionType::Absolute)
                    .scroll_to_cursor(scroll_to_cursor);
                }
            });

            Binding::new(cx, show_horizontal_scrollbar, move |cx| {
                if show_horizontal_scrollbar.get() {
                    Scrollbar::new(
                        cx,
                        horizontal_scrollbar_value,
                        horizontal_ratio,
                        Orientation::Horizontal,
                        |cx, value| {
                            let logical = ScrollView::map_scroll_x_from_physical(
                                value,
                                cx.environment().direction.get(),
                            );
                            cx.emit(ScrollEvent::SetX(logical));
                        },
                    )
                    .position_type(PositionType::Absolute)
                    .scroll_to_cursor(scroll_to_cursor);
                }
            });
        })
        .toggle_class("h-scroll", has_h_scroll)
        .toggle_class("v-scroll", has_v_scroll)
        .role(Role::ScrollView)
        .navigable(focusable)
    }

    /// The size of the visible area of the scrollview in pixels.
    fn container_size(&self) -> (f32, f32) {
        (self.container_width.get(), self.container_height.get())
    }

    /// The distance the content can be scrolled along each axis, in pixels.
    fn overflow(&self) -> (f32, f32) {
        (
            (self.inner_width.get() - self.container_width.get()).max(0.0),
            (self.inner_height.get() - self.container_height.get()).max(0.0),
        )
    }

    fn update_wheel_timer(&mut self, cx: &mut EventContext) {
        let entity = cx.current();
        if self.wheel_x.pending() || self.wheel_y.pending() {
            if self.last_tick.is_none() {
                self.last_tick = Some(Instant::now());
                if cx.active_wheel_scrolls.insert(entity) && cx.active_wheel_scrolls.len() == 1 {
                    let timer = match *cx.wheel_timer {
                        Some(timer) => timer,
                        None => {
                            let timer =
                                cx.add_timer(Duration::from_millis(8), None, |cx, action| {
                                    if matches!(action, TimerAction::Tick(_)) {
                                        let entities: Vec<Entity> =
                                            cx.active_wheel_scrolls.iter().copied().collect();
                                        for entity in entities {
                                            cx.emit_to(entity, WheelTick);
                                        }
                                    }
                                });
                            *cx.wheel_timer = Some(timer);
                            timer
                        }
                    };
                    cx.start_timer(timer);
                }
            }
        } else if self.last_tick.take().is_some()
            && cx.active_wheel_scrolls.remove(&entity)
            && cx.active_wheel_scrolls.is_empty()
            && let Some(timer) = *cx.wheel_timer
        {
            cx.stop_timer(timer);
        }
    }

    fn cancel_wheel(&mut self, cx: &mut EventContext) {
        self.wheel_x = WheelScroll::default();
        self.wheel_y = WheelScroll::default();
        self.update_wheel_timer(cx);
    }

    fn tick_wheel(&mut self, cx: &mut EventContext) {
        let Some(last) = self.last_tick else { return };
        // TimerAction::Tick reports lateness rather than elapsed time.
        let now = Instant::now();
        let seconds = (now - last).as_secs_f32();
        self.last_tick = Some(now);
        let (width, height) = self.overflow();
        let dx = self.wheel_x.advance(seconds);
        let dy = self.wheel_y.advance(seconds);
        self.update_wheel_timer(cx);
        if dx != 0.0 && width > 0.0 {
            self.scroll_x.set((self.scroll_x.get() + dx / width).clamp(0.0, 1.0));
        }
        if dy != 0.0 && height > 0.0 {
            self.scroll_y.set((self.scroll_y.get() + dy / height).clamp(0.0, 1.0));
        }
        if dx != 0.0 || dy != 0.0 {
            let current = cx.current();
            cx.style.needs_access_update(current);
            if let Some(callback) = &self.on_scroll {
                callback(cx, self.scroll_x.get(), self.scroll_y.get());
            }
        }
    }

    fn apply_scroll(&self, cx: &mut EventContext, scroll: RequestedScroll) {
        let (overflow_x, overflow_y) = self.overflow();
        let rtl = self.direction.get() == Direction::RightToLeft;

        match scroll {
            RequestedScroll::By { x, y } => {
                if x != 0.0 && overflow_x > 0.0 {
                    let delta = if rtl { -x } else { x };
                    cx.emit(ScrollEvent::ScrollX(delta / overflow_x));
                }
                if y != 0.0 && overflow_y > 0.0 {
                    cx.emit(ScrollEvent::ScrollY(y / overflow_y));
                }
            }
            RequestedScroll::To { x, y } => {
                if let Some(x) = x {
                    cx.emit(ScrollEvent::SetX(x));
                }
                if let Some(y) = y {
                    cx.emit(ScrollEvent::SetY(y));
                }
            }
        }
    }

    fn reset(&mut self) {
        if self.inner_width.get() == self.container_width.get() {
            self.scroll_x.set(0.0);
        }

        if self.inner_height.get() == self.container_height.get() {
            self.scroll_y.set(0.0);
        }
    }
}

impl View for ScrollView {
    fn element(&self) -> Option<&'static str> {
        Some("scrollview")
    }

    fn accessibility(&self, _cx: &mut AccessContext, node: &mut AccessNode) {
        let (overflow_x, overflow_y) = self.overflow();
        let node = &mut node.node_builder;

        if overflow_x > 0.0 {
            let physical_x =
                ScrollView::map_scroll_x_to_physical(self.scroll_x.get(), self.direction.get());
            node.set_scroll_x_min(0.0);
            node.set_scroll_x_max(overflow_x as f64);
            node.set_scroll_x((overflow_x * physical_x) as f64);
            node.add_action(Action::ScrollLeft);
            node.add_action(Action::ScrollRight);
        }

        if overflow_y > 0.0 {
            node.set_scroll_y_min(0.0);
            node.set_scroll_y_max(overflow_y as f64);
            node.set_scroll_y((overflow_y * self.scroll_y.get()) as f64);
            node.add_action(Action::ScrollUp);
            node.add_action(Action::ScrollDown);
        }

        if overflow_x > 0.0 || overflow_y > 0.0 {
            node.add_action(Action::SetScrollOffset);
        }
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|_: &WheelTick, _| self.tick_wheel(cx));
        event.map(|scroll_update, meta| {
            self.cancel_wheel(cx);
            match scroll_update {
                ScrollEvent::ScrollX(f) => {
                    self.scroll_x.set((self.scroll_x.get() + *f).clamp(0.0, 1.0));

                    if let Some(callback) = &self.on_scroll {
                        (callback)(cx, self.scroll_x.get(), self.scroll_y.get());
                    }
                }

                ScrollEvent::ScrollY(f) => {
                    self.scroll_y.set((self.scroll_y.get() + *f).clamp(0.0, 1.0));
                    if let Some(callback) = &self.on_scroll {
                        (callback)(cx, self.scroll_x.get(), self.scroll_y.get());
                    }
                }

                ScrollEvent::SetX(f) => {
                    self.scroll_x.set(*f);
                    if let Some(callback) = &self.on_scroll {
                        (callback)(cx, self.scroll_x.get(), self.scroll_y.get());
                    }
                }

                ScrollEvent::SetY(f) => {
                    self.scroll_y.set(*f);
                    if let Some(callback) = &self.on_scroll {
                        (callback)(cx, self.scroll_x.get(), self.scroll_y.get());
                    }
                }

                ScrollEvent::ChildGeo(w, h) => {
                    let bounds = cx.bounds();

                    let mut scroll_x = self.scroll_x.get();
                    let mut scroll_y = self.scroll_y.get();
                    let mut inner_width = self.inner_width.get();
                    let mut inner_height = self.inner_height.get();
                    let mut container_width = self.container_width.get();
                    let mut container_height = self.container_height.get();

                    if inner_width != 0.0 && inner_height != 0.0 {
                        let top = scroll_offset(inner_height, container_height, scroll_y);
                        let physical_scroll_x = ScrollView::map_scroll_x_to_physical(
                            scroll_x,
                            cx.environment().direction.get(),
                        );
                        let left = scroll_offset(inner_width, container_width, physical_scroll_x);

                        container_width = bounds.width();
                        container_height = bounds.height();
                        inner_width = *w;
                        inner_height = *h;

                        if inner_width > container_width {
                            let physical_scroll_x =
                                (left / (inner_width - container_width)).clamp(0.0, 1.0);
                            scroll_x = ScrollView::map_scroll_x_from_physical(
                                physical_scroll_x,
                                cx.environment().direction.get(),
                            );
                        } else {
                            scroll_x = 0.0;
                        }

                        if inner_height > container_height {
                            scroll_y = (top / (inner_height - container_height)).clamp(0.0, 1.0);
                        } else {
                            scroll_y = 0.0;
                        }

                        self.scroll_x.set(scroll_x);
                        self.scroll_y.set(scroll_y);
                        self.inner_width.set(inner_width);
                        self.inner_height.set(inner_height);
                        self.container_width.set(container_width);
                        self.container_height.set(container_height);

                        if let Some(callback) = &self.on_scroll {
                            (callback)(cx, self.scroll_x.get(), self.scroll_y.get());
                        }

                        self.reset();
                    }

                    self.inner_width.set(*w);
                    self.inner_height.set(*h);
                    self.reset();
                }

                ScrollEvent::ScrollToView(entity) => {
                    let view_bounds = cx.transformed_bounds(*entity);
                    let content_bounds = cx.transformed_bounds(cx.current());

                    let direction = cx.environment().direction.get();
                    let mut physical_scroll_x =
                        ScrollView::map_scroll_x_to_physical(self.scroll_x.get(), direction);

                    let dx = content_bounds.right() - view_bounds.right();
                    let dy = content_bounds.bottom() - view_bounds.bottom();

                    // Calculate the scroll position to bring the child into view.
                    if dx < 0.0 {
                        let sx = (-dx / (self.inner_width.get() - self.container_width.get()))
                            .clamp(0.0, 1.0);
                        physical_scroll_x = (physical_scroll_x + sx).clamp(0.0, 1.0);
                    }

                    if dy < 0.0 {
                        let sy = (-dy / (self.inner_height.get() - self.container_height.get()))
                            .clamp(0.0, 1.0);
                        self.scroll_y.set((self.scroll_y.get() + sy).clamp(0.0, 1.0));
                    }

                    let dx = view_bounds.left() - content_bounds.left();
                    let dy = view_bounds.top() - content_bounds.top();

                    if dx < 0.0 {
                        let sx = (-dx / (self.inner_width.get() - self.container_width.get()))
                            .clamp(0.0, 1.0);
                        physical_scroll_x = (physical_scroll_x - sx).clamp(0.0, 1.0);
                    }

                    self.scroll_x
                        .set(ScrollView::map_scroll_x_from_physical(physical_scroll_x, direction));

                    if dy < 0.0 {
                        let sy = (-dy / (self.inner_height.get() - self.container_height.get()))
                            .clamp(0.0, 1.0);
                        self.scroll_y.set((self.scroll_y.get() - sy).clamp(0.0, 1.0));
                    }

                    if let Some(callback) = &self.on_scroll {
                        (callback)(cx, self.scroll_x.get(), self.scroll_y.get());
                    }
                }
            }

            // Scroll offsets and limits are exposed to assistive technologies.
            let current = cx.current();
            cx.style.needs_access_update(current);

            // Prevent scroll events propagating to any parent scrollviews.
            // TODO: This might be desired behavior when the scrollview is scrolled all the way.
            meta.consume();
        });

        event.map(|window_event, meta| match window_event {
            WindowEvent::KeyDown(code, _) => {
                // Ctrl+Home and Ctrl+End are the usual way to jump to the start and end of a document.
                let jump_to_end = cx.modifiers.ctrl()
                    && !cx.modifiers.alt()
                    && !cx.modifiers.logo()
                    && matches!(code, Code::Home | Code::End);

                if !self.keyboard_scrollable.get()
                    || (!jump_to_end
                        && (cx.modifiers.ctrl() || cx.modifiers.alt() || cx.modifiers.logo()))
                {
                    return;
                }

                // Space activates the focused view, so it only scrolls when the scrollview itself is focused.
                if *code == Code::Space && meta.target != cx.current() {
                    return;
                }

                if let Some(scroll) =
                    key_scroll(*code, cx.modifiers.shift(), self.overflow(), self.container_size())
                {
                    self.apply_scroll(cx, scroll);
                    meta.consume();
                }
            }

            WindowEvent::MouseDown(MouseButton::Left) => {
                // Clicking content which cannot be focused focuses the scrollview, so that keys and
                // wheel events sent by assistive technology afterwards scroll it.
                let (overflow_x, overflow_y) = self.overflow();
                if self.keyboard_scrollable.get()
                    && (overflow_x > 0.0 || overflow_y > 0.0)
                    && !cx.is_disabled()
                    && cx.focused() != cx.current()
                    && !cx.focused().is_descendant_of(cx.tree, cx.current())
                {
                    cx.focus_with_visibility(false);
                }
            }

            WindowEvent::ActionRequest(action) => {
                let (container_width, container_height) = self.container_size();
                let amount = |horizontal: bool| match action.data {
                    Some(ActionData::ScrollUnit(ScrollUnit::Page)) => {
                        let container = if horizontal { container_width } else { container_height };
                        container * PAGE_SCROLL_FRACTION
                    }
                    _ => LINE_SCROLL,
                };

                let (overflow_x, overflow_y) = self.overflow();
                let scroll = match action.action {
                    Action::ScrollUp => Some(RequestedScroll::By { x: 0.0, y: -amount(false) }),
                    Action::ScrollDown => Some(RequestedScroll::By { x: 0.0, y: amount(false) }),
                    Action::ScrollLeft => Some(RequestedScroll::By { x: -amount(true), y: 0.0 }),
                    Action::ScrollRight => Some(RequestedScroll::By { x: amount(true), y: 0.0 }),
                    Action::SetScrollOffset => match action.data {
                        Some(ActionData::SetScrollOffset(point)) => {
                            let progress = |offset: f64, overflow: f32| {
                                (overflow > 0.0).then(|| (offset as f32 / overflow).clamp(0.0, 1.0))
                            };
                            let x = progress(point.x, overflow_x).map(|physical| {
                                ScrollView::map_scroll_x_from_physical(
                                    physical,
                                    self.direction.get(),
                                )
                            });
                            Some(RequestedScroll::To { x, y: progress(point.y, overflow_y) })
                        }
                        _ => None,
                    },
                    _ => None,
                };

                if let Some(scroll) = scroll {
                    self.apply_scroll(cx, scroll);
                }
            }

            WindowEvent::GeometryChanged(geo) => {
                if geo.contains(GeoChanged::WIDTH_CHANGED)
                    || geo.contains(GeoChanged::HEIGHT_CHANGED)
                {
                    self.cancel_wheel(cx);
                    let bounds = cx.bounds();

                    let mut scroll_x = self.scroll_x.get();
                    let mut scroll_y = self.scroll_y.get();
                    let inner_width = self.inner_width.get();
                    let inner_height = self.inner_height.get();
                    let mut container_width = self.container_width.get();
                    let mut container_height = self.container_height.get();

                    if inner_width != 0.0 && inner_height != 0.0 {
                        let top = scroll_offset(inner_height, container_height, scroll_y);
                        let physical_scroll_x = ScrollView::map_scroll_x_to_physical(
                            scroll_x,
                            cx.environment().direction.get(),
                        );
                        let left = scroll_offset(inner_width, container_width, physical_scroll_x);

                        container_width = bounds.width();
                        container_height = bounds.height();

                        if inner_width > container_width {
                            let physical_scroll_x =
                                (left / (inner_width - container_width)).clamp(0.0, 1.0);
                            scroll_x = ScrollView::map_scroll_x_from_physical(
                                physical_scroll_x,
                                cx.environment().direction.get(),
                            );
                        } else {
                            scroll_x = 0.0;
                        }

                        if inner_height > container_height {
                            scroll_y = (top / (inner_height - container_height)).clamp(0.0, 1.0);
                        } else {
                            scroll_y = 0.0;
                        }

                        self.scroll_x.set(scroll_x);
                        self.scroll_y.set(scroll_y);
                        self.container_width.set(container_width);
                        self.container_height.set(container_height);

                        if let Some(callback) = &self.on_scroll {
                            (callback)(cx, self.scroll_x.get(), self.scroll_y.get());
                        }

                        self.reset();
                    }

                    self.container_width.set(bounds.width());
                    self.container_height.set(bounds.height());
                }
            }

            WindowEvent::MouseScroll(x, y) => {
                cx.set_active(true);
                let (x, y) = if cx.modifiers.shift() { (-*y, -*x) } else { (-*x, -*y) };
                let scroll_speed = cx.environment().scroll_speed.get();
                let physical_scroll_speed = scroll_speed * cx.scale_factor();

                let (width, height) = self.overflow();
                if x != 0.0 && width > 0.0 {
                    let pixels = x * physical_scroll_speed;
                    if self.smooth_scroll {
                        self.wheel_x.push(pixels, self.scroll_x.get() * width, width);
                    } else {
                        cx.emit(ScrollEvent::ScrollX(pixels / width));
                    }
                    meta.consume();
                }
                if y != 0.0 && height > 0.0 {
                    let pixels = y * physical_scroll_speed;
                    if self.smooth_scroll {
                        self.wheel_y.push(pixels, self.scroll_y.get() * height, height);
                    } else {
                        cx.emit(ScrollEvent::ScrollY(pixels / height));
                    }
                    meta.consume();
                }
                self.update_wheel_timer(cx);
            }
            WindowEvent::MouseScrollPixels(x, y) => {
                self.cancel_wheel(cx);
                cx.set_active(true);
                let (x, y) = if cx.modifiers.shift() { (-*y, -*x) } else { (-*x, -*y) };
                let (width, height) = self.overflow();
                let mut scrolled = false;

                if x != 0.0 && width > 0.0 {
                    self.scroll_x.set((self.scroll_x.get() + x / width).clamp(0.0, 1.0));
                    meta.consume();
                    scrolled = true;
                }
                if y != 0.0 && height > 0.0 {
                    self.scroll_y.set((self.scroll_y.get() + y / height).clamp(0.0, 1.0));
                    meta.consume();
                    scrolled = true;
                }
                if scrolled {
                    let current = cx.current();
                    cx.style.needs_access_update(current);
                    if let Some(callback) = &self.on_scroll {
                        (callback)(cx, self.scroll_x.get(), self.scroll_y.get());
                    }
                }
            }

            WindowEvent::MouseOut => {
                cx.set_active(false);
            }

            _ => {}
        });
    }
}

impl Handle<'_, ScrollView> {
    /// Animate line wheel input, including fractional lines. Pixel input stays immediate.
    /// Disabled by default. Leave disabled for users who prefer reduced motion.
    pub fn smooth_scroll(self, enabled: bool) -> Self {
        self.modify(|view| view.smooth_scroll = enabled)
    }

    /// Sets a callback which will be called when a scrollview is scrolled, either with the mouse wheel, touchpad, or using the scroll bars.
    pub fn on_scroll(
        self,
        callback: impl Fn(&mut EventContext, f32, f32) + 'static + Send + Sync,
    ) -> Self {
        self.modify(|scrollview| scrollview.on_scroll = Some(Arc::new(callback)))
    }

    /// Sets whether the scrollbar should move to the cursor when pressed.
    pub fn scroll_to_cursor(self, scroll_to_cursor: impl Res<bool> + 'static) -> Self {
        let scroll_to_cursor = scroll_to_cursor.to_signal(self.cx);
        self.bind(scroll_to_cursor, move |handle| {
            handle.modify(|scrollview| scrollview.scroll_to_cursor.set(scroll_to_cursor.get()));
        })
    }

    /// Set the horizontal scroll position of the [ScrollView]. Accepts a value or signal of type `f32` between 0 and 1.
    pub fn scroll_x(self, scrollx: impl Res<f32> + 'static) -> Self {
        let scrollx = scrollx.to_signal(self.cx);
        self.bind(scrollx, move |handle| {
            let handle = handle.modify(|scrollview| scrollview.scroll_x.set(scrollx.get()));
            // The scroll offset is exposed to assistive technologies.
            let entity = handle.entity();
            handle.cx.style.needs_access_update(entity);
        })
    }

    /// Set the vertical scroll position of the [ScrollView]. Accepts a value or signal of type `f32` between 0 and 1.
    pub fn scroll_y(self, scrolly: impl Res<f32> + 'static) -> Self {
        let scrolly = scrolly.to_signal(self.cx);
        self.bind(scrolly, move |handle| {
            let handle = handle.modify(|scrollview| scrollview.scroll_y.set(scrolly.get()));
            // The scroll offset is exposed to assistive technologies.
            let entity = handle.entity();
            handle.cx.style.needs_access_update(entity);
        })
    }

    /// Sets whether the horizontal scrollbar should be visible.
    pub fn show_horizontal_scrollbar(self, flag: impl Res<bool> + 'static) -> Self {
        let flag = flag.to_signal(self.cx);
        self.bind(flag, move |handle| {
            handle.modify(|scrollview| scrollview.show_horizontal_scrollbar.set(flag.get()));
        })
    }

    /// Sets whether the vertical scrollbar should be visible.
    pub fn show_vertical_scrollbar(self, flag: impl Res<bool> + 'static) -> Self {
        let flag = flag.to_signal(self.cx);
        self.bind(flag, move |handle| {
            handle.modify(|scrollview| scrollview.show_vertical_scrollbar.set(flag.get()));
        })
    }

    /// Sets whether the scrollview can be scrolled with the keyboard.
    ///
    /// The arrow keys, page keys, and home/end keys scroll the content when pressed while the scrollview, or a
    /// view inside it which does not use the key itself, has focus. Space also scrolls when the scrollview itself
    /// has focus. While its content overflows, the scrollview can be focused so that it is reachable with the
    /// keyboard when it contains no other focusable views.
    ///
    /// This is enabled by default, and should be disabled when a parent view already handles keyboard
    /// navigation of the content.
    pub fn keyboard_scrollable(self, flag: impl Res<bool> + 'static) -> Self {
        let flag = flag.to_signal(self.cx);
        self.bind(flag, move |handle| {
            handle.modify(|scrollview| scrollview.keyboard_scrollable.set(flag.get()));
        })
    }
}

struct ScrollContent {}

impl ScrollContent {
    pub fn new(cx: &mut Context, content: impl FnOnce(&mut Context)) -> Handle<Self> {
        Self {}.build(cx, content)
    }
}

impl View for ScrollContent {
    fn element(&self) -> Option<&'static str> {
        Some("scroll-content")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|window_event, _| match window_event {
            WindowEvent::GeometryChanged(geo) => {
                if geo.contains(GeoChanged::WIDTH_CHANGED)
                    || geo.contains(GeoChanged::HEIGHT_CHANGED)
                {
                    let bounds = cx.bounds();
                    // If the width or height have changed then send this back up to the ScrollData.
                    cx.emit(ScrollEvent::ChildGeo(bounds.w, bounds.h));
                }
            }

            _ => {}
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::WindowState;
    use crate::events::EventManager;
    use std::{
        cell::Cell,
        rc::Rc,
        sync::{Arc, Mutex},
    };

    const OVERFLOW: (f32, f32) = (0.0, 900.0);
    const CONTAINER: (f32, f32) = (200.0, 100.0);

    #[test]
    fn arrow_keys_only_scroll_axes_which_overflow() {
        assert_eq!(
            key_scroll(Code::ArrowDown, false, OVERFLOW, CONTAINER),
            Some(RequestedScroll::By { x: 0.0, y: LINE_SCROLL })
        );
        assert_eq!(key_scroll(Code::ArrowRight, false, OVERFLOW, CONTAINER), None);
    }

    #[test]
    fn space_pages_down_and_shift_space_pages_up() {
        let page = CONTAINER.1 * PAGE_SCROLL_FRACTION;
        assert_eq!(
            key_scroll(Code::Space, false, OVERFLOW, CONTAINER),
            Some(RequestedScroll::By { x: 0.0, y: page })
        );
        assert_eq!(
            key_scroll(Code::Space, true, OVERFLOW, CONTAINER),
            Some(RequestedScroll::By { x: 0.0, y: -page })
        );
    }

    #[test]
    fn paging_and_home_end_fall_back_to_the_horizontal_axis() {
        let overflow = (500.0, 0.0);
        assert_eq!(
            key_scroll(Code::PageDown, false, overflow, CONTAINER),
            Some(RequestedScroll::By { x: CONTAINER.0 * PAGE_SCROLL_FRACTION, y: 0.0 })
        );
        assert_eq!(
            key_scroll(Code::End, false, overflow, CONTAINER),
            Some(RequestedScroll::To { x: Some(1.0), y: None })
        );
    }

    #[test]
    fn nothing_scrolls_without_overflow() {
        assert_eq!(key_scroll(Code::PageDown, false, (0.0, 0.0), CONTAINER), None);
        assert_eq!(key_scroll(Code::Home, false, (0.0, 0.0), CONTAINER), None);
    }

    /// Sends `events` to the focused scrollview of a 1000px tall content in a 100px tall container,
    /// returning the vertical scroll progress reported to `on_scroll` after each event.
    fn scroll_progress(events: Vec<WindowEvent>) -> Vec<f32> {
        scroll_progress_with(|_, _| {}, events)
    }

    /// Like [`scroll_progress`], with a `setup` run on the context and the scrollview before the events.
    fn scroll_progress_with(
        setup: impl FnOnce(&mut Context, Entity),
        events: Vec<WindowEvent>,
    ) -> Vec<f32> {
        let mut cx = Context::default();
        cx.windows.insert(Entity::root(), WindowState::default());
        let progress = Arc::new(Mutex::new(Vec::new()));
        let progress_in = progress.clone();

        let entity = ScrollView::new(&mut cx, |_| {})
            .on_scroll(move |_, _, y| progress_in.lock().unwrap().push(y))
            .entity();
        let view = cx.views.get_mut(&entity).unwrap().downcast_mut::<ScrollView>().unwrap();
        view.inner_height.set(1000.0);
        view.container_height.set(100.0);

        // Key events are sent to the focused view, and wheel events to the hovered view.
        cx.focused = entity;
        cx.hovered = entity;
        setup(&mut cx, entity);

        for event in events {
            cx.emit_to(entity, event);
            EventManager::new().flush_events(&mut cx, |_| {});
        }

        let progress = progress.lock().unwrap();
        progress.clone()
    }

    /// A scrollview of 1000px tall content in a 100px tall container, with the frame run so that its
    /// accessibility node has been sent.
    fn accessible_scrollview() -> (Context, Entity, Signal<f32>) {
        let mut cx = Context::default();
        cx.windows.insert(Entity::root(), WindowState::default());
        let scroll_y = Signal::new(0.0);
        let entity = ScrollView::new(&mut cx, |_| {}).scroll_y(scroll_y).entity();
        let view = cx.views.get_mut(&entity).unwrap().downcast_mut::<ScrollView>().unwrap();
        view.inner_height.set(1000.0);
        view.container_height.set(100.0);
        cx.hovered = entity;
        frame(&mut cx);
        (cx, entity, scroll_y)
    }

    /// Runs the pending work and sends the accessibility update of the changed nodes.
    fn frame(cx: &mut Context) {
        vizia_reactive::Runtime::drain_pending_work();
        EventManager::new().flush_events(cx, |_| {});
        cx.tree_updates.clear();
        crate::systems::accessibility::accessibility_system(cx);
    }

    /// The vertical offset and maximum in the last accessibility update of `entity`.
    fn reported_scroll_y(cx: &Context, entity: Entity) -> Option<(f64, f64)> {
        use crate::accessibility::IntoNode;

        let update = cx.tree_updates.last()?.as_ref()?;
        let (_, node) = update.nodes.iter().find(|(id, _)| *id == entity.accesskit_id())?;
        Some((node.scroll_y()?, node.scroll_y_max()?))
    }

    #[test]
    fn the_scroll_offset_is_reported_to_assistive_technology() {
        use crate::accessibility::IntoNode;
        use crate::systems::accessibility::initial_accessibility_system;

        let (mut cx, entity, _) = accessible_scrollview();
        let node = initial_accessibility_system(&mut cx)
            .nodes
            .into_iter()
            .find(|(id, _)| *id == entity.accesskit_id())
            .unwrap()
            .1;

        assert_eq!(
            (node.scroll_y(), node.scroll_y_min(), node.scroll_y_max()),
            (Some(0.0), Some(0.0), Some(900.0))
        );
        assert!(node.supports_action(Action::ScrollDown) && node.supports_action(Action::ScrollUp));
        assert_eq!(node.scroll_x(), None, "an axis without overflow reports no offset");
    }

    #[test]
    fn scrolling_updates_the_reported_offset() {
        let (mut cx, entity, _) = accessible_scrollview();

        cx.emit_to(entity, WindowEvent::MouseScroll(0.0, -1.0));
        frame(&mut cx);

        let (offset, max) = reported_scroll_y(&cx, entity).unwrap();
        assert!((offset - 60.0).abs() < 1e-3 && max == 900.0, "{offset} of {max}");
    }

    #[test]
    fn setting_the_scroll_position_updates_the_reported_offset() {
        let (mut cx, entity, scroll_y) = accessible_scrollview();

        scroll_y.set(0.5);
        frame(&mut cx);

        let (offset, max) = reported_scroll_y(&cx, entity).unwrap();
        assert!((offset - 450.0).abs() < 1e-3 && max == 900.0, "{offset} of {max}");
    }

    #[test]
    fn split_notch_keeps_moving_and_settles() {
        let mut wheel = WheelScroll::default();
        let mut position = 0.0;
        for _ in 0..8 {
            wheel.push(0.125 * 60.0, position, 900.0);
            let step = wheel.advance(0.008);
            assert!(step > 0.0 && step < 7.5);
            position += step;
        }
        for _ in 0..30 {
            position += wheel.advance(0.016);
        }
        assert!(!wheel.pending());
        assert!((position - 60.0).abs() < 1e-4);
    }

    #[test]
    fn reversals_discard_pending_motion_and_edges_hold_no_excess() {
        let mut wheel = WheelScroll::default();
        wheel.push(60.0, 90.0, 100.0);
        assert_eq!(wheel.advance(1.0), 10.0);
        wheel.push(60.0, 100.0, 100.0);
        assert!(!wheel.pending());
        wheel.push(-60.0, 100.0, 100.0);
        let position = 100.0 + wheel.advance(0.016);
        wheel.push(0.25, position, 100.0);
        assert_eq!(wheel.advance(1.0), 0.25);
        wheel.push(-60.0, 0.0, 100.0);
        assert!(!wheel.pending());
    }

    #[test]
    fn elapsed_time_controls_motion() {
        let mut wheel = WheelScroll::default();
        wheel.push(40.0, 0.0, 900.0);
        let first = wheel.advance(0.016);
        assert!(first > 0.0 && first < 40.0);
        let mut split = WheelScroll::default();
        split.push(40.0, 0.0, 900.0);
        assert!((split.advance(0.008) + split.advance(0.008) - first).abs() < 1e-5);
    }

    #[test]
    fn animated_wheel_reuses_and_stops_the_timer() {
        let (mut cx, entity, _) = accessible_scrollview();
        let view = cx.views.get_mut(&entity).unwrap().downcast_mut::<ScrollView>().unwrap();
        view.smooth_scroll = true;

        cx.emit_to(entity, WindowEvent::MouseScroll(0.0, -0.125));
        frame(&mut cx);
        let timer = cx.wheel_timer.unwrap();
        let view = cx.views.get_mut(&entity).unwrap().downcast_mut::<ScrollView>().unwrap();
        let started = view.last_tick;
        assert_eq!(view.scroll_y.get(), 0.0);
        assert!(cx.timer_is_running(timer));

        cx.emit_to(entity, WindowEvent::MouseScroll(0.0, -0.875));
        frame(&mut cx);
        let view = cx.views.get_mut(&entity).unwrap().downcast_mut::<ScrollView>().unwrap();
        assert_eq!(view.last_tick, started);
        // Simulate a late tick without sleeping in the test.
        view.last_tick = Some(Instant::now() - Duration::from_secs(1));
        cx.emit_to(entity, WheelTick);
        frame(&mut cx);
        assert!(!cx.timer_is_running(timer));
        assert!((reported_scroll_y(&cx, entity).unwrap().0 - 60.0).abs() < 1e-3);

        cx.emit_to(entity, WindowEvent::MouseScroll(0.0, -1.0));
        frame(&mut cx);
        assert!(cx.timer_is_running(timer));
        cx.emit_to(entity, WindowEvent::MouseScrollPixels(0.0, 0.5));
        frame(&mut cx);
        assert!(!cx.timer_is_running(timer));
        assert!((reported_scroll_y(&cx, entity).unwrap().0 - 59.5).abs() < 1e-3);
    }

    #[test]
    fn removing_smooth_scrollviews_keeps_timer_registry_bounded() {
        let mut cx = Context::default();
        cx.windows.insert(Entity::root(), WindowState::default());
        let initial_timers = cx.timers.len();

        let make_scrollview = |cx: &mut Context| {
            // EventManager::flush_events leaves cx.current on the last event target,
            // so build each new ScrollView under the root entity after removals.
            let entity = cx.with_current(Entity::root(), |cx| {
                ScrollView::new(cx, |_| {}).smooth_scroll(true).entity()
            });
            let view = cx.views.get_mut(&entity).unwrap().downcast_mut::<ScrollView>().unwrap();
            view.inner_height.set(1000.0);
            view.container_height.set(100.0);
            entity
        };

        for _ in 0..5 {
            let entity = make_scrollview(&mut cx);
            cx.hovered = entity;
            cx.emit_to(entity, WindowEvent::MouseScroll(0.0, -1.0));
            frame(&mut cx);
            let timer = cx.wheel_timer.unwrap();
            assert!(cx.timer_is_running(timer));
            assert_eq!(cx.timers.len(), initial_timers + 1);
            assert_eq!(cx.active_wheel_scrolls.len(), 1);

            cx.remove(entity);
            assert!(cx.active_wheel_scrolls.is_empty());
            assert!(!cx.timer_is_running(timer));
        }

        // Removing the view that started the shared timer must not stop another active view.
        let first = make_scrollview(&mut cx);
        let second = make_scrollview(&mut cx);
        cx.emit_to(first, WindowEvent::MouseScroll(0.0, -1.0));
        cx.emit_to(second, WindowEvent::MouseScroll(0.0, -1.0));
        frame(&mut cx);
        let timer = cx.wheel_timer.unwrap();
        assert_eq!(cx.timers.len(), initial_timers + 1);
        assert_eq!(cx.active_wheel_scrolls.len(), 2);

        cx.remove(first);
        assert!(cx.timer_is_running(timer));
        assert_eq!(cx.active_wheel_scrolls.len(), 1);

        let view = cx.views.get_mut(&second).unwrap().downcast_mut::<ScrollView>().unwrap();
        view.last_tick = Some(Instant::now() - Duration::from_secs(1));
        cx.emit_to(second, WheelTick);
        frame(&mut cx);
        assert!(!cx.timer_is_running(timer));
        assert!(cx.active_wheel_scrolls.is_empty());
        assert!((reported_scroll_y(&cx, second).unwrap().0 - 60.0).abs() < 1e-3);
    }

    #[test]
    fn pixel_input_before_line_input_in_one_flush_keeps_wheel_animation() {
        let (mut cx, entity, _) = accessible_scrollview();
        let view = cx.views.get_mut(&entity).unwrap().downcast_mut::<ScrollView>().unwrap();
        view.smooth_scroll = true;

        cx.emit_to(entity, WindowEvent::MouseScrollPixels(0.0, -10.0));
        cx.emit_to(entity, WindowEvent::MouseScroll(0.0, -1.0));
        frame(&mut cx);

        let timer = cx.wheel_timer.unwrap();
        assert!(cx.timer_is_running(timer));
        let view = cx.views.get_mut(&entity).unwrap().downcast_mut::<ScrollView>().unwrap();
        assert!((view.scroll_y.get() * 900.0 - 10.0).abs() < 1e-3);
        view.last_tick = Some(Instant::now() - Duration::from_secs(1));
        cx.emit_to(entity, WheelTick);
        frame(&mut cx);

        assert!(!cx.timer_is_running(timer));
        assert!((reported_scroll_y(&cx, entity).unwrap().0 - 70.0).abs() < 1e-3);
    }

    #[test]
    fn fractional_scroll_offsets_survive_a_resize() {
        let top = scroll_offset(1000.0, 100.0, 7.5 / 900.0);
        assert!((top - 7.5).abs() < 1e-5);
        assert!((scroll_offset(1000.0, 200.0, top / 800.0) - 7.5).abs() < 1e-5);
        assert_eq!(scroll_offset(100.0, 200.0, 0.5), 0.0);
    }

    #[test]
    fn split_wheel_notches_and_pixel_reversals_accumulate() {
        let mut wheel = vec![WindowEvent::MouseScroll(0.0, -0.125); 8];
        wheel.push(WindowEvent::MouseScrollPixels(0.0, 0.25));
        wheel.push(WindowEvent::MouseScrollPixels(0.0, 100.0));
        wheel.push(WindowEvent::MouseScrollPixels(0.0, -0.5));
        let progress = scroll_progress(wheel);
        assert_eq!(progress.len(), 11);
        for (i, value) in progress[..8].iter().enumerate() {
            assert!((value * 900.0 - (i + 1) as f32 * 7.5).abs() < 1e-4);
        }
        assert!((progress[8] * 900.0 - 59.75).abs() < 1e-4);
        assert_eq!(progress[9], 0.0);
        assert!((progress[10] * 900.0 - 0.5).abs() < 1e-4);
    }

    #[test]
    fn a_wheel_notch_scrolls_the_configured_distance() {
        // The vertical wheel delta is inverted, so scrolling down is a negative delta. The progress
        // reported is the position, so the second half notch adds to the first notch.
        let wheel = vec![WindowEvent::MouseScroll(0.0, -1.0), WindowEvent::MouseScroll(0.0, -0.5)];
        let assert_close = |actual: Vec<f32>, expected: [f32; 2]| {
            assert_eq!(actual.len(), 2);
            for (actual, expected) in actual.into_iter().zip(expected) {
                assert!((actual - expected).abs() < 1e-5, "{actual} != {expected}");
            }
        };

        assert_close(scroll_progress(wheel.clone()), [60.0 / 900.0, 90.0 / 900.0]);
        let faster = |cx: &mut Context, _| {
            cx.emit(EnvironmentEvent::SetScrollSpeed(180.0));
            EventManager::new().flush_events(cx, |_| {});
        };
        assert_close(scroll_progress_with(faster, wheel), [180.0 / 900.0, 270.0 / 900.0]);
    }

    #[test]
    fn ctrl_home_and_ctrl_end_scroll_to_the_start_and_end() {
        let ctrl = |cx: &mut Context, _| cx.modifiers = Modifiers::CTRL;
        let progress = scroll_progress_with(
            ctrl,
            vec![WindowEvent::KeyDown(Code::End, None), WindowEvent::KeyDown(Code::Home, None)],
        );
        assert_eq!(progress, vec![1.0, 0.0]);

        // Other keys with Ctrl are left for shortcuts.
        let ctrl = |cx: &mut Context, _| cx.modifiers = Modifiers::CTRL;
        let progress = scroll_progress_with(ctrl, vec![WindowEvent::KeyDown(Code::PageDown, None)]);
        assert!(progress.is_empty());
    }

    #[test]
    fn clicking_content_which_cannot_be_focused_focuses_the_scrollview() {
        let mut cx = Context::default();
        cx.windows.insert(Entity::root(), WindowState::default());
        let child = Rc::new(Cell::new(Entity::null()));
        let child_in = child.clone();
        let entity = ScrollView::new(&mut cx, move |cx| {
            child_in.set(Element::new(cx).entity());
        })
        .entity();
        let child = child.get();
        let view = cx.views.get_mut(&entity).unwrap().downcast_mut::<ScrollView>().unwrap();
        view.inner_height.set(1000.0);
        view.container_height.set(100.0);
        EventManager::new().flush_events(&mut cx, |_| {});

        // Another view has focus and the click lands on content inside the scrollview.
        let other = Element::new(&mut cx).navigable(true).entity();
        cx.focused = other;
        cx.hovered = child;
        cx.emit_to(child, WindowEvent::MouseDown(MouseButton::Left));
        EventManager::new().flush_events(&mut cx, |_| {});
        assert_eq!(cx.focused, entity);
    }

    #[test]
    fn keys_scroll_the_focused_scrollview() {
        let progress = scroll_progress(vec![
            WindowEvent::KeyDown(Code::ArrowDown, None),
            WindowEvent::KeyDown(Code::End, None),
            WindowEvent::KeyDown(Code::Home, None),
        ]);
        assert_eq!(progress, vec![LINE_SCROLL / 900.0, 1.0, 0.0]);
    }

    /// Returns whether a scrollview with the given content and container heights can be focused.
    fn is_focusable(keyboard_scrollable: bool, inner_height: f32, container_height: f32) -> bool {
        let mut cx = Context::default();
        cx.windows.insert(Entity::root(), WindowState::default());

        let entity =
            ScrollView::new(&mut cx, |_| {}).keyboard_scrollable(keyboard_scrollable).entity();
        if let Some(view) = cx.views.get_mut(&entity).and_then(|v| v.downcast_mut::<ScrollView>()) {
            view.inner_height.set(inner_height);
            view.container_height.set(container_height);
        }
        EventManager::new().flush_events(&mut cx, |_| {});

        cx.style.abilities.get(entity).is_some_and(|a| a.contains(Abilities::NAVIGABLE))
    }

    #[test]
    fn only_overflowing_scrollviews_are_focusable() {
        assert!(is_focusable(true, 1000.0, 100.0));
        assert!(!is_focusable(true, 100.0, 100.0));
    }

    #[test]
    fn keyboard_scrollable_can_be_disabled() {
        assert!(!is_focusable(false, 1000.0, 100.0));
    }

    /// Sends `keys` to a focused view built by `child` inside a scrollview of a 1000px tall content in a
    /// 100px tall container, returning the vertical scroll progress reported to `on_scroll`.
    fn child_scroll_progress(
        keyboard_scrollable: bool,
        child: impl FnOnce(&mut Context) -> Entity + 'static,
        keys: &[Code],
    ) -> Vec<f32> {
        let mut cx = Context::default();
        cx.windows.insert(Entity::root(), WindowState::default());
        let progress = Arc::new(Mutex::new(Vec::new()));
        let progress_in = progress.clone();
        let child_entity = Rc::new(Cell::new(Entity::null()));
        let child_entity_in = child_entity.clone();

        let scrollview = ScrollView::new(&mut cx, move |cx| child_entity_in.set(child(cx)))
            .keyboard_scrollable(keyboard_scrollable)
            .on_scroll(move |_, _, y| progress_in.lock().unwrap().push(y))
            .entity();
        let view = cx.views.get_mut(&scrollview).unwrap().downcast_mut::<ScrollView>().unwrap();
        view.inner_height.set(1000.0);
        view.container_height.set(100.0);

        cx.focused = child_entity.get();
        for &key in keys {
            // Key presses are sent to the focused view and propagate up through its ancestors.
            cx.send_event(
                Event::new(WindowEvent::KeyDown(key, None))
                    .origin(Entity::root())
                    .propagate(Propagation::Up),
            );
            EventManager::new().flush_events(&mut cx, |_| {});
        }

        let progress = progress.lock().unwrap();
        progress.clone()
    }

    #[test]
    fn keys_ignored_by_a_focused_child_scroll_the_scrollview() {
        let progress = child_scroll_progress(
            true,
            |cx| Element::new(cx).entity(),
            &[Code::ArrowDown, Code::End],
        );
        assert_eq!(progress, vec![LINE_SCROLL / 900.0, 1.0]);
    }

    #[test]
    fn keys_used_by_a_focused_slider_do_not_scroll_the_scrollview() {
        let progress = child_scroll_progress(
            true,
            |cx| Slider::new(cx, Signal::new(0.5_f32)).entity(),
            &[Code::ArrowDown, Code::Home, Code::End],
        );
        assert!(progress.is_empty());
    }

    #[test]
    fn keys_used_by_a_focused_textbox_do_not_scroll_the_scrollview() {
        let progress = child_scroll_progress(
            true,
            |cx| Textbox::new(cx, Signal::new(String::from("text"))).entity(),
            &[Code::ArrowDown, Code::Home, Code::End, Code::PageDown],
        );
        assert!(progress.is_empty());
    }

    #[test]
    fn space_in_a_focused_child_does_not_scroll_the_scrollview() {
        let progress = child_scroll_progress(true, |cx| Element::new(cx).entity(), &[Code::Space]);
        assert!(progress.is_empty());
    }

    #[test]
    fn keys_in_a_child_do_not_scroll_when_keyboard_scrolling_is_disabled() {
        let progress =
            child_scroll_progress(false, |cx| Element::new(cx).entity(), &[Code::ArrowDown]);
        assert!(progress.is_empty());
    }
}
