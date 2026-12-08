use std::ops::Deref;

use crate::context::TreeProps;
use crate::icons::{ICON_CHECK, ICON_CHEVRON_DOWN};
use crate::prelude::*;

/// A view which allows the user to select an item from a dropdown list.
pub struct Select {
    on_select: Option<Box<dyn Fn(&mut EventContext, usize)>>,
    placeholder: Signal<String>,
    is_open: Signal<bool>,
    min_selected: Signal<usize>,
    max_selected: Signal<usize>,
}

pub(crate) enum SelectEvent {
    SetOption(usize),
}

impl Select {
    /// Creates a new [Select] view.
    pub fn new<L, S, V, T>(
        cx: &mut Context,
        list: L,
        selected: S,
        show_handle: bool,
    ) -> Handle<Self>
    where
        L: SignalGet<V> + SignalMap<V> + Res<V> + 'static,
        V: Deref<Target = [T]> + Clone + 'static,
        T: 'static + ToStringLocalized + Clone + PartialEq,
        S: Res<Option<usize>> + 'static,
    {
        let list = list.to_signal(cx);
        let is_open = Signal::new(false);
        let placeholder = Signal::new(String::new());
        let display_text = Signal::new(String::new());
        let min_selected = Signal::new(0);
        let max_selected = Signal::new(usize::MAX);
        let selected = selected.to_signal(cx);
        let locale = cx.environment().locale;
        Self { on_select: None, placeholder, is_open, min_selected, max_selected }
            .build(cx, |cx| {
                Button::new(cx, |cx| {
                    // A Label and an optional Icon
                    HStack::new(cx, move |cx| {
                        Label::new(cx, display_text)
                            .bind(list, move |handle| {
                                let text = if let Some(index) = selected.get() {
                                    list.with(|list| list.get(index).cloned())
                                        .map(|item| item.to_string_local(&handle))
                                        .unwrap_or_else(|| placeholder.get())
                                } else {
                                    placeholder.get()
                                };

                                display_text.set_if_changed(text);
                            })
                            .bind(selected, move |handle| {
                                let text = if let Some(index) = selected.get() {
                                    list.with(|list| list.get(index).cloned())
                                        .map(|item| item.to_string_local(&handle))
                                        .unwrap_or_else(|| placeholder.get())
                                } else {
                                    placeholder.get()
                                };

                                display_text.set_if_changed(text);
                            })
                            .bind(placeholder, move |handle| {
                                let text = if let Some(index) = selected.get() {
                                    list.with(|list| list.get(index).cloned())
                                        .map(|item| item.to_string_local(&handle))
                                        .unwrap_or_else(|| placeholder.get())
                                } else {
                                    placeholder.get()
                                };

                                display_text.set_if_changed(text);
                            })
                            .bind(locale, move |handle| {
                                let text = if let Some(index) = selected.get() {
                                    list.with(|list| list.get(index).cloned())
                                        .map(|item| item.to_string_local(&handle))
                                        .unwrap_or_else(|| placeholder.get())
                                } else {
                                    placeholder.get()
                                };

                                display_text.set_if_changed(text);
                            })
                            .width(Stretch(2.0))
                            .text_wrap(false)
                            .text_overflow(TextOverflow::Ellipsis)
                            .hoverable(false);
                        if show_handle {
                            Svg::new(cx, ICON_CHEVRON_DOWN)
                                .class("icon")
                                .size(Pixels(16.0))
                                .hoverable(false);
                        }
                    })
                    .width(Stretch(1.0))
                    //.gap(Stretch(1.0))
                    .gap(Pixels(8.0))
                })
                .variant(ButtonVariant::Outline)
                .width(Stretch(1.0))
                .role(Role::ComboBox)
                .has_popup(HasPopup::Listbox)
                .expanded(is_open)
                .text_value(display_text)
                .on_press(|cx| cx.emit(PopupEvent::Open));

                cx.add_listener(move |select: &mut Select, cx, event| {
                    event.map(|window_event, meta| match window_event {
                        // Close the popup when focus moves out of the select, for example when tabbing away from the list.
                        WindowEvent::FocusIn => {
                            if select.is_open.get()
                                && meta.target != cx.current()
                                && !meta.target.is_descendant_of(cx.tree, cx.current())
                            {
                                select.is_open.set(false);
                            }
                        }

                        // Assistive technologies expand and collapse the trigger.
                        WindowEvent::ActionRequest(request) if meta.target == cx.first_child() => {
                            match request.action {
                                Action::Expand => select.is_open.set_if_changed(true),
                                Action::Collapse => select.is_open.set_if_changed(false),
                                _ => {}
                            }
                        }

                        _ => {}
                    });
                });

                Binding::new(cx, is_open, move |cx| {
                    let is_open = is_open.get();
                    if is_open {
                        Popover::new(cx, |cx| {
                            let list_signal = list;

                            List::new(cx, list_signal, move |cx, _, item| {
                                Svg::new(cx, ICON_CHECK).class("checkmark").size(Pixels(16.0));
                                Label::new(cx, item.map(|v| v.clone())).hoverable(false);
                            })
                            .selectable(Selectable::Single)
                            .min_selected(min_selected)
                            .max_selected(max_selected)
                            .type_ahead_text(move |cx, index| {
                                list_signal.with(|list| {
                                    list.get(index).map(|item| item.to_string_local(cx))
                                })
                            })
                            .focus_first_item_on_focus_in(false)
                            .selection(
                                selected.map(|s| {
                                    if let Some(index) = s { vec![*index] } else { vec![] }
                                }),
                            )
                            .on_select(|cx, index| {
                                cx.emit(SelectEvent::SetOption(index));
                                cx.emit(PopupEvent::Close);
                            })
                            .focused(true);
                        })
                        .arrow_size(Pixels(4.0))
                        .on_blur(|cx| cx.emit(PopupEvent::Close));
                    }
                });
            })
            .navigable(false)
    }
}

impl View for Select {
    fn element(&self) -> Option<&'static str> {
        Some("select")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|select_event, _| match select_event {
            SelectEvent::SetOption(index) => {
                if let Some(callback) = &self.on_select {
                    (callback)(cx, *index);
                }
            }
        });

        event.map(|window_event, meta| match window_event {
            // Open the list from the trigger, as for a select-only combobox.
            WindowEvent::KeyDown(Code::ArrowDown | Code::ArrowUp, _)
                if !self.is_open.get() && meta.target == cx.first_child() =>
            {
                cx.emit(PopupEvent::Open);
                meta.consume();
            }

            _ => {}
        });

        event.map(|popup_event, meta| match popup_event {
            PopupEvent::Open => {
                self.is_open.set_if_changed(true);

                meta.consume();
            }

            PopupEvent::Close => {
                self.is_open.set_if_changed(false);
                let e = cx.first_child();
                cx.with_current(e, |cx| cx.focus());
                meta.consume();
            }

            PopupEvent::Switch => {
                self.is_open.set(!self.is_open.get());
                meta.consume();
            }
        });
    }
}

impl Handle<'_, Select> {
    /// Sets the placeholder text that appears when the textbox has no value.
    pub fn placeholder<P: ToStringLocalized + Clone + 'static>(
        self,
        placeholder: impl Res<P> + 'static,
    ) -> Self {
        //let pt = placeholder.get_value(self.cx).to_string_local(self.cx);
        //println!("Setting initial placeholder: {}", pt);
        let placeholder = placeholder.to_signal(self.cx);
        let locale = self.cx.environment().locale;

        self.bind(placeholder, move |handle| {
            let val = placeholder.get();
            let txt = val.to_string_local(&handle);
            handle.modify(|select| select.placeholder.set(txt));
        })
        .bind(locale, move |handle| {
            let val = placeholder.get();
            let txt = val.to_string_local(&handle);
            handle.modify(|select| select.placeholder.set(txt));
        })
    }

    /// Sets the callback triggered when an option is selected.
    pub fn on_select<F>(self, callback: F) -> Self
    where
        F: 'static + Fn(&mut EventContext, usize),
    {
        self.modify(|select: &mut Select| select.on_select = Some(Box::new(callback)))
    }

    /// Sets the minimum number of selected items.
    pub fn min_selected(self, min_selected: impl Res<usize> + 'static) -> Self {
        let min_selected = min_selected.to_signal(self.cx);
        self.bind(min_selected, move |handle| {
            let min_selected = min_selected.get();
            handle.modify(|select: &mut Select| select.min_selected.set(min_selected));
        })
    }

    /// Sets the maximum number of selected items.
    pub fn max_selected(self, max_selected: impl Res<usize> + 'static) -> Self {
        let max_selected = max_selected.to_signal(self.cx);
        self.bind(max_selected, move |handle| {
            let max_selected = max_selected.get();
            handle.modify(|select: &mut Select| select.max_selected.set(max_selected));
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accessibility::IntoNode;
    use crate::context::WindowState;
    use crate::events::EventManager;

    struct Fixture {
        cx: Context,
        select: Entity,
        trigger: Entity,
        other: Entity,
    }

    impl Fixture {
        fn new() -> Self {
            let mut cx = Context::default();
            cx.windows.insert(Entity::root(), WindowState::default());
            let items = Signal::new(vec!["One".to_string(), "Two".to_string()]);
            let select = Select::new(&mut cx, items, Signal::new(Some(0)), true).entity();
            let other = Button::new(&mut cx, |cx| Label::new(cx, "Other")).entity();
            let trigger = cx.tree.get_first_child(select).unwrap();
            let mut fixture = Self { cx, select, trigger, other };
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
            self.cx.views.get(&self.select).unwrap().downcast_ref::<Select>().unwrap().is_open.get()
        }
    }

    #[test]
    fn arrow_keys_open_the_list_from_the_trigger() {
        for code in [Code::ArrowDown, Code::ArrowUp] {
            let mut fixture = Fixture::new();
            fixture.cx.focused = fixture.trigger;
            fixture.press(code);
            assert!(fixture.is_open());
        }
    }

    #[test]
    fn arrow_keys_do_not_open_the_list_from_elsewhere() {
        let mut fixture = Fixture::new();
        fixture.cx.focused = fixture.other;
        fixture.press(Code::ArrowDown);
        assert!(!fixture.is_open());
    }

    #[test]
    fn escape_closes_the_list_and_focuses_the_trigger() {
        let mut fixture = Fixture::new();
        fixture.cx.focused = fixture.trigger;
        fixture.press(Code::ArrowDown);
        assert!(fixture.is_open());

        fixture.press(Code::Escape);
        assert!(!fixture.is_open());
        assert_eq!(fixture.cx.focused, fixture.trigger);
    }

    #[test]
    fn moving_focus_out_of_the_select_closes_the_list() {
        let mut fixture = Fixture::new();
        fixture.cx.focused = fixture.trigger;
        fixture.press(Code::ArrowDown);
        assert!(fixture.is_open());

        fixture.cx.focused = fixture.other;
        fixture.cx.emit_to(fixture.other, WindowEvent::FocusIn);
        fixture.flush();
        assert!(!fixture.is_open());
        assert_eq!(fixture.cx.focused, fixture.other);
    }

    #[test]
    fn trigger_is_a_combobox_which_reports_its_open_state_and_value() {
        let mut fixture = Fixture::new();
        let (style, trigger) = (&fixture.cx.style, fixture.trigger);
        assert_eq!(style.role.get(trigger), Some(&Role::ComboBox));
        assert_eq!(style.expanded.get(trigger), Some(&false));
        assert_eq!(style.text_value.get(trigger).map(String::as_str), Some("One"));

        fixture.cx.focused = fixture.trigger;
        fixture.press(Code::ArrowDown);
        assert_eq!(fixture.cx.style.expanded.get(fixture.trigger), Some(&true));
    }

    #[test]
    fn trigger_advertises_a_listbox_popup_and_the_matching_expand_action() {
        use crate::systems::accessibility::initial_accessibility_system;

        let mut fixture = Fixture::new();
        let node = |fixture: &mut Fixture| {
            let id = fixture.trigger.accesskit_id();
            let update = initial_accessibility_system(&mut fixture.cx);
            update.nodes.into_iter().find(|(node_id, _)| *node_id == id).unwrap().1
        };

        let closed = node(&mut fixture);
        assert_eq!(closed.has_popup(), Some(HasPopup::Listbox));
        assert!(closed.supports_action(Action::Expand));
        assert!(!closed.supports_action(Action::Collapse));

        fixture.cx.focused = fixture.trigger;
        fixture.press(Code::ArrowDown);
        let open = node(&mut fixture);
        assert!(open.supports_action(Action::Collapse));
        assert!(!open.supports_action(Action::Expand));
    }

    #[test]
    fn expand_and_collapse_requests_open_and_close_the_list() {
        let mut fixture = Fixture::new();
        let request = |fixture: &mut Fixture, action| {
            let request = accesskit::ActionRequest {
                action,
                target_tree: accesskit::TreeId::ROOT,
                target_node: fixture.trigger.accesskit_id(),
                data: None,
            };
            fixture.cx.send_event(
                Event::new(WindowEvent::ActionRequest(request)).direct(fixture.trigger),
            );
            fixture.flush();
        };

        request(&mut fixture, Action::Expand);
        assert!(fixture.is_open());
        request(&mut fixture, Action::Collapse);
        assert!(!fixture.is_open());
    }
}
