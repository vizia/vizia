use crate::prelude::*;

/// The distance in logical pixels a resizable view is resized by when an arrow key is pressed.
const KEY_RESIZE_STEP: f32 = 10.0;
/// The distance in logical pixels a resizable view is resized by when an arrow key is pressed while holding shift.
const KEY_RESIZE_LARGE_STEP: f32 = 50.0;

/// Internal events sent by the resize handle in response to key presses.
enum ResizeHandleEvent {
    /// Move the resizable edge by the given distance, where positive values are right and down.
    Nudge { dx: f32, dy: f32 },
}

/// A direction for resizing a resizable stack from one of its edges.
#[derive(PartialEq, Clone, Copy)]
pub enum ResizeStackDirection {
    Left,
    Right,
    Top,
    Bottom,
}

impl ResizeStackDirection {
    fn is_horizontal(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }

    fn is_vertical(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }

    fn resizes_from_leading_edge(self) -> bool {
        matches!(self, Self::Left | Self::Top)
    }
}

/// A view that can be resized by clicking and dragging from one of its edges.
///
/// The `Resizable` struct allows users to create a resizable container in a user interface.
/// It supports resizing in either a horizontal or vertical direction, as specified
/// by the `direction` field. The resizing behavior is controlled via the `on_drag` callback, which
/// is triggered during a drag operation.
pub struct Resizable {
    /// Tracks whether the edge of the view is currently being dragged.
    is_dragging: bool,

    /// A callback function that is triggered when the view is being dragged.
    /// The callback receives a mutable reference to the event context and the new size
    /// of the stack as a floating-point value.
    on_drag: Box<dyn Fn(&mut EventContext, f32)>,

    /// An optional callback function that is called when the stack is reset.
    /// This callback is triggered when the user double-clicks the resize handle,
    /// allowing the stack to return to its default size.
    on_reset: Option<Box<dyn Fn(&mut EventContext)>>,

    /// Specifies the edge from which the stack can be resized.
    direction: Memo<ResizeStackDirection>,

    /// The mouse position on the active axis when dragging starts.
    drag_start: f32,

    /// The stack size when dragging starts, in logical pixels.
    start_size: f32,
}

impl Resizable {
    /// Creates a new `Resizable` view.
    /// The `size` parameter is a `Res<Units>` source for the stack size, updated when the stack is resized.
    /// The `direction` parameter specifies which edge of the stack is resizable.
    /// The `on_drag` callback is called with the new size when the stack is being resized.
    /// The `content` closure is called to build the content of the stack.
    pub fn new<F>(
        cx: &mut Context,
        size: impl Res<Units> + Copy + 'static,
        direction: ResizeStackDirection,
        on_drag: impl Fn(&mut EventContext, f32) + 'static,
        content: F,
    ) -> Handle<Self>
    where
        F: FnOnce(&mut Context),
    {
        let text_direction = cx.environment().direction;
        let direction = Memo::new(move |_| {
            if text_direction.get() == Direction::RightToLeft {
                match direction {
                    ResizeStackDirection::Left => ResizeStackDirection::Right,
                    ResizeStackDirection::Right => ResizeStackDirection::Left,
                    other => other,
                }
            } else {
                direction
            }
        });

        Self {
            is_dragging: false,
            on_drag: Box::new(on_drag),
            on_reset: None,
            direction,
            drag_start: 0.0,
            start_size: 0.0,
        }
        .build(cx, |cx| {
            ResizeHandle::new(cx).orientation(direction.map(|dir| {
                // The handle is a separator, so it runs perpendicular to the resize direction.
                if dir.is_horizontal() { Orientation::Vertical } else { Orientation::Horizontal }
            }));
            (content)(cx);
        })
        .toggle_class("horizontal", direction.map(|dir| dir.is_vertical()))
        .toggle_class("vertical", direction.map(|dir| dir.is_horizontal()))
        .toggle_class("left", direction.map(|dir| *dir == ResizeStackDirection::Left))
        .toggle_class("right", direction.map(|dir| *dir == ResizeStackDirection::Right))
        .toggle_class("top", direction.map(|dir| *dir == ResizeStackDirection::Top))
        .toggle_class("bottom", direction.map(|dir| *dir == ResizeStackDirection::Bottom))
        .bind(direction, move |handle| {
            if direction.get().is_horizontal() {
                handle.width(size);
            } else {
                handle.height(size);
            }
        })

        // if direction.get().is_horizontal() { handle.width(size) } else { handle.height(size) }
    }
}

/// Events emitted by the `Resizable` view to indicate changes in dragging state.
pub enum ResizableEvent {
    /// Emitted when the user starts dragging the resizable edge of the stack.
    /// This event is triggered when the user presses down on the resize handle.
    /// It enables dragging behavior and locks the cursor.
    StartDrag {
        cursor_x: f32, // The x-position of the mouse cursor when dragging starts.
        cursor_y: f32, // The y-position of the mouse cursor when dragging starts.
    },

    /// Emitted when the user stops dragging the resizable edge of the stack.
    /// This event is triggered when the user releases the mouse button after dragging.
    /// It disables dragging behavior and unlocks the cursor.
    StopDrag,

    /// Emitted when the user double-clicks the resize handle.
    Reset,
}

impl View for Resizable {
    fn element(&self) -> Option<&'static str> {
        Some("resizable")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|resizable_event, event| match resizable_event {
            ResizableEvent::StartDrag { cursor_x, cursor_y } => {
                self.is_dragging = true;
                cx.set_active(true);
                cx.capture();
                cx.lock_cursor_icon();
                self.start_size = if self.direction.get().is_horizontal() {
                    cx.bounds().w / cx.scale_factor()
                } else {
                    cx.bounds().h / cx.scale_factor()
                };

                // Disable pointer events for everything while dragging
                cx.with_current(Entity::root(), |cx| {
                    cx.set_pointer_events(false);
                });

                // Prevent propagation in case the resizable stack is within another resizable stack
                event.consume();

                if self.direction.get().is_horizontal() {
                    self.drag_start = *cursor_x;
                } else {
                    self.drag_start = *cursor_y;
                }
            }

            ResizableEvent::StopDrag => {
                self.is_dragging = false;
                cx.set_active(false);
                cx.release();
                cx.unlock_cursor_icon();

                // Re-enable pointer events
                cx.with_current(Entity::root(), |cx| {
                    cx.set_pointer_events(true);
                });

                event.consume()
            }

            ResizableEvent::Reset => {
                self.is_dragging = false;
                cx.set_active(false);
                cx.release();
                cx.unlock_cursor_icon();

                // Re-enable pointer events
                cx.with_current(Entity::root(), |cx| {
                    cx.set_pointer_events(true);
                });

                if let Some(on_reset) = &self.on_reset {
                    on_reset(cx);
                }

                event.consume()
            }
        });

        event.map(|handle_event, meta| match handle_event {
            ResizeHandleEvent::Nudge { dx, dy } => {
                let direction = self.direction.get();
                let delta = if direction.is_horizontal() { *dx } else { *dy };
                let size = if direction.is_horizontal() { cx.bounds().w } else { cx.bounds().h }
                    / cx.scale_factor();

                // The edge moves in the direction of the key, so a leading edge shrinks the view.
                let new_size =
                    if direction.resizes_from_leading_edge() { size - delta } else { size + delta };

                if delta != 0.0 && new_size.is_finite() && new_size > 5.0 {
                    (self.on_drag)(cx, new_size);
                }

                meta.consume();
            }
        });

        event.map(|window_event, _| match window_event {
            WindowEvent::MouseMove(x, y) => {
                let dpi = cx.scale_factor();
                if self.is_dragging {
                    let delta = if self.direction.get().is_horizontal() {
                        (*x - self.drag_start) / dpi
                    } else {
                        (*y - self.drag_start) / dpi
                    };

                    let new_size = if self.direction.get().resizes_from_leading_edge() {
                        self.start_size - delta
                    } else {
                        self.start_size + delta
                    };

                    if new_size.is_finite() && new_size > 5.0 {
                        (self.on_drag)(cx, new_size);
                    }
                }
            }

            WindowEvent::MouseUp(button) if *button == MouseButton::Left => {
                cx.emit(ResizableEvent::StopDrag);
            }

            _ => {}
        });
    }
}

impl Handle<'_, Resizable> {
    /// Sets a callback to be called when the stack is reset, i.e. when the resize handle is double-clicked.
    pub fn on_reset<F>(self, on_reset: F) -> Self
    where
        F: Fn(&mut EventContext) + 'static,
    {
        self.modify(|this| {
            this.on_reset = Some(Box::new(on_reset));
        })
    }
}

/// The draggable edge of a [Resizable] view.
///
/// When focused, the arrow keys move the edge, holding shift for a larger step, and enter resets the size.
pub struct ResizeHandle;

impl ResizeHandle {
    pub fn new(cx: &mut Context) -> Handle<Self> {
        Self.build(cx, |cx| {
            // Keymap actions are plain function pointers, so the steps are passed as literals.
            macro_rules! entry {
                ($modifiers:expr, $code:expr, $name:expr, $dx:expr, $dy:expr) => {
                    (
                        KeyChord::new($modifiers, $code),
                        KeymapEntry::new($name, |cx| {
                            cx.emit(ResizeHandleEvent::Nudge { dx: $dx, dy: $dy })
                        })
                        .consume(),
                    )
                };
            }

            Keymap::from(vec![
                entry!(Modifiers::empty(), Code::ArrowLeft, "Move Left", -KEY_RESIZE_STEP, 0.0),
                entry!(Modifiers::empty(), Code::ArrowRight, "Move Right", KEY_RESIZE_STEP, 0.0),
                entry!(Modifiers::empty(), Code::ArrowUp, "Move Up", 0.0, -KEY_RESIZE_STEP),
                entry!(Modifiers::empty(), Code::ArrowDown, "Move Down", 0.0, KEY_RESIZE_STEP),
                entry!(
                    Modifiers::SHIFT,
                    Code::ArrowLeft,
                    "Move Left Far",
                    -KEY_RESIZE_LARGE_STEP,
                    0.0
                ),
                entry!(
                    Modifiers::SHIFT,
                    Code::ArrowRight,
                    "Move Right Far",
                    KEY_RESIZE_LARGE_STEP,
                    0.0
                ),
                entry!(Modifiers::SHIFT, Code::ArrowUp, "Move Up Far", 0.0, -KEY_RESIZE_LARGE_STEP),
                entry!(
                    Modifiers::SHIFT,
                    Code::ArrowDown,
                    "Move Down Far",
                    0.0,
                    KEY_RESIZE_LARGE_STEP
                ),
                (
                    KeyChord::new(Modifiers::empty(), Code::Enter),
                    KeymapEntry::new("Reset Size", |cx| cx.emit(ResizableEvent::Reset)).consume(),
                ),
            ])
            .build(cx);
        })
        .position_type(PositionType::Absolute)
        .z_index(10)
        .role(Role::Splitter)
        .name(Localized::new("resizable-handle-name"))
        .navigable(true)
    }
}

impl View for ResizeHandle {
    fn element(&self) -> Option<&'static str> {
        Some("resize-handle")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|window_event, _| match window_event {
            WindowEvent::PressDown { mouse } if *mouse => {
                cx.emit(ResizableEvent::StartDrag {
                    cursor_x: cx.mouse.cursor_x,
                    cursor_y: cx.mouse.cursor_y,
                });
            }

            WindowEvent::MouseDoubleClick(button) if *button == MouseButton::Left => {
                cx.emit(ResizableEvent::Reset);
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
    use std::{cell::RefCell, rc::Rc};

    /// Presses `keys` on the focused handle of a 100px wide or tall resizable view resized from
    /// `direction`, returning the sizes passed to `on_drag` and the number of resets.
    fn press(direction: ResizeStackDirection, keys: &[Code]) -> (Vec<f32>, usize) {
        let mut cx = Context::default();
        cx.windows.insert(Entity::root(), WindowState::default());
        let sizes = Rc::new(RefCell::new(Vec::new()));
        let resets = Rc::new(RefCell::new(0));
        let (sizes_in, resets_in) = (sizes.clone(), resets.clone());

        let entity = Resizable::new(
            &mut cx,
            Signal::new(Pixels(100.0)),
            direction,
            move |_, size| sizes_in.borrow_mut().push(size),
            |_| {},
        )
        .on_reset(move |_| *resets_in.borrow_mut() += 1)
        .entity();
        cx.cache.set_bounds(entity, BoundingBox { x: 0.0, y: 0.0, w: 100.0, h: 100.0 });

        // Key events are sent to the focused view.
        let handle = cx.tree.get_first_child(entity).unwrap();
        cx.focused = handle;

        for &key in keys {
            cx.emit_to(handle, WindowEvent::KeyDown(key, None));
            EventManager::new().flush_events(&mut cx, |_| {});
        }

        (sizes.take(), resets.take())
    }

    #[test]
    fn arrow_keys_move_the_edge_in_the_direction_of_the_key() {
        let step = KEY_RESIZE_STEP;
        assert_eq!(press(ResizeStackDirection::Right, &[Code::ArrowRight]).0, vec![100.0 + step]);
        assert_eq!(press(ResizeStackDirection::Right, &[Code::ArrowLeft]).0, vec![100.0 - step]);
        assert_eq!(press(ResizeStackDirection::Left, &[Code::ArrowLeft]).0, vec![100.0 + step]);
        assert_eq!(press(ResizeStackDirection::Bottom, &[Code::ArrowDown]).0, vec![100.0 + step]);
        assert_eq!(press(ResizeStackDirection::Top, &[Code::ArrowDown]).0, vec![100.0 - step]);
    }

    #[test]
    fn arrow_keys_across_the_resize_axis_are_ignored() {
        assert!(press(ResizeStackDirection::Right, &[Code::ArrowUp, Code::ArrowDown]).0.is_empty());
    }

    #[test]
    fn enter_resets_the_size() {
        assert_eq!(press(ResizeStackDirection::Right, &[Code::Enter]), (vec![], 1));
    }
}
