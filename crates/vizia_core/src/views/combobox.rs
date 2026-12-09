use std::marker::PhantomData;

use crate::context::TreeProps;
use crate::prelude::*;

/// A ComboBox view which combines a textbox with a list popup, allowing users to
/// filter options by typing.
pub struct ComboBox<
    L: SignalGet<Vec<T>>,
    S: SignalGet<usize>,
    T: 'static + Clone + ToStringLocalized,
> {
    // Text used to filter the list.
    filter_text: Signal<String>,
    // Text displayed when the textbox is not actively editing.
    placeholder: Signal<String>,
    // Callback triggered when an item is selected.
    on_select: Option<Box<dyn Fn(&mut EventContext, usize)>>,
    // Source list of values.
    list: L,
    // Selected item index in the source list.
    selected: S,
    // Whether the popup list is visible.
    is_open: Signal<bool>,
    // Highlighted source index in the filtered popup list.
    highlighted: Signal<Option<usize>>,

    p: PhantomData<T>,
}

pub(crate) enum ComboBoxEvent {
    SetOption(usize),
    SetFilterText(String),
    HighlightNext,
    HighlightPrevious,
    SelectHighlighted,
    Escape,
}

impl<L, S, T> ComboBox<L, S, T>
where
    L: SignalGet<Vec<T>> + Copy + 'static,
    T: 'static + Clone + ToStringLocalized,
    S: SignalGet<usize> + Copy + 'static,
{
    /// Creates a new [ComboBox] view.
    pub fn new(cx: &mut Context, list: L, selected: S) -> Handle<Self> {
        let filter_text = Signal::new(String::new());
        let placeholder = Signal::new(
            list.get()
                .get(selected.get())
                .map(|item| item.to_string_local(cx))
                .unwrap_or_else(|| String::from("Select")),
        );
        let is_open = Signal::new(false);
        let highlighted = Signal::new(Some(selected.get()));

        Self {
            filter_text,
            placeholder,
            on_select: None,
            list,
            selected,
            is_open,
            highlighted,
            p: PhantomData,
        }
        .build(cx, move |cx| {
            // Defocus when clicking outside the combobox while the popup is open.
            cx.add_listener(move |popup: &mut Self, cx, event| {
                let open = popup.is_open.get();
                event.map(|window_event, meta| match window_event {
                    WindowEvent::MouseDown(_) => {
                        let outside = meta.origin != cx.current()
                            && !cx.hovered.is_descendant_of(cx.tree, cx.current);
                        let focused_within = cx.focused().is_descendant_of(cx.tree, cx.current);
                        if outside && (open || focused_within) {
                            // The list may have been closed with Escape while the textbox is
                            // still editing with a filter, so finish editing either way.
                            if open || !popup.filter_text.get().is_empty() {
                                cx.emit(TextEvent::Submit(false));
                            }
                            cx.emit_custom(
                                Event::new(TextEvent::EndEdit)
                                    .target(cx.current)
                                    .propagate(Propagation::Subtree),
                            );
                            if open {
                                meta.consume();
                            }
                        }
                    }

                    WindowEvent::FocusOut => {
                        if meta.target.is_descendant_of(cx.tree, cx.current)
                            && !cx.focused().is_descendant_of(cx.tree, cx.current)
                        {
                            popup.is_open.set(false);
                        }
                    }

                    // Assistive technologies expand and collapse the textbox.
                    WindowEvent::ActionRequest(request) if meta.target == cx.first_child() => {
                        match request.action {
                            Action::Expand => popup.is_open.set_if_changed(true),
                            Action::Collapse => popup.is_open.set_if_changed(false),
                            _ => {}
                        }
                    }

                    _ => {}
                });

                // Pressing an option selects it. The list only reports newly selected items, and the
                // highlighted option is already shown as selected, so it is handled here instead.
                event.map(|list_event: &ListEvent, meta| {
                    if let ListEvent::Select(row) = list_event
                        && meta.target.is_descendant_of(cx.tree, cx.current)
                        && let Some(index) = popup.filtered_indices(cx).get(*row).copied()
                    {
                        cx.emit(ComboBoxEvent::SetOption(index));
                    }
                });
            });

            let entity = cx.current();

            let textbox = Textbox::new(cx, filter_text)
                //.on_press(|cx| cx.emit(ComboBoxEvent::OpenPopup))
                .on_edit(|cx, txt| cx.emit(ComboBoxEvent::SetFilterText(txt)))
                // Prevent blur/cancel from ending edit; this view handles it explicitly.
                .on_blur(|_| {})
                .on_cancel(|_| {})
                .width(Stretch(1.0))
                .height(Pixels(32.0))
                .placeholder(placeholder)
                .class("title")
                .role(Role::ComboBox)
                .has_popup(HasPopup::Listbox)
                .expanded(is_open)
                .active_descendant(highlighted.map(move |highlighted| {
                    highlighted
                        .map(|index| format!("{}-option-{}", entity, index))
                        .unwrap_or_default()
                }))
                .controls(format!("{}", entity))
                .entity();

            // The keymap is attached to the textbox, which has focus and handles the arrow keys itself.
            // Models receive key presses before the view they are attached to, so the keymap sees them first.
            cx.with_current(textbox, |cx| {
                Keymap::from(vec![
                    (
                        KeyChord::new(Modifiers::empty(), Code::ArrowDown),
                        KeymapEntry::new("Highlight Next", |cx| {
                            cx.emit(ComboBoxEvent::HighlightNext)
                        })
                        .consume(),
                    ),
                    (
                        KeyChord::new(Modifiers::empty(), Code::ArrowUp),
                        KeymapEntry::new("Highlight Previous", |cx| {
                            cx.emit(ComboBoxEvent::HighlightPrevious)
                        })
                        .consume(),
                    ),
                    (
                        KeyChord::new(Modifiers::empty(), Code::Escape),
                        KeymapEntry::new("Close", |cx| cx.emit(ComboBoxEvent::Escape)),
                    ),
                ])
                .build(cx);
            });

            Binding::new(cx, is_open, move |cx| {
                let open = is_open.get();

                // Enter selects the highlighted option, and is only consumed while the list is open.
                let enter = KeyChord::new(Modifiers::empty(), Code::Enter);
                if open {
                    cx.emit_to(
                        textbox,
                        KeymapEvent::InsertAction(
                            enter,
                            KeymapEntry::new("Select Highlighted", |cx| {
                                cx.emit(ComboBoxEvent::SelectHighlighted)
                            })
                            .consume(),
                        ),
                    );
                } else {
                    cx.emit_to(
                        textbox,
                        KeymapEvent::<&'static str>::RemoveAction(enter, "Select Highlighted"),
                    );
                }

                if open {
                    Popover::new(cx, move |cx: &mut Context| {
                        Binding::new(cx, list, move |cx| {
                            Binding::new(cx, filter_text, move |cx| {
                                let query = filter_text.get().to_ascii_lowercase();
                                let values = list.get();
                                let options = values
                                    .iter()
                                    .enumerate()
                                    .filter_map(|(index, item)| {
                                        let text = item.to_string_local(cx);
                                        if query.is_empty()
                                            || text.to_ascii_lowercase().contains(&query)
                                        {
                                            Some((index, text))
                                        } else {
                                            None
                                        }
                                    })
                                    .collect::<Vec<(usize, String)>>();

                                let options_state = Signal::new(options);

                                let highlighted_row = Memo::new(move |_| {
                                    let highlighted_source = highlighted.get();
                                    let row = highlighted_source.and_then(|source_index| {
                                        options_state
                                            .get()
                                            .iter()
                                            .position(|item| item.0 == source_index)
                                    });

                                    row.map(|idx| vec![idx]).unwrap_or_default()
                                });

                                List::new(cx, options_state, move |cx, _row, item| {
                                    let source_index = item.get().0;
                                    let option_id = format!("{}-option-{}", entity, source_index);
                                    cx.style.ids.insert(cx.current(), option_id.clone());
                                    cx.needs_restyle(cx.current());
                                    cx.entity_identifiers.insert(option_id, cx.current());

                                    Label::new(cx, item.map(|(_, text)| text.clone()))
                                        .hoverable(false);
                                })
                                .navigable(false)
                                .width(Stretch(1.0))
                                .selectable(Selectable::Single)
                                // The textbox keeps keyboard focus while the highlighted option is shown as selected.
                                .selection_sets_focus(false)
                                .selection(highlighted_row)
                                .show_horizontal_scrollbar(false);
                            });
                        });
                    })
                    .role(Role::ListBox)
                    .id(format!("{}", entity))
                    .should_reposition(false)
                    .arrow_size(Pixels(4.0));
                }
            });

            Binding::new(cx, selected, move |cx| {
                let selected_index = selected.get();
                if let Some(selected_item) = list.get().get(selected_index).cloned() {
                    cx.environment().locale.set_or_bind(cx, move |cx, _| {
                        placeholder.set(selected_item.to_string_local(cx));
                    });
                }
                highlighted.set(Some(selected_index));
            });
        })
    }
}

impl<L, S, T> ComboBox<L, S, T>
where
    L: SignalGet<Vec<T>>,
    T: 'static + Clone + ToStringLocalized,
    S: SignalGet<usize>,
{
    fn filtered_indices(&self, cx: &impl DataContext) -> Vec<usize> {
        let query = self.filter_text.get().to_ascii_lowercase();
        self.list
            .get()
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                if query.is_empty()
                    || item.to_string_local(cx).to_ascii_lowercase().contains(&query)
                {
                    Some(index)
                } else {
                    None
                }
            })
            .collect()
    }
}

impl<L, S, T> View for ComboBox<L, S, T>
where
    L: SignalGet<Vec<T>> + 'static,
    T: 'static + Clone + ToStringLocalized,
    S: SignalGet<usize> + 'static,
{
    fn element(&self) -> Option<&'static str> {
        Some("combobox")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|combobox_event, _| match combobox_event {
            ComboBoxEvent::SetOption(index) => {
                if let Some(selected_item) = self.list.get().get(*index).cloned() {
                    self.placeholder.set(selected_item.to_string_local(cx));
                }
                self.highlighted.set(Some(*index));

                if let Some(callback) = &self.on_select {
                    (callback)(cx, *index);
                }

                self.is_open.set(false);
                self.filter_text.set(String::new());

                cx.emit_custom(
                    Event::new(TextEvent::EndEdit)
                        .target(cx.current)
                        .propagate(Propagation::Subtree),
                );
            }

            ComboBoxEvent::SetFilterText(text) => {
                self.filter_text.set(text.clone());
                self.highlighted.set(self.filtered_indices(cx).first().copied());

                // Reopen in case it was closed with Escape.
                self.is_open.set(true);
            }

            ComboBoxEvent::HighlightNext => self.move_highlight(cx, true),

            ComboBoxEvent::HighlightPrevious => self.move_highlight(cx, false),

            ComboBoxEvent::SelectHighlighted => {
                if self.is_open.get()
                    && let Some(index) = self.highlighted.get()
                {
                    cx.emit(ComboBoxEvent::SetOption(index));
                    self.is_open.set(false);
                }
            }

            ComboBoxEvent::Escape => {
                if self.is_open.get() {
                    self.is_open.set(false);
                } else {
                    cx.emit(TextEvent::Submit(false));
                }
            }
        });

        event.map(|textbox_event, _| match textbox_event {
            TextEvent::StartEdit => {
                self.is_open.set(true);
            }

            TextEvent::Submit(enter) => {
                let selected = self.selected.get();
                if *enter {
                    // Enter behavior can be enhanced to select current focused popup row.
                } else {
                    cx.emit(ComboBoxEvent::SetOption(selected));
                }
            }

            _ => {}
        });
    }
}

impl<L, S, T> ComboBox<L, S, T>
where
    L: SignalGet<Vec<T>>,
    T: 'static + Clone + ToStringLocalized,
    S: SignalGet<usize>,
{
    /// Scrolls the highlighted option into view in the popup list.
    fn scroll_highlighted_into_view(&self, cx: &mut EventContext) {
        if let Some(index) = self.highlighted.get()
            && let Some(option) =
                cx.resolve_entity_identifier(&format!("{}-option-{}", cx.current(), index))
        {
            // The event propagates up from the option to the scrollview of the list.
            cx.emit_custom(
                Event::new(ScrollEvent::ScrollToView(option))
                    .target(option)
                    .origin(cx.current())
                    .propagate(Propagation::Up),
            );
        }
    }

    /// Moves the highlighted option forward or backward, wrapping around the filtered options.
    /// Opens the list first if it is closed.
    fn move_highlight(&mut self, cx: &mut EventContext, forward: bool) {
        let filtered = self.filtered_indices(cx);
        if self.is_open.get() {
            if filtered.is_empty() {
                return;
            }

            let current_pos = self
                .highlighted
                .get()
                .and_then(|h| filtered.iter().position(|index| *index == h))
                .unwrap_or_else(|| {
                    filtered.iter().position(|index| *index == self.selected.get()).unwrap_or(0)
                });

            let new_pos = if forward {
                (current_pos + 1) % filtered.len()
            } else if current_pos == 0 {
                filtered.len() - 1
            } else {
                current_pos - 1
            };

            self.highlighted.set(Some(filtered[new_pos]));
            self.scroll_highlighted_into_view(cx);
        } else {
            self.is_open.set(true);
            // The textbox may have stopped editing, for example after the list was dismissed.
            cx.emit_to(cx.first_child(), TextEvent::StartEdit);
            self.highlighted.set(
                self.highlighted
                    .get()
                    .filter(|h| filtered.contains(h))
                    .or_else(|| {
                        filtered
                            .iter()
                            .position(|index| *index == self.selected.get())
                            .map(|pos| filtered[pos])
                    })
                    .or_else(|| {
                        if forward { filtered.first().copied() } else { filtered.last().copied() }
                    }),
            );
        }
    }
}

impl<L, S, T> Handle<'_, ComboBox<L, S, T>>
where
    L: SignalGet<Vec<T>> + 'static,
    T: 'static + Clone + ToStringLocalized,
    S: SignalGet<usize> + 'static,
{
    /// Sets the callback triggered when an item is selected from the [ComboBox] list.
    pub fn on_select<F>(self, callback: F) -> Self
    where
        F: 'static + Fn(&mut EventContext, usize),
    {
        self.modify(|combobox: &mut ComboBox<L, S, T>| {
            combobox.on_select = Some(Box::new(callback));
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accessibility::IntoNode;
    use crate::context::WindowState;
    use crate::events::EventManager;
    use std::{cell::RefCell, rc::Rc};

    struct Fixture {
        cx: Context,
        combobox: Entity,
        textbox: Entity,
        selections: Rc<RefCell<Vec<usize>>>,
    }

    type Items = Signal<Vec<String>>;

    impl Fixture {
        fn new() -> Self {
            let mut cx = Context::default();
            cx.windows.insert(Entity::root(), WindowState::default());
            let items: Items = Signal::new(vec!["Apple".into(), "Banana".into(), "Cherry".into()]);
            let selections = Rc::new(RefCell::new(Vec::new()));
            let selections_in = selections.clone();
            let combobox = ComboBox::new(&mut cx, items, Signal::new(0usize))
                .on_select(move |_, index| selections_in.borrow_mut().push(index))
                .entity();
            let textbox = cx.tree.get_first_child(combobox).unwrap();
            let mut fixture = Self { cx, combobox, textbox, selections };
            fixture.flush();
            fixture
        }

        /// Focuses the textbox and starts editing, as clicking on it does.
        fn start_editing(&mut self) {
            self.cx.emit_to(self.textbox, TextEvent::StartEdit);
            self.flush();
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

        fn type_char(&mut self, character: char) {
            self.cx.send_event(
                Event::new(WindowEvent::CharInput(character))
                    .origin(Entity::root())
                    .propagate(Propagation::Up),
            );
            self.flush();
        }

        fn view<R>(&self, f: impl FnOnce(&ComboBox<Items, Signal<usize>, String>) -> R) -> R {
            f(self
                .cx
                .views
                .get(&self.combobox)
                .unwrap()
                .downcast_ref::<ComboBox<Items, Signal<usize>, String>>()
                .unwrap())
        }

        fn is_open(&self) -> bool {
            self.view(|view| view.is_open.get())
        }

        fn highlighted(&self) -> Option<usize> {
            self.view(|view| view.highlighted.get())
        }

        fn filter_text(&self) -> String {
            self.view(|view| view.filter_text.get())
        }

        fn placeholder(&self) -> String {
            self.view(|view| view.placeholder.get())
        }

        fn selections(&self) -> Vec<usize> {
            self.selections.borrow().clone()
        }
    }

    #[test]
    fn arrow_keys_in_the_textbox_open_the_list_and_move_the_highlight() {
        let mut fixture = Fixture::new();
        fixture.cx.focused = fixture.textbox;

        fixture.press(Code::ArrowDown);
        assert!(fixture.is_open());
        assert_eq!(fixture.highlighted(), Some(0));

        fixture.press(Code::ArrowDown);
        assert_eq!(fixture.highlighted(), Some(1));
        fixture.press(Code::ArrowUp);
        assert_eq!(fixture.highlighted(), Some(0));
    }

    #[test]
    fn keyboard_focus_stays_in_the_textbox_while_the_list_is_open() {
        let mut fixture = Fixture::new();
        fixture.start_editing();
        assert!(fixture.is_open());
        assert_eq!(fixture.cx.focused, fixture.textbox);

        fixture.press(Code::ArrowDown);
        fixture.press(Code::ArrowDown);
        assert_eq!(fixture.cx.focused, fixture.textbox);
    }

    #[test]
    fn typing_filters_the_list_while_it_is_open() {
        let mut fixture = Fixture::new();
        fixture.start_editing();

        fixture.type_char('c');
        assert_eq!(fixture.filter_text(), "c");
        assert_eq!(fixture.highlighted(), Some(2));
        assert_eq!(fixture.cx.focused, fixture.textbox);
    }

    #[test]
    fn enter_selects_the_highlighted_option_and_closes_the_list() {
        let mut fixture = Fixture::new();
        fixture.cx.focused = fixture.textbox;
        fixture.press(Code::ArrowDown);
        fixture.press(Code::ArrowDown);

        fixture.press(Code::Enter);
        assert_eq!(fixture.selections(), vec![1]);
        assert!(!fixture.is_open());
    }

    #[test]
    fn escape_closes_the_list() {
        let mut fixture = Fixture::new();
        fixture.cx.focused = fixture.textbox;
        fixture.press(Code::ArrowDown);
        assert!(fixture.is_open());

        fixture.press(Code::Escape);
        assert!(!fixture.is_open());
    }

    #[test]
    fn the_textbox_keeps_focus_and_its_focus_ring_after_escape_ended_editing() {
        let mut fixture = Fixture::new();
        fixture.start_editing();
        fixture.cx.set_pseudo_class(fixture.textbox, PseudoClassFlags::FOCUS_VISIBLE, true);
        fixture.press(Code::Escape);
        fixture.press(Code::Escape);

        assert_eq!(fixture.cx.focused, fixture.textbox);
        assert!(
            fixture
                .cx
                .style
                .pseudo_classes
                .get(fixture.textbox)
                .is_some_and(|flags| flags.contains(PseudoClassFlags::FOCUS_VISIBLE))
        );

        // Opening the list with the keyboard starts editing again.
        fixture.press(Code::ArrowDown);
        assert!(fixture.is_open());
    }

    #[test]
    fn clicking_elsewhere_after_closing_with_escape_ends_editing() {
        let mut fixture = Fixture::new();
        let ended = Rc::new(RefCell::new(Vec::new()));
        let ended_in = ended.clone();
        fixture.cx.add_global_listener(move |_, event| {
            event.map(|text_event: &TextEvent, meta| {
                if matches!(text_event, TextEvent::EndEdit) {
                    ended_in.borrow_mut().push(meta.target);
                }
            });
        });
        fixture.start_editing();
        fixture.type_char('c');
        fixture.press(Code::Escape);
        assert!(!fixture.is_open());
        assert_eq!(fixture.filter_text(), "c");
        ended.borrow_mut().clear();

        fixture.cx.hovered = Entity::root();
        fixture.cx.send_event(
            Event::new(WindowEvent::MouseDown(MouseButton::Left)).target(Entity::root()),
        );
        fixture.flush();
        assert_eq!(fixture.filter_text(), "");
        assert!(!ended.borrow().is_empty());
    }

    #[test]
    fn moving_the_highlight_asks_the_list_to_scroll_the_option_into_view() {
        let mut fixture = Fixture::new();
        let requests = Rc::new(RefCell::new(Vec::new()));
        let requests_in = requests.clone();
        fixture.cx.add_global_listener(move |_, event| {
            event.map(|scroll_event: &ScrollEvent, meta| {
                if let ScrollEvent::ScrollToView(entity) = scroll_event {
                    requests_in.borrow_mut().push((*entity, meta.target, meta.propagation));
                }
            });
        });
        fixture.cx.focused = fixture.textbox;
        fixture.press(Code::ArrowDown);
        requests.borrow_mut().clear();

        fixture.press(Code::ArrowDown);
        let second_option = fixture
            .cx
            .entity_identifiers
            .get(&format!("{}-option-1", fixture.combobox))
            .copied()
            .unwrap();
        assert_eq!(*requests.borrow(), vec![(second_option, second_option, Propagation::Up)]);
    }

    /// Replays the incremental accessibility updates sent after `action` on top of `nodes`, one at a
    /// time as an accessibility client receives them, and returns the (node, referenced node) pairs of
    /// `controls` and children which referred to a node missing from the tree after any update.
    ///
    /// A client can query the tree between two updates, so each update must leave a valid tree.
    fn dangling_references(
        fixture: &mut Fixture,
        nodes: &mut std::collections::HashMap<accesskit::NodeId, accesskit::Node>,
        action: impl FnOnce(&mut Fixture),
    ) -> Vec<(accesskit::NodeId, accesskit::NodeId)> {
        use crate::systems::accessibility::accessibility_system;

        action(fixture);
        accessibility_system(&mut fixture.cx);

        let mut dangling = Vec::new();
        for update in fixture.cx.tree_updates.drain(..).flatten() {
            // A client rejects nodes which are neither in the tree nor a child of a node in the update.
            let children: std::collections::HashSet<_> =
                update.nodes.iter().flat_map(|(_, node)| node.children().iter().copied()).collect();
            let orphans: Vec<_> = update
                .nodes
                .iter()
                .map(|(id, _)| *id)
                .filter(|id| !nodes.contains_key(id) && !children.contains(id))
                .collect();
            assert!(orphans.is_empty(), "update includes orphan nodes {orphans:?}");

            nodes.extend(update.nodes);

            // Only nodes which are reachable from the root through children are part of the tree.
            let root = Entity::root().accesskit_id();
            let mut reachable = std::collections::HashSet::new();
            let mut stack = vec![root];
            while let Some(id) = stack.pop() {
                if let Some(node) = nodes.get(&id)
                    && reachable.insert(id)
                {
                    stack.extend(node.children().iter().copied());
                }
            }

            dangling.extend(reachable.iter().flat_map(|id| {
                let node = &nodes[id];
                node.controls()
                    .iter()
                    .chain(node.children())
                    .map(move |other| (*id, *other))
                    .filter(|(_, other)| !reachable.contains(other))
                    .collect::<Vec<_>>()
            }));
        }
        dangling
    }

    #[test]
    fn accessibility_nodes_never_refer_to_nodes_missing_from_the_tree() {
        use crate::systems::accessibility::initial_accessibility_system;

        let mut fixture = Fixture::new();
        let mut nodes: std::collections::HashMap<_, _> =
            initial_accessibility_system(&mut fixture.cx).nodes.into_iter().collect();
        fixture.cx.tree_updates.clear();
        fixture.cx.focused = fixture.textbox;

        assert_eq!(dangling_references(&mut fixture, &mut nodes, |f| f.press(Code::ArrowDown)), []);
        assert!(fixture.is_open());
        assert_eq!(dangling_references(&mut fixture, &mut nodes, |f| f.press(Code::Escape)), []);
        assert!(!fixture.is_open());

        // Selecting an option with the keyboard closes the list.
        assert_eq!(dangling_references(&mut fixture, &mut nodes, |f| f.press(Code::ArrowDown)), []);
        assert_eq!(dangling_references(&mut fixture, &mut nodes, |f| f.press(Code::Enter)), []);
        assert!(!fixture.is_open());

        // So does pressing an option with the mouse.
        assert_eq!(dangling_references(&mut fixture, &mut nodes, |f| f.press(Code::ArrowDown)), []);
        assert!(fixture.is_open());
        let option = fixture
            .cx
            .entity_identifiers
            .get(&format!("{}-option-1", fixture.combobox))
            .copied()
            .unwrap();
        assert_eq!(
            dangling_references(&mut fixture, &mut nodes, |f| {
                // Pressing an option emits a select event from it.
                f.cx.send_event(
                    Event::new(ListEvent::Select(1))
                        .target(option)
                        .origin(option)
                        .propagate(Propagation::Up),
                );
                f.flush();
            }),
            []
        );
        assert!(!fixture.is_open());
        assert_eq!(fixture.selections(), vec![0, 1]);
    }

    #[test]
    fn typing_never_leaves_nodes_referring_to_nodes_missing_from_the_tree() {
        use crate::systems::accessibility::initial_accessibility_system;

        let mut fixture = Fixture::new();
        let mut nodes: std::collections::HashMap<_, _> =
            initial_accessibility_system(&mut fixture.cx).nodes.into_iter().collect();
        fixture.cx.tree_updates.clear();

        assert_eq!(dangling_references(&mut fixture, &mut nodes, |f| f.start_editing()), []);
        assert!(fixture.is_open());
        for character in ['c', 'h', 'e'] {
            assert_eq!(
                dangling_references(&mut fixture, &mut nodes, |f| f.type_char(character)),
                []
            );
        }
        assert_eq!(fixture.filter_text(), "che");
    }

    #[test]
    fn clicking_the_only_filtered_option_selects_it_with_one_click() {
        let mut fixture = Fixture::new();
        fixture.start_editing();
        fixture.type_char('c');
        assert_eq!(fixture.highlighted(), Some(2));

        // The remaining option is the highlighted one, which the list shows as selected.
        let option = fixture
            .cx
            .entity_identifiers
            .get(&format!("{}-option-2", fixture.combobox))
            .copied()
            .unwrap();
        fixture.cx.send_event(
            Event::new(ListEvent::Select(0))
                .target(option)
                .origin(option)
                .propagate(Propagation::Up),
        );
        fixture.flush();

        assert_eq!(fixture.selections(), vec![2]);
        assert!(!fixture.is_open());
    }

    #[test]
    fn only_selecting_an_option_changes_the_placeholder() {
        let mut fixture = Fixture::new();
        fixture.start_editing();
        assert_eq!(fixture.placeholder(), "Apple");

        // Filtering and moving the highlight do not change the selected option shown by the placeholder.
        fixture.type_char('c');
        assert_eq!(fixture.placeholder(), "Apple");
        fixture.press(Code::ArrowDown);
        assert_eq!(fixture.placeholder(), "Apple");

        fixture.press(Code::Enter);
        assert_eq!(fixture.selections(), vec![2]);
        assert_eq!(fixture.placeholder(), "Cherry");
    }

    #[test]
    fn reports_its_popup_and_state_and_handles_expand_and_collapse_requests() {
        use crate::systems::accessibility::initial_accessibility_system;

        let mut fixture = Fixture::new();
        let node = |fixture: &mut Fixture| {
            let id = fixture.textbox.accesskit_id();
            let update = initial_accessibility_system(&mut fixture.cx);
            update.nodes.into_iter().find(|(node_id, _)| *node_id == id).unwrap().1
        };
        let request = |fixture: &mut Fixture, action| {
            let request = accesskit::ActionRequest {
                action,
                target_tree: accesskit::TreeId::ROOT,
                target_node: fixture.textbox.accesskit_id(),
                data: None,
            };
            fixture.cx.send_event(
                Event::new(WindowEvent::ActionRequest(request)).direct(fixture.textbox),
            );
            fixture.flush();
        };

        let closed = node(&mut fixture);
        assert_eq!(closed.role(), Role::ComboBox);
        assert_eq!(closed.has_popup(), Some(HasPopup::Listbox));
        assert_eq!(closed.is_expanded(), Some(false));

        request(&mut fixture, Action::Expand);
        assert!(fixture.is_open());
        assert_eq!(node(&mut fixture).is_expanded(), Some(true));

        request(&mut fixture, Action::Collapse);
        assert!(!fixture.is_open());
    }
}
