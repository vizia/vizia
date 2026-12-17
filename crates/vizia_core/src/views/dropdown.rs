use crate::prelude::*;

/// A dropdown is a trigger which opens a popup containing any content.
///
/// The dropdown takes two closures, one which builds the trigger, which is shown regardless of whether the
/// popup is open or closed, and one which builds the content shown while it is open. For picking an item
/// from a list use [`Select`], and for filtering a list by typing use [`Combobox`].
///
/// The dropdown opens when it receives a [`PopupEvent::Open`], and when the arrow up or down key is pressed
/// while its trigger has focus and does not use the key itself. The popup closes on escape, which returns
/// focus to the view that opened it, and when focus moves out of the dropdown. The dropdown reports whether
/// it is expanded to assistive technologies, so give the views in the trigger a name that describes the popup.
///
/// ## Basic Dropdown
///
/// A basic dropdown displaying five options that the user can choose from.
///
/// ```ignore
/// # use vizia_core::prelude::*;
/// # let cx = &mut Context::default();
/// #
/// # let selected = Signal::new(0_u8);
/// #
/// Dropdown::new(
///     cx,
///     |cx| Label::new(cx, selected.map(|v| v.to_string())),
///     |cx| {
///         for i in 0..5 {
///             Label::new(cx, i)
///                 .on_press(move |cx| {
///                     selected.set(i);
///                     cx.emit(PopupEvent::Close); // close the popup
///                 })
///                 .width(Stretch(1.0));
///         }
///     },
/// )
/// .width(Pixels(100.0));
/// ```ignore
///
/// The line marked "close the popup" is not required for anything other than closing the popup -
/// if you leave it out, the popup will simply not close until the user clicks out of the dropdown.
///
/// ## Custom Dropdown
///
/// The dropdown doesn't have to be the current state and then a set of options - it can contain any
/// set of views in either location. Here's an example where you can use a textbox to filter a list
/// of checkboxes which pop up when you click the textbox:
///
/// ```
/// # use vizia_core::prelude::*;
/// # let cx = &mut Context::default();
///
/// #[derive(Lens, Clone, PartialEq, Eq)]
/// struct AppData {
///     values: [bool; 6],
///     filter: String,
/// }
///
/// # impl Data for AppData {
/// #     fn same(&self, other: &Self) -> bool {
/// #         self == other
/// #     }
/// # }
/// #
/// # #[derive(Debug)]
/// # enum AppEvent {
/// #     SetFilter(String),
/// #     SetValue(usize, bool),
/// # }
/// #
/// # impl Model for AppData {
/// #     fn event(&mut self, _cx: &mut EventContext, event: &mut Event) {
/// #         event.map(|msg, _| {
/// #             match msg {
/// #                 AppEvent::SetFilter(s) => self.filter = s.clone(),
/// #                 AppEvent::SetValue(i, b) => self.values[*i] = *b,
/// #             }
/// #         });
/// #     }
/// # }
/// #
/// # const LABELS: [&str; 6] = ["Bees", "Butterflies", "Dragonflies", "Crickets", "Moths", "Ladybugs"];
/// #
/// # AppData {
/// #     values: [true, false, true, false, true, false],
/// #     filter: "".to_owned(),
/// # }.build(cx);
///
/// Dropdown::new(cx, |cx| {
///     Textbox::new(cx, AppData::filter).on_edit(|cx, text| {
///         cx.emit(AppEvent::SetFilter(text));
///     })
///     .width(Pixels(100.0))
///     .height(Pixels(30.0))
/// }, |cx| {
///     Binding::new(cx, AppData::root, |cx| {
///         let lens = AppData::root.get();
///         let current = lens.get(cx);
///         for i in 0..6 {
///             if LABELS[i].to_lowercase().contains(&current.filter.to_lowercase()) {
///                 HStack::new(cx, move |cx| {
///                     Checkbox::new(cx, AppData::values.map(move |x| x[i]))
///                         .on_toggle(move |cx| {
///                             cx.emit(AppEvent::SetValue(i, !current.values[i]));
///                         });
///                     Label::new(cx, LABELS[i]);
///                 });
///             }
///         }
///     });
/// }).width(Pixels(100.0));
/// ```
pub struct Dropdown {
    pub is_open: Signal<bool>,
    pub placement: Signal<Placement>,
    pub show_arrow: Signal<bool>,
    pub arrow_size: Signal<Length>,
    pub should_reposition: Signal<bool>,
    /// The view which had focus when the popup was opened, which gets focus back when the popup is closed.
    opened_from: Entity,
}

impl Dropdown {
    /// Creates a new dropdown.
    ///
    /// # Example
    ///
    /// ```
    /// # use vizia_core::prelude::*;
    /// #
    /// # let cx = &mut Context::default();
    /// #
    /// Dropdown::new(cx, |cx| { Label::new(cx, "Text"); }, |_| {});
    /// ```
    pub fn new<F, L>(cx: &mut Context, trigger: L, content: F) -> Handle<Self>
    where
        L: 'static + Fn(&mut Context),
        F: 'static + Fn(&mut Context),
    {
        let is_open = Signal::new(false);
        let placement = Signal::new(Placement::Bottom);
        let show_arrow = Signal::new(true);
        let arrow_size = Signal::new(Length::Value(LengthValue::Px(4.0)));
        let should_reposition = Signal::new(true);

        Self {
            is_open,
            placement,
            show_arrow,
            arrow_size,
            should_reposition,
            opened_from: Entity::null(),
        }
        .build(cx, move |cx| {
            (trigger)(cx);

            // Close the popup when focus moves out of the dropdown, for example when tabbing away from its content.
            cx.add_listener(move |dropdown: &mut Dropdown, cx, event| {
                event.map(|window_event, meta| {
                    if let WindowEvent::FocusIn = window_event
                        && dropdown.is_open.get()
                        && meta.target != cx.current()
                        && !meta.target.is_descendant_of(cx.tree, cx.current())
                    {
                        dropdown.is_open.set(false);
                    }
                });
            });

            Binding::new(cx, is_open, move |cx| {
                let is_open = is_open.get();
                if is_open {
                    Popover::new(cx, |cx| {
                        (content)(cx);
                    })
                    .on_blur(|cx| cx.emit(PopupEvent::Close))
                    .placement(placement)
                    .show_arrow(show_arrow)
                    .arrow_size(arrow_size)
                    .should_reposition(should_reposition);
                }
            })
        })
        // The dropdown cannot know which of its views is the trigger, so it reports its own state.
        .role(Role::Group)
        .has_popup(HasPopup::Dialog)
        .expanded(is_open)
    }
}

impl View for Dropdown {
    fn element(&self) -> Option<&'static str> {
        Some("dropdown")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|window_event, meta| match window_event {
            // Open the popup from a focused trigger which does not use the arrow keys itself.
            WindowEvent::KeyDown(Code::ArrowDown | Code::ArrowUp, _)
                if !self.is_open.get() && meta.target != cx.current() =>
            {
                cx.emit(PopupEvent::Open);
                meta.consume();
            }

            // Assistive technologies expand and collapse the dropdown.
            WindowEvent::ActionRequest(request) => match request.action {
                Action::Expand => cx.emit(PopupEvent::Open),
                Action::Collapse => cx.emit(PopupEvent::Close),
                _ => {}
            },

            _ => {}
        });

        event.map(|popup_event, meta| match popup_event {
            PopupEvent::Open => {
                if !self.is_open.get() {
                    let focused = cx.focused();
                    self.opened_from = if focused.is_descendant_of(cx.tree, cx.current()) {
                        focused
                    } else {
                        Entity::null()
                    };
                }
                self.is_open.set_if_changed(true);
                meta.consume();
            }

            PopupEvent::Close => {
                // Only return focus if it is still inside the dropdown, so closing by clicking or tabbing
                // elsewhere does not take focus away from the view which now has it.
                let focused = cx.focused();
                if self.is_open.get()
                    && focused.is_descendant_of(cx.tree, cx.current())
                    && self.opened_from.is_descendant_of(cx.tree, cx.current())
                {
                    cx.with_current(self.opened_from, |cx| cx.focus());
                }
                self.is_open.set_if_changed(false);
                meta.consume();
            }

            PopupEvent::Switch => {
                if self.is_open.get() {
                    let focused = cx.focused();
                    if focused.is_descendant_of(cx.tree, cx.current())
                        && self.opened_from.is_descendant_of(cx.tree, cx.current())
                    {
                        cx.with_current(self.opened_from, |cx| cx.focus());
                    }
                    self.is_open.set_if_changed(false);
                } else {
                    let focused = cx.focused();
                    self.opened_from = if focused.is_descendant_of(cx.tree, cx.current()) {
                        focused
                    } else {
                        Entity::null()
                    };
                    self.is_open.set_if_changed(true);
                }
                meta.consume();
            }
        });
    }
}

impl Handle<'_, Dropdown> {
    /// Sets the position where the tooltip should appear relative to its parent element.
    /// Defaults to `Placement::Bottom`.
    pub fn placement(self, placement: impl Res<Placement> + 'static) -> Self {
        let placement = placement.to_signal(self.cx);
        self.bind(placement, move |handle| {
            let placement = placement.get();
            handle.modify(|dropdown| {
                dropdown.placement.set(placement);
            });
        })
    }

    /// Sets whether the popup should include an arrow. Defaults to true.
    pub fn show_arrow(self, show_arrow: impl Res<bool> + 'static) -> Self {
        let show_arrow = show_arrow.to_signal(self.cx);
        self.bind(show_arrow, move |handle| {
            let show_arrow = show_arrow.get();
            handle.modify(|dropdown| {
                dropdown.show_arrow.set(show_arrow);
            });
        })
    }

    /// Sets the size of the popup arrow, or gap if the arrow is hidden.
    pub fn arrow_size<U: Into<Length> + Clone + 'static>(
        self,
        size: impl Res<U> + 'static,
    ) -> Self {
        let size = size.to_signal(self.cx);
        self.bind(size, move |handle| {
            let size = size.get();
            let size = size;
            handle.modify(|dropdown| {
                dropdown.arrow_size.set(size.into());
            });
        })
    }

    /// Set to whether the popup should reposition to always be visible.
    pub fn should_reposition(self, flag: impl Res<bool> + 'static) -> Self {
        let flag = flag.to_signal(self.cx);
        self.bind(flag, move |handle| {
            let flag = flag.get();
            handle.modify(|dropdown| {
                dropdown.should_reposition.set(flag);
            });
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accessibility::IntoNode;
    use crate::context::WindowState;
    use crate::events::EventManager;
    use std::{cell::Cell, rc::Rc};

    struct Fixture {
        cx: Context,
        dropdown: Entity,
        trigger: Entity,
        item: Rc<Cell<Entity>>,
        other: Entity,
    }

    impl Fixture {
        fn new() -> Self {
            let mut cx = Context::default();
            cx.windows.insert(Entity::root(), WindowState::default());
            let item = Rc::new(Cell::new(Entity::null()));
            let item_in = item.clone();
            let dropdown = Dropdown::new(
                &mut cx,
                |cx| {
                    Button::new(cx, |cx| Label::new(cx, "Trigger"))
                        .on_press(|cx| cx.emit(PopupEvent::Open));
                },
                move |cx| item_in.set(Button::new(cx, |cx| Label::new(cx, "Item")).entity()),
            )
            .entity();
            let other = Button::new(&mut cx, |cx| Label::new(cx, "Other")).entity();
            let trigger = cx.tree.get_first_child(dropdown).unwrap();
            let mut fixture = Self { cx, dropdown, trigger, item, other };
            fixture.flush();
            fixture
        }

        fn flush(&mut self) {
            EventManager::new().flush_events(&mut self.cx, |_| {});
        }

        fn press(&mut self, code: Code) {
            // Key presses are sent to the focused view and propagate up through its ancestors.
            self.cx.send_event(
                Event::new(WindowEvent::KeyDown(code, None))
                    .origin(Entity::root())
                    .propagate(Propagation::Up),
            );
            self.flush();
        }

        fn is_open(&self) -> bool {
            self.cx
                .views
                .get(&self.dropdown)
                .unwrap()
                .downcast_ref::<Dropdown>()
                .unwrap()
                .is_open
                .get()
        }

        /// Opens the popup from the trigger and moves focus into its content.
        fn open(&mut self) {
            self.cx.focused = self.trigger;
            self.press(Code::ArrowDown);
            assert!(self.is_open());
            self.cx.focused = self.item.get();
        }
    }

    #[test]
    fn arrow_keys_open_the_popup_from_the_trigger() {
        for code in [Code::ArrowDown, Code::ArrowUp] {
            let mut fixture = Fixture::new();
            fixture.cx.focused = fixture.trigger;
            fixture.press(code);
            assert!(fixture.is_open());
        }
    }

    #[test]
    fn arrow_keys_do_not_open_the_popup_from_elsewhere() {
        let mut fixture = Fixture::new();
        fixture.cx.focused = fixture.other;
        fixture.press(Code::ArrowDown);
        assert!(!fixture.is_open());
    }

    #[test]
    fn escape_closes_the_popup_and_returns_focus_to_where_it_was_opened_from() {
        let mut fixture = Fixture::new();
        fixture.open();

        fixture.press(Code::Escape);
        assert!(!fixture.is_open());
        assert_eq!(fixture.cx.focused, fixture.trigger);
    }

    #[test]
    fn closing_does_not_take_focus_from_a_view_outside_the_dropdown() {
        let mut fixture = Fixture::new();
        fixture.open();

        fixture.cx.focused = fixture.other;
        fixture.cx.emit_to(fixture.dropdown, PopupEvent::Close);
        fixture.flush();
        assert!(!fixture.is_open());
        assert_eq!(fixture.cx.focused, fixture.other);
    }

    #[test]
    fn moving_focus_out_of_the_dropdown_closes_the_popup() {
        let mut fixture = Fixture::new();
        fixture.open();

        fixture.cx.focused = fixture.other;
        fixture.cx.emit_to(fixture.other, WindowEvent::FocusIn);
        fixture.flush();
        assert!(!fixture.is_open());
        assert_eq!(fixture.cx.focused, fixture.other);
    }

    #[test]
    fn reports_its_popup_and_state_and_handles_expand_and_collapse_requests() {
        use crate::systems::accessibility::initial_accessibility_system;

        let mut fixture = Fixture::new();
        let node = |fixture: &mut Fixture| {
            let id = fixture.dropdown.accesskit_id();
            let update = initial_accessibility_system(&mut fixture.cx);
            update.nodes.into_iter().find(|(node_id, _)| *node_id == id).unwrap().1
        };
        let request = |fixture: &mut Fixture, action| {
            let request = accesskit::ActionRequest {
                action,
                target_tree: accesskit::TreeId::ROOT,
                target_node: fixture.dropdown.accesskit_id(),
                data: None,
            };
            fixture.cx.send_event(
                Event::new(WindowEvent::ActionRequest(request)).direct(fixture.dropdown),
            );
            fixture.flush();
        };

        let closed = node(&mut fixture);
        assert_eq!(closed.has_popup(), Some(HasPopup::Dialog));
        assert_eq!(closed.is_expanded(), Some(false));
        assert!(closed.supports_action(Action::Expand));

        request(&mut fixture, Action::Expand);
        assert!(fixture.is_open());
        assert_eq!(node(&mut fixture).is_expanded(), Some(true));

        request(&mut fixture, Action::Collapse);
        assert!(!fixture.is_open());
    }
}
