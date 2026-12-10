use crate::prelude::*;

/// The amount the value changes by when an arrow key is pressed.
const STEP: f32 = 0.01;
/// The amount the value changes by when an arrow key is pressed while holding shift.
const LARGE_STEP: f32 = 0.1;

/// Internal events for the xypad view.
pub(crate) enum XYPadEvent {
    /// Move the value by the given amount along the x and y axes.
    Nudge(f32, f32),
}

/// A view which allows the user to manipulate 2 floating point values simultaneously on a two dimensional pane.
///
/// The values are normalized to the range `0.0..=1.0`. When focused, the arrow keys move the value
/// by a small step, or by a larger step while shift is held.
pub struct XYPad {
    value: Signal<(f32, f32)>,
    is_dragging: bool,

    on_change: Option<Box<dyn Fn(&mut EventContext, f32, f32)>>,
}

impl XYPad {
    fn normalized_from_cursor(cx: &EventContext, current: Entity, x: f32, y: f32) -> (f32, f32) {
        let bounds = cx.transformed_bounds(current);
        let width = bounds.width().max(f32::EPSILON);
        let height = bounds.height().max(f32::EPSILON);

        let dx = ((x - bounds.left()) / width).clamp(0.0, 1.0);
        let dy = ((y - bounds.top()) / height).clamp(0.0, 1.0);

        (dx, dy)
    }

    /// creates a new [XYPad] view.
    pub fn new<R: Res<(f32, f32)> + 'static>(cx: &mut Context, value: R) -> Handle<Self> {
        let value_state = value.to_signal(cx);
        let left = Memo::new(move |_| Percentage(value_state.get().0 * 100.0));
        let top = Memo::new(move |_| Percentage((1.0 - value_state.get().1) * 100.0));

        let percent = |v: f32| (v.clamp(0.0, 1.0) * 100.0).round();

        Self { value: value_state, is_dragging: false, on_change: None }
            .build(cx, |cx| {
                // Keymap actions are plain function pointers, so the steps are passed as literals.
                macro_rules! entry {
                    ($modifiers:expr, $code:expr, $name:expr, $x:expr, $y:expr) => {
                        (
                            KeyChord::new($modifiers, $code),
                            KeymapEntry::new($name, |cx| cx.emit(XYPadEvent::Nudge($x, $y)))
                                .consume(),
                        )
                    };
                }

                Keymap::from(vec![
                    entry!(Modifiers::empty(), Code::ArrowLeft, "Move Left", -STEP, 0.0),
                    entry!(Modifiers::empty(), Code::ArrowRight, "Move Right", STEP, 0.0),
                    entry!(Modifiers::empty(), Code::ArrowUp, "Move Up", 0.0, STEP),
                    entry!(Modifiers::empty(), Code::ArrowDown, "Move Down", 0.0, -STEP),
                    entry!(Modifiers::SHIFT, Code::ArrowLeft, "Move Left Far", -LARGE_STEP, 0.0),
                    entry!(Modifiers::SHIFT, Code::ArrowRight, "Move Right Far", LARGE_STEP, 0.0),
                    entry!(Modifiers::SHIFT, Code::ArrowUp, "Move Up Far", 0.0, LARGE_STEP),
                    entry!(Modifiers::SHIFT, Code::ArrowDown, "Move Down Far", 0.0, -LARGE_STEP),
                ])
                .build(cx);

                // Thumb
                Element::new(cx)
                    .position_type(PositionType::Absolute)
                    .left(left)
                    .top(top)
                    .translate(Translate::new(
                        Length::Value(LengthValue::Px(-6.0)),
                        Length::Value(LengthValue::Px(-6.0)),
                    ))
                    .size(Pixels(10.0))
                    .corner_radius(Percentage(50.0))
                    .border_width(Pixels(2.0))
                    .hoverable(false)
                    .class("thumb");
            })
            .overflow(Overflow::Hidden)
            .border_width(Pixels(1.0))
            .size(Pixels(200.0))
            .role(Role::Group)
            .text_value(
                value_state.map(move |(x, y)| format!("X {}%, Y {}%", percent(*x), percent(*y))),
            )
            .navigable(true)
    }
}

impl View for XYPad {
    fn element(&self) -> Option<&'static str> {
        Some("xypad")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|xypad_event, _| match xypad_event {
            XYPadEvent::Nudge(dx, dy) => {
                if cx.is_disabled() {
                    return;
                }
                let (x, y) = self.value.get();
                if let Some(callback) = &self.on_change {
                    (callback)(cx, (x + dx).clamp(0.0, 1.0), (y + dy).clamp(0.0, 1.0));
                }
            }
        });

        event.map(|window_event, meta| match window_event {
            WindowEvent::MouseDown(button) if *button == MouseButton::Left => {
                if cx.is_disabled() {
                    return;
                }
                let current = cx.current();
                let (mouse_x, mouse_y) = cx.mouse.left.pos_down;
                if meta.target == current || meta.target.is_descendant_of(cx.tree, current) {
                    cx.focus_with_visibility(false);
                    cx.capture();
                    let (dx, dy) = Self::normalized_from_cursor(cx, current, mouse_x, mouse_y);

                    self.is_dragging = true;

                    if let Some(callback) = &self.on_change {
                        (callback)(cx, dx, 1.0 - dy);
                    }
                }
            }

            WindowEvent::MouseUp(button) if *button == MouseButton::Left => {
                cx.set_active(false);
                cx.release();
                self.is_dragging = false;
            }

            WindowEvent::MouseMove(x, y) => {
                if self.is_dragging {
                    let current = cx.current();
                    let (dx, dy) = Self::normalized_from_cursor(cx, current, *x, *y);

                    if let Some(callback) = &self.on_change {
                        (callback)(cx, dx, 1.0 - dy);
                    }
                }
            }

            _ => {}
        });
    }
}

impl Handle<'_, XYPad> {
    /// Set the callback which will be triggered when the XYPad is manipulated.
    pub fn on_change<F: Fn(&mut EventContext, f32, f32) + 'static>(self, callback: F) -> Self {
        self.modify(|xypad| xypad.on_change = Some(Box::new(callback)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::WindowState;
    use crate::events::EventManager;
    use std::{cell::RefCell, rc::Rc};

    /// Sends `nudges` to an xypad starting at `start` and returns the values passed to `on_change`.
    fn nudge(start: (f32, f32), nudges: &[(f32, f32)]) -> Vec<(f32, f32)> {
        let mut cx = Context::default();
        cx.windows.insert(Entity::root(), WindowState::default());
        let changes = Rc::new(RefCell::new(Vec::new()));
        let changes_in = changes.clone();

        let value = Signal::new(start);
        let entity = XYPad::new(&mut cx, value)
            .on_change(move |_, x, y| changes_in.borrow_mut().push((x, y)))
            .entity();

        for &(dx, dy) in nudges {
            cx.emit_to(entity, XYPadEvent::Nudge(dx, dy));
            EventManager::new().flush_events(&mut cx, |_| {});
        }

        changes.take()
    }

    #[test]
    fn nudge_moves_each_axis_independently() {
        assert_eq!(nudge((0.5, 0.5), &[(0.1, 0.0), (0.0, -0.1)]), vec![(0.6, 0.5), (0.5, 0.4)]);
    }

    #[test]
    fn nudge_is_clamped_to_the_normalized_range() {
        assert_eq!(nudge((0.95, 0.05), &[(0.1, -0.1)]), vec![(1.0, 0.0)]);
    }
}
