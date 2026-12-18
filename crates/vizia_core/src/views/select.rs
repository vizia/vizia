use std::ops::Deref;

use crate::context::TreeProps;
use crate::icons::{ICON_CHECK, ICON_CHEVRON_DOWN, ICON_X};
use crate::prelude::*;

/// A labeled group of options in a grouped [`Select`].
#[derive(Clone, Debug, PartialEq)]
pub struct SelectGroup<L, T> {
    /// The localized label for this group.
    pub label: L,
    /// The selectable options in this group.
    pub options: Vec<T>,
}

impl<L, T> SelectGroup<L, T> {
    /// Creates a group with a label and its options.
    pub fn new(label: L, options: Vec<T>) -> Self {
        Self { label, options }
    }
}

impl<L: Clone, T: Clone> Res<SelectGroup<L, T>> for SelectGroup<L, T> {
    fn get_value(&self, _: &impl DataContext) -> SelectGroup<L, T> {
        self.clone()
    }
}

pub(crate) fn select_label<T: ToStringLocalized + Clone + 'static>(
    cx: &mut Context,
    text: Signal<T>,
) -> Handle<Label> {
    let locale = cx.environment().locale;
    Label::new(cx, text).bind(locale, move |handle| {
        let name = text.get().to_string_local(&handle);
        let entity = handle.entity();
        handle.cx.style.name.insert(entity, name);
        handle.cx.style.needs_access_update(entity);
    })
}

/// A view which allows the user to select an item from a dropdown list.
pub struct Select {
    on_select: Option<Box<dyn Fn(&mut EventContext, usize)>>,
    on_clear: Option<Box<dyn Fn(&mut EventContext)>>,
    has_clear: Signal<bool>,
    selected: Signal<Option<usize>>,
    placeholder: Signal<String>,
    is_open: Signal<bool>,
    min_selected: Signal<usize>,
    max_selected: Signal<usize>,
}

pub(crate) enum SelectEvent {
    SetOption(usize),
    Clear,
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
        Self::new_inner(cx, list, selected, show_handle, move |cx| {
            List::new(cx, list, |cx, _, item| {
                select_label(cx, item).hoverable(false);
                Svg::new(cx, ICON_CHECK).class("checkmark").size(Pixels(16.0));
            })
        })
    }

    /// Creates a Select with labeled groups and separators between non-empty groups.
    /// Empty groups are not displayed.
    ///
    /// Selection indices count options across all groups, excluding labels and separators.
    /// When groups change, callers should update the externally controlled selection as needed.
    ///
    /// ```
    /// # use vizia_core::prelude::*;
    /// # let cx = &mut Context::default();
    /// let groups = Signal::new(vec![
    ///     SelectGroup::new("Warm", vec!["Red", "Yellow"]),
    ///     SelectGroup::new("Cool", vec!["Green", "Blue"]),
    /// ]);
    /// let selected = Signal::new(None);
    /// Select::grouped(cx, groups, selected, true)
    ///     .on_select(move |_, index| selected.set(Some(index)));
    ///
    /// // Static groups can also be supplied directly.
    /// Select::grouped(cx, vec![SelectGroup::new("Sizes", vec!["Small", "Large"])],
    ///     Signal::new(None), true);
    /// ```
    pub fn grouped<G, S, L, T>(
        cx: &mut Context,
        groups: G,
        selected: S,
        show_handle: bool,
    ) -> Handle<Self>
    where
        G: Res<Vec<SelectGroup<L, T>>> + 'static,
        L: ToStringLocalized + Clone + PartialEq + 'static,
        T: ToStringLocalized + Clone + PartialEq + 'static,
        S: Res<Option<usize>> + 'static,
    {
        let groups = groups.to_signal(cx);
        let list = groups.map(|groups| {
            groups.iter().flat_map(|group| group.options.iter().cloned()).collect::<Vec<_>>()
        });
        let list = list.to_signal(cx);
        Self::new_inner(cx, list, selected, show_handle, move |cx| {
            List::new_grouped(cx, groups, |cx, _, item| {
                select_label(cx, item).hoverable(false);
                Svg::new(cx, ICON_CHECK).class("checkmark").size(Pixels(16.0));
            })
        })
    }

    fn new_inner<S, V, T, F>(
        cx: &mut Context,
        list: Signal<V>,
        selected: S,
        show_handle: bool,
        build_list: F,
    ) -> Handle<Self>
    where
        V: Deref<Target = [T]> + Clone + 'static,
        T: 'static + ToStringLocalized + Clone + PartialEq,
        S: Res<Option<usize>> + 'static,
        F: 'static + for<'a> Fn(&'a mut Context) -> Handle<'a, List>,
    {
        let is_open = Signal::new(false);
        let placeholder = Signal::new(String::new());
        let display_text = Signal::new(String::new());
        let min_selected = Signal::new(0);
        let max_selected = Signal::new(usize::MAX);
        let selected = selected.to_signal(cx);
        let has_clear = Signal::new(false);
        let show_clear = selected.map(move |selection| {
            show_handle && selection.is_some() && has_clear.get() && min_selected.get() == 0
        });
        let locale = cx.environment().locale;
        Self {
            on_select: None,
            on_clear: None,
            has_clear,
            selected,
            placeholder,
            is_open,
            min_selected,
            max_selected,
        }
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
                            .opacity(show_clear.map(|show| if *show { 0.0 } else { 1.0 }))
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

            let clear_button = if show_handle {
                Some(
                    Button::new(cx, |cx| Svg::new(cx, ICON_X).size(Pixels(16.0)))
                        .class("select-clear")
                        .variant(ButtonVariant::Text)
                        .name(Localized::new("select-clear-name"))
                        .position_type(PositionType::Absolute)
                        .size(Pixels(24.0))
                        .top(Stretch(1.0))
                        .bottom(Stretch(1.0))
                        .display(show_clear)
                        .hidden(show_clear.map(|show| !show))
                        .on_press(|cx| cx.emit(SelectEvent::Clear))
                        .entity(),
                )
            } else {
                None
            };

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
                            Action::Expand => cx.emit(PopupEvent::Open),
                            Action::Collapse => cx.emit(PopupEvent::Close),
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

                        build_list(cx)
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
                    .on_blur_filtered(
                        |cx| cx.emit(PopupEvent::Close),
                        move |cx| {
                            clear_button.is_some_and(|clear_button| {
                                cx.hovered() == clear_button
                                    || cx.hovered().is_descendant_of(cx.tree, clear_button)
                            })
                        },
                    );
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
            SelectEvent::Clear => {
                if !cx.is_disabled()
                    && self.min_selected.get() == 0
                    && self.selected.get().is_some()
                    && let Some(callback) = &self.on_clear
                {
                    self.is_open.set_if_changed(false);
                    if cx.focused() != cx.first_child()
                        && cx.focused().is_descendant_of(cx.tree, cx.current())
                    {
                        let trigger = cx.first_child();
                        cx.with_current(trigger, |cx| cx.focus());
                    }
                    callback(cx);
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

    /// Shows a clear button in place of the arrow when an option is selected.
    ///
    /// The callback must update the externally controlled selection to `None`. The button is
    /// hidden when `show_handle` is false or the minimum selection is greater than zero.
    ///
    /// ```
    /// # use vizia_core::prelude::*;
    /// # let cx = &mut Context::default();
    /// let options = Signal::new(vec!["One", "Two"]);
    /// let selected = Signal::new(None);
    /// Select::new(cx, options, selected, true)
    ///     .on_select(move |_, index| selected.set(Some(index)))
    ///     .on_clear(move |_| selected.set(None));
    /// ```
    pub fn on_clear<F>(self, callback: F) -> Self
    where
        F: 'static + Fn(&mut EventContext),
    {
        self.modify(|select: &mut Select| {
            select.on_clear = Some(Box::new(callback));
            select.has_clear.set(true);
        })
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
    use crate::systems::{binding_system, style_system};
    use std::{cell::Cell, rc::Rc};
    use vizia_storage::TreeIterator;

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

    struct GroupFixture {
        cx: Context,
        select: Entity,
        trigger: Entity,
        groups: Signal<Vec<SelectGroup<Localized, Localized>>>,
        selected: Signal<Option<usize>>,
    }

    impl GroupFixture {
        fn new() -> Self {
            let mut cx = Context::default();
            cx.windows.insert(Entity::root(), WindowState::default());
            cx.load_translation(
                "en-US".parse().unwrap(),
                "warm = Warm\ncool = Cool\nred = Red\nblue = Blue\ngreen = Green",
            )
            .unwrap();
            cx.load_translation(
                "fr".parse().unwrap(),
                "warm = Chaud\ncool = Froid\nred = Rouge\nblue = Bleu\ngreen = Vert",
            )
            .unwrap();
            cx.environment().locale.set("en-US".parse().unwrap());
            let groups = Signal::new(vec![
                SelectGroup::new(Localized::new("warm"), vec![]),
                SelectGroup::new(Localized::new("warm"), vec![Localized::new("red")]),
                SelectGroup::new(
                    Localized::new("cool"),
                    vec![Localized::new("blue"), Localized::new("green")],
                ),
                SelectGroup::new(Localized::new("cool"), vec![]),
            ]);
            let selected = Signal::new(None);
            let select = Select::grouped(&mut cx, groups, selected, true)
                .placeholder("Choose")
                .on_select(move |_, index| selected.set(Some(index)))
                .entity();
            let trigger = cx.tree.get_first_child(select).unwrap();
            let mut fixture = Self { cx, select, trigger, groups, selected };
            fixture.frame();
            fixture.cx.focused = trigger;
            fixture.key(WindowEvent::KeyDown(Code::ArrowDown, None));
            fixture
        }

        fn frame(&mut self) {
            for _ in 0..4 {
                vizia_reactive::Runtime::drain_pending_work();
                binding_system(&mut self.cx);
                style_system(&mut self.cx);
                EventManager::new().flush_events(&mut self.cx, |_| {});
            }
        }

        fn key(&mut self, event: WindowEvent) {
            self.cx.send_event(Event::new(event).origin(Entity::root()).propagate(Propagation::Up));
            self.frame();
        }

        fn with_role(&self, role: Role) -> Vec<Entity> {
            TreeIterator::subtree(&self.cx.tree, self.select)
                .filter(|entity| self.cx.style.role.get(*entity) == Some(&role))
                .collect()
        }

        fn class(&self, class: &str) -> Vec<Entity> {
            TreeIterator::subtree(&self.cx.tree, self.select)
                .filter(|entity| {
                    self.cx
                        .style
                        .classes
                        .get(*entity)
                        .is_some_and(|classes| classes.contains(class))
                })
                .collect()
        }
    }

    #[test]
    fn grouped_options_navigate_and_select_across_groups() {
        let mut fixture = GroupFixture::new();
        let options = fixture.with_role(Role::ListBoxOption);
        assert_eq!(options.len(), 3);
        assert_eq!(fixture.with_role(Role::ListBox).len(), 1);
        fixture.key(WindowEvent::KeyDown(Code::ArrowDown, None));
        assert_eq!(fixture.cx.focused, options[0]);
        fixture.key(WindowEvent::KeyDown(Code::ArrowDown, None));
        assert_eq!(fixture.cx.focused, options[1]);
        fixture.key(WindowEvent::KeyDown(Code::End, None));
        assert_eq!(fixture.cx.focused, options[2]);
        fixture.key(WindowEvent::KeyDown(Code::Home, None));
        assert_eq!(fixture.cx.focused, options[0]);
        fixture.key(WindowEvent::CharInput('b'));
        assert_eq!(fixture.cx.focused, options[1]);
        fixture.key(WindowEvent::KeyDown(Code::Enter, None));
        assert_eq!(fixture.selected.get(), Some(1));
        assert_eq!(fixture.cx.focused, fixture.trigger);
        assert_eq!(
            fixture.cx.style.text_value.get(fixture.trigger).map(String::as_str),
            Some("Blue")
        );
    }

    #[test]
    fn grouped_options_can_be_selected_by_pointer() {
        let mut fixture = GroupFixture::new();
        let option = fixture.with_role(Role::ListBoxOption)[2];
        fixture.cx.hovered = option;
        fixture.cx.send_event(Event::new(WindowEvent::Press { mouse: true }).target(option));
        fixture.frame();
        assert_eq!(fixture.selected.get(), Some(2));
        assert_eq!(fixture.cx.focused, fixture.trigger);
    }

    #[test]
    fn grouped_options_expose_named_groups_and_decorative_separators() {
        let mut fixture = GroupFixture::new();
        let groups = fixture.class("select-group");
        let options = fixture.with_role(Role::ListBoxOption);
        let separators = fixture.class("select-group-divider");
        assert_eq!(groups.len(), 2);
        assert_eq!(separators.len(), 1);
        let update = crate::systems::accessibility::initial_accessibility_system(&mut fixture.cx);
        for (group, expected_options) in [(groups[0], &options[..1]), (groups[1], &options[1..])] {
            let node = &update.nodes.iter().find(|(id, _)| *id == group.accesskit_id()).unwrap().1;
            assert_eq!(node.role(), Role::Group);
            let label = node.labelled_by().first().copied().unwrap();
            assert!(
                update.nodes.iter().any(|(id, node)| *id == label && node.role() == Role::Label)
            );
            for option in expected_options {
                assert!(node.children().contains(&option.accesskit_id()));
            }
        }
        let separator =
            &update.nodes.iter().find(|(id, _)| *id == separators[0].accesskit_id()).unwrap().1;
        assert!(separator.is_hidden());
    }

    #[test]
    fn grouped_options_update_when_groups_or_locale_change() {
        let mut fixture = GroupFixture::new();
        let label = fixture.class("select-group-label")[0];
        assert_eq!(fixture.cx.style.text.get(label).map(String::as_str), Some("Warm"));
        fixture.cx.environment().locale.set("fr".parse().unwrap());
        fixture.frame();
        assert_eq!(fixture.cx.style.text.get(label).map(String::as_str), Some("Chaud"));
        assert_eq!(fixture.cx.style.name.get(label).map(String::as_str), Some("Chaud"));
        fixture.key(WindowEvent::CharInput('v'));
        let options = fixture.with_role(Role::ListBoxOption);
        assert_eq!(fixture.cx.focused, options[2]);
        fixture.key(WindowEvent::KeyDown(Code::Enter, None));
        assert_eq!(fixture.selected.get(), Some(2));
        assert_eq!(
            fixture.cx.style.text_value.get(fixture.trigger).map(String::as_str),
            Some("Vert")
        );

        fixture.groups.update(|groups| groups[1].options.push(Localized::new("green")));
        fixture.frame();
        assert_eq!(
            fixture.cx.style.text_value.get(fixture.trigger).map(String::as_str),
            Some("Bleu")
        );
        fixture.cx.focused = fixture.trigger;
        fixture.key(WindowEvent::KeyDown(Code::ArrowDown, None));
        assert_eq!(fixture.with_role(Role::ListBoxOption).len(), 4);
    }

    #[test]
    fn grouped_options_remain_navigable_after_updates_while_open() {
        let mut fixture = GroupFixture::new();
        fixture.key(WindowEvent::KeyDown(Code::ArrowDown, None));
        fixture.groups.update(|groups| groups[1].options.push(Localized::new("green")));
        fixture.frame();
        let options = fixture.with_role(Role::ListBoxOption);
        assert_eq!(options.len(), 4);
        assert_eq!(fixture.cx.focused, options[0]);
        fixture.key(WindowEvent::KeyDown(Code::ArrowDown, None));
        assert_eq!(fixture.cx.focused, options[1]);
        fixture.key(WindowEvent::KeyDown(Code::Enter, None));
        assert_eq!(fixture.selected.get(), Some(1));
    }

    #[test]
    fn grouped_label_updates_preserve_the_active_option() {
        let mut fixture = GroupFixture::new();
        fixture.selected.set(Some(0));
        fixture.frame();
        fixture.key(WindowEvent::KeyDown(Code::ArrowDown, None));
        let options = fixture.with_role(Role::ListBoxOption);
        assert_eq!(fixture.cx.focused, options[1]);

        fixture.groups.update(|groups| {
            groups[1].label = Localized::new("warm");
        });
        fixture.frame();

        let options = fixture.with_role(Role::ListBoxOption);
        assert_eq!(fixture.cx.focused, options[1]);
        fixture.key(WindowEvent::KeyDown(Code::Enter, None));
        assert_eq!(fixture.selected.get(), Some(1));
    }

    #[test]
    fn grouped_options_can_be_emptied_and_repopulated_while_open() {
        let mut fixture = GroupFixture::new();
        fixture.key(WindowEvent::KeyDown(Code::ArrowDown, None));
        fixture.groups.set(vec![]);
        fixture.frame();
        assert!(fixture.with_role(Role::ListBoxOption).is_empty());
        assert!(fixture.class("select-group").is_empty());
        assert!(fixture.class("select-group-divider").is_empty());
        fixture.key(WindowEvent::KeyDown(Code::ArrowDown, None));
        assert_eq!(fixture.selected.get(), None);
        fixture
            .groups
            .set(vec![SelectGroup::new(Localized::new("cool"), vec![Localized::new("blue")])]);
        fixture.frame();
        let options = fixture.with_role(Role::ListBoxOption);
        assert_eq!(options.len(), 1);
        fixture.key(WindowEvent::KeyDown(Code::ArrowDown, None));
        assert_eq!(fixture.cx.focused, options[0]);
        fixture.key(WindowEvent::KeyDown(Code::Enter, None));
        assert_eq!(fixture.selected.get(), Some(0));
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

    struct ClearFixture {
        cx: Context,
        select: Entity,
        trigger: Entity,
        selected: Signal<Option<usize>>,
        minimum: Signal<usize>,
        clears: Rc<Cell<usize>>,
    }

    impl ClearFixture {
        fn new(show_handle: bool, clearable: bool, selected: Option<usize>) -> Self {
            let mut cx = Context::default();
            cx.windows.insert(Entity::root(), WindowState::default());
            cx.add_built_in_translations();
            let selected = Signal::new(selected);
            let minimum = Signal::new(0);
            let clears = Rc::new(Cell::new(0));
            let count = clears.clone();
            let items = Signal::new(vec!["One", "Two"]);
            let select = Select::new(&mut cx, items, selected, show_handle).min_selected(minimum);
            let select = if clearable {
                select.on_clear(move |_| {
                    count.set(count.get() + 1);
                    selected.set(None);
                })
            } else {
                select
            }
            .entity();
            let trigger = cx.tree.get_first_child(select).unwrap();
            let mut fixture = Self { cx, select, trigger, selected, minimum, clears };
            fixture.frame();
            fixture
        }

        fn frame(&mut self) {
            for _ in 0..3 {
                vizia_reactive::Runtime::drain_pending_work();
                binding_system(&mut self.cx);
                style_system(&mut self.cx);
                EventManager::new().flush_events(&mut self.cx, |_| {});
            }
        }

        fn clear_button(&self) -> Option<Entity> {
            TreeIterator::subtree(&self.cx.tree, self.select).find(|entity| {
                self.cx
                    .style
                    .classes
                    .get(*entity)
                    .is_some_and(|classes| classes.contains("select-clear"))
            })
        }

        fn is_visible(&self) -> bool {
            self.clear_button()
                .is_some_and(|button| self.cx.style.display.get(button) != Some(&Display::None))
        }

        fn key(&mut self, event: WindowEvent) {
            self.cx.send_event(Event::new(event).origin(Entity::root()).propagate(Propagation::Up));
            self.frame();
        }

        fn is_open(&self) -> bool {
            self.cx.views.get(&self.select).unwrap().downcast_ref::<Select>().unwrap().is_open.get()
        }
    }

    #[test]
    fn clear_button_tracks_selection_and_minimum() {
        let mut fixture = ClearFixture::new(true, true, None);
        assert!(!fixture.is_visible());
        let button = fixture.clear_button().unwrap();
        let update = crate::systems::accessibility::initial_accessibility_system(&mut fixture.cx);
        assert!(
            update.nodes.iter().find(|(id, _)| *id == button.accesskit_id()).unwrap().1.is_hidden()
        );
        fixture.selected.set(Some(0));
        fixture.frame();
        assert!(fixture.is_visible());
        fixture.minimum.set(1);
        fixture.frame();
        assert!(!fixture.is_visible());
        fixture.minimum.set(0);
        fixture.frame();
        assert!(fixture.is_visible());
        fixture.selected.set(None);
        fixture.frame();
        assert!(!fixture.is_visible());

        assert!(!ClearFixture::new(true, false, Some(0)).is_visible());
        assert!(ClearFixture::new(false, true, Some(0)).clear_button().is_none());
    }

    #[test]
    fn externally_clearing_selection_moves_focus_off_the_hidden_button() {
        let mut fixture = ClearFixture::new(true, true, Some(0));
        fixture.cx.focused = fixture.clear_button().unwrap();
        fixture.selected.set(None);
        fixture.frame();
        assert_eq!(fixture.cx.focused, fixture.trigger);
    }

    #[test]
    fn clear_button_is_keyboard_navigable_and_restores_focus() {
        for code in [Code::Enter, Code::Space] {
            let mut fixture = ClearFixture::new(true, true, Some(0));
            let button = fixture.clear_button().unwrap();
            fixture.cx.focused = fixture.trigger;
            fixture.key(WindowEvent::KeyDown(Code::Tab, None));
            assert_eq!(fixture.cx.focused, button);
            fixture.key(WindowEvent::KeyDown(code, None));
            fixture.key(WindowEvent::KeyUp(code, None));
            assert_eq!(fixture.clears.get(), 1);
            assert_eq!(fixture.selected.get(), None);
            assert_eq!(fixture.cx.focused, fixture.trigger);
            assert!(!fixture.is_visible());
            assert!(
                !fixture
                    .cx
                    .views
                    .get(&fixture.select)
                    .unwrap()
                    .downcast_ref::<Select>()
                    .unwrap()
                    .is_open
                    .get()
            );
        }
    }

    #[test]
    fn clear_button_exposes_a_named_accessible_action() {
        use crate::systems::accessibility::initial_accessibility_system;

        let mut fixture = ClearFixture::new(true, true, Some(0));
        let button = fixture.clear_button().unwrap();
        let update = initial_accessibility_system(&mut fixture.cx);
        let node = update.nodes.iter().find(|(id, _)| *id == button.accesskit_id()).unwrap();
        assert_eq!(node.1.role(), Role::Button);
        assert_eq!(node.1.label(), Some("Clear selection"));
        assert!(node.1.supports_action(Action::Click));
        fixture.cx.send_event(
            Event::new(WindowEvent::ActionRequest(accesskit::ActionRequest {
                action: Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: button.accesskit_id(),
                data: None,
            }))
            .direct(button),
        );
        fixture.frame();
        assert_eq!(fixture.clears.get(), 1);
        assert_eq!(fixture.selected.get(), None);
    }

    #[test]
    fn clear_button_accessible_name_follows_locale_changes() {
        let mut fixture = ClearFixture::new(true, true, Some(0));
        let button = fixture.clear_button().unwrap();
        fixture
            .cx
            .load_translation("fr".parse().unwrap(), "select-clear-name = Effacer la sélection")
            .unwrap();
        fixture.cx.environment().locale.set("fr".parse().unwrap());
        fixture.frame();
        assert_eq!(
            fixture.cx.style.name.get(button).map(String::as_str),
            Some("Effacer la sélection")
        );
    }

    #[test]
    fn disabled_select_does_not_clear_from_accessibility_request() {
        let mut fixture = ClearFixture::new(true, true, Some(0));
        let button = fixture.clear_button().unwrap();
        fixture.cx.style.disabled.insert(fixture.select, true);
        fixture.cx.send_event(
            Event::new(WindowEvent::ActionRequest(accesskit::ActionRequest {
                action: Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: button.accesskit_id(),
                data: None,
            }))
            .direct(button),
        );
        fixture.frame();
        assert_eq!(fixture.clears.get(), 0);
        assert_eq!(fixture.selected.get(), Some(0));
    }

    #[test]
    fn clearing_an_open_select_closes_it() {
        let mut fixture = ClearFixture::new(true, true, Some(0));
        let button = fixture.clear_button().unwrap();
        fixture.cx.focused = fixture.trigger;
        fixture.key(WindowEvent::KeyDown(Code::ArrowDown, None));
        assert!(
            fixture
                .cx
                .views
                .get(&fixture.select)
                .unwrap()
                .downcast_ref::<Select>()
                .unwrap()
                .is_open
                .get()
        );
        fixture.cx.send_event(
            Event::new(WindowEvent::ActionRequest(accesskit::ActionRequest {
                action: Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: button.accesskit_id(),
                data: None,
            }))
            .direct(button),
        );
        fixture.frame();
        assert!(
            !fixture
                .cx
                .views
                .get(&fixture.select)
                .unwrap()
                .downcast_ref::<Select>()
                .unwrap()
                .is_open
                .get()
        );
        assert_eq!(fixture.selected.get(), None);
    }

    #[test]
    fn clicking_clear_while_open_clears_and_closes_on_the_first_click() {
        let mut fixture = ClearFixture::new(true, true, Some(0));
        let button = fixture.clear_button().unwrap();
        fixture.cx.focused = fixture.trigger;
        fixture.key(WindowEvent::KeyDown(Code::ArrowDown, None));
        assert!(
            fixture
                .cx
                .views
                .get(&fixture.select)
                .unwrap()
                .downcast_ref::<Select>()
                .unwrap()
                .is_open
                .get()
        );

        fixture.cx.hovered = button;
        fixture.cx.send_event(
            Event::new(WindowEvent::MouseDown(MouseButton::Left))
                .origin(Entity::root())
                .target(button),
        );
        fixture.frame();
        assert!(
            fixture
                .cx
                .views
                .get(&fixture.select)
                .unwrap()
                .downcast_ref::<Select>()
                .unwrap()
                .is_open
                .get()
        );

        fixture.cx.hovered = button;
        fixture.cx.send_event(
            Event::new(WindowEvent::MouseUp(MouseButton::Left))
                .origin(Entity::root())
                .target(button),
        );
        fixture.frame();
        assert_eq!(fixture.clears.get(), 1);
        assert_eq!(fixture.selected.get(), None);
        assert!(!fixture.is_open());
    }

    #[test]
    fn clear_button_is_clickable_at_the_arrow_in_both_directions() {
        use crate::backend::BackendContext;
        use crate::systems::hover_system;

        for direction in [Direction::LeftToRight, Direction::RightToLeft] {
            let mut cx = Context::default();
            cx.windows.insert(Entity::root(), WindowState::default());
            cx.add_built_in_styles();
            let selected = Signal::new(Some(0));
            let select = Select::new(&mut cx, Signal::new(vec!["One", "Two"]), selected, true)
                .on_clear(move |_| selected.set(None))
                .direction(direction)
                .width(Pixels(150.0))
                .entity();
            let button = TreeIterator::subtree(&cx.tree, select)
                .find(|entity| {
                    cx.style
                        .classes
                        .get(*entity)
                        .is_some_and(|classes| classes.contains("select-clear"))
                })
                .unwrap();
            let arrow = TreeIterator::subtree(&cx.tree, select)
                .find(|entity| {
                    cx.style.classes.get(*entity).is_some_and(|classes| classes.contains("icon"))
                })
                .unwrap();
            let mut backend = BackendContext::new(cx);
            backend.set_window_size(Entity::root(), 200.0, 100.0);
            for _ in 0..3 {
                vizia_reactive::Runtime::drain_pending_work();
                binding_system(&mut backend.0);
                backend.process_style_updates();
                backend.process_visual_updates();
                EventManager::new().flush_events(&mut backend.0, |_| {});
            }
            let mut surface = skia_safe::surfaces::raster_n32_premul((200, 100)).unwrap();
            let mut dirty = skia_safe::surfaces::raster_n32_premul((200, 100)).unwrap();
            assert!(backend.draw(Entity::root(), &mut surface, &mut dirty));
            let select_bounds = backend.0.cache.get_bounds(select);
            let bounds = backend.0.cache.get_bounds(button);
            let arrow_bounds = backend.0.cache.get_bounds(arrow);
            assert!((bounds.w - 24.0).abs() < 0.1, "{direction:?}: {bounds:?}");
            assert!(
                (bounds.center().0 - arrow_bounds.center().0).abs() < 0.1,
                "{direction:?}: {bounds:?} {arrow_bounds:?}"
            );
            match direction {
                Direction::LeftToRight => {
                    assert!((select_bounds.right() - bounds.right() - 4.0).abs() < 0.1)
                }
                Direction::RightToLeft => assert!(
                    (bounds.x - select_bounds.x - 4.0).abs() < 0.1,
                    "{select_bounds:?} {bounds:?}"
                ),
                _ => unreachable!(),
            }
            (backend.0.mouse.cursor_x, backend.0.mouse.cursor_y) = bounds.center();
            hover_system(&mut backend.0, Entity::root());
            assert_eq!(backend.0.hovered, button, "{direction:?}");
            backend.0.send_event(Event::new(WindowEvent::Press { mouse: true }).target(button));
            EventManager::new().flush_events(&mut backend.0, |_| {});
            assert_eq!(selected.get(), None, "{direction:?}");
        }
    }
}
