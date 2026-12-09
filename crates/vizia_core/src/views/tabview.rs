use std::ops::Deref;
use std::sync::Arc;

use crate::icons::ICON_X;
use crate::prelude::*;

pub enum TabListEvent {
    SetSelected(usize),
    CloseFocused,
    RequestClose(usize),
    SetTabListName(String),
    SetTabListLabeledBy(String),
}

pub struct TabView {
    selected_index: Signal<usize>,
    is_vertical: Signal<bool>,
    tablist_name: Signal<String>,
    tablist_labeled_by: Signal<Option<String>>,
    on_select: Option<Box<dyn Fn(&mut EventContext, usize)>>,
    on_close: Option<Box<dyn Fn(&mut EventContext, usize)>>,
}

impl TabView {
    pub fn new<S, V, T, F>(cx: &mut Context, list: S, content: F) -> Handle<Self>
    where
        S: Res<V> + 'static,
        V: Deref<Target = [T]> + Clone + 'static,
        T: PartialEq + Clone + 'static,
        F: 'static + Clone + Fn(&mut Context, usize, T) -> TabPair,
    {
        let selected_index = Signal::new(0usize);
        let is_vertical = Signal::new(false);
        let tablist_name = Signal::new(String::from("Tabs"));
        let tablist_labeled_by = Signal::new(None::<String>);
        let list = list.to_signal(cx);

        Self {
            selected_index,
            is_vertical,
            tablist_name,
            tablist_labeled_by,
            on_select: None,
            on_close: None,
        }
        .build(cx, move |cx| {
            let tabview_entity = cx.current();
            let content_for_headers = content.clone();

            let tablist_entity = TabList::new(cx, list, move |cx, index, item, is_selected| {
                let tab_id = format!("{}-tab-{}", tabview_entity, index);
                let panel_id = format!("{}-panel-{}", tabview_entity, index);
                let tab_pair = (content_for_headers)(cx, index, item);
                let builder = tab_pair.header;
                let menu = tab_pair.menu;
                let closeable = tab_pair.closeable;

                let mut tab = Tab::with_content(cx, index, builder)
                    .id(tab_id)
                    .controls(panel_id)
                    .checked(is_selected)
                    .focused(is_selected)
                    .selected(is_selected)
                    .toggle_class("vertical", is_vertical);

                if let Some(menu_builder) = menu {
                    tab = tab.menu(menu_builder);
                }

                if closeable {
                    tab = tab.on_close(move |cx| {
                        cx.emit_to(tabview_entity, TabListEvent::RequestClose(index));
                    });
                }

                tab
            })
            .vertical(is_vertical)
            .orientation(is_vertical.map(|vertical| {
                if *vertical { Orientation::Vertical } else { Orientation::Horizontal }
            }))
            .name(tablist_name)
            .selection(selected_index)
            .on_select(move |cx, index| {
                cx.emit_to(tabview_entity, TabListEvent::SetSelected(index))
            })
            .on_close(move |cx, index| {
                cx.emit_to(tabview_entity, TabListEvent::RequestClose(index))
            })
            .toggle_class("vertical", is_vertical)
            .entity();

            Binding::new(cx, tablist_labeled_by, move |cx| {
                if let Some(label_id) = tablist_labeled_by.get() {
                    cx.style.labelled_by.insert(tablist_entity, label_id);
                    cx.style.needs_access_update(tablist_entity);
                }
            });

            // The tabs are not focusable themselves, so the focused list reports the selected tab.
            Binding::new(cx, selected_index, move |cx| {
                if let Some(list_entity) = cx.tree.get_first_child(tablist_entity) {
                    let tab_id = format!("{}-tab-{}", tabview_entity, selected_index.get());
                    cx.style.active_descendant.insert(list_entity, tab_id);
                    cx.style.needs_access_update(list_entity);
                }
            });

            VStack::new(cx, move |cx| {
                Binding::new(cx, list, move |cx| {
                    let list_values = list.get();
                    let content_for_panels = content.clone();

                    for (index, item) in list_values.iter().cloned().enumerate() {
                        let content_for_panel = content_for_panels.clone();
                        let tab_id = format!("{}-tab-{}", tabview_entity, index);
                        let panel_id = format!("{}-panel-{}", tabview_entity, index);

                        TabPanel::new(cx, index, selected_index, move |cx| {
                            ((content_for_panel)(cx, index, item.clone()).content)(cx);
                        })
                        .id(panel_id)
                        .role(Role::TabPanel)
                        .labeled_by(tab_id)
                        .hidden(selected_index.map(move |selected| *selected != index));
                    }
                });
            })
            .overflow(Overflow::Hidden)
            .class("tabview-content-wrapper");
        })
        .toggle_class("vertical", is_vertical)
    }
}

impl View for TabView {
    fn element(&self) -> Option<&'static str> {
        Some("tabview")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|tab_event, meta| match tab_event {
            TabListEvent::SetSelected(index) => {
                if self.selected_index.get() != *index {
                    self.selected_index.set(*index);
                    if let Some(callback) = &self.on_select {
                        (callback)(cx, *index);
                    }
                }
                meta.consume();
            }

            TabListEvent::CloseFocused => {}

            TabListEvent::RequestClose(index) => {
                if let Some(callback) = &self.on_close {
                    (callback)(cx, *index);
                }
                meta.consume();
            }

            TabListEvent::SetTabListName(name) => {
                self.tablist_name.set_if_changed(name.clone());
                meta.consume();
            }

            TabListEvent::SetTabListLabeledBy(id) => {
                self.tablist_labeled_by.set_if_changed(Some(id.clone()));
                meta.consume();
            }
        });
    }
}

impl Handle<'_, TabView> {
    pub fn vertical(self) -> Self {
        self.modify(|tabview: &mut TabView| {
            tabview.is_vertical.set(true);
        })
    }

    pub fn on_select(self, callback: impl Fn(&mut EventContext, usize) + 'static) -> Self {
        self.modify(|tabview: &mut TabView| tabview.on_select = Some(Box::new(callback)))
    }

    pub fn on_close(self, callback: impl Fn(&mut EventContext, usize) + 'static) -> Self {
        self.modify(|tabview: &mut TabView| tabview.on_close = Some(Box::new(callback)))
    }

    pub fn tablist_name<U>(mut self, name: impl Res<U>) -> Self
    where
        U: ToStringLocalized + 'static,
    {
        name.set_or_bind(self.context(), |cx, name| {
            let name = name.get_value(cx).to_string_local(cx);
            cx.emit(TabListEvent::SetTabListName(name));
        });

        self
    }

    pub fn tablist_labeled_by<U>(mut self, id: impl Res<U>) -> Self
    where
        U: Into<String> + Clone + 'static,
    {
        id.set_or_bind(self.context(), |cx, id| {
            cx.emit(TabListEvent::SetTabListLabeledBy(id.get_value(cx).into()));
        });

        self
    }

    pub fn with_selected<U: Into<usize> + Clone + 'static>(
        mut self,
        selected: impl Res<U> + 'static,
    ) -> Self {
        let _entity = self.entity();
        let selected = selected.to_signal(self.context());
        self.bind(selected, move |handle| {
            let index = selected.get().into();
            handle.modify(|tabview: &mut TabView| {
                tabview.selected_index.set(index);
            });
        })
    }
}

/// A panel associated with a tab index.
///
/// The panel content is shown when its index matches the selected index and hidden otherwise.
pub struct TabPanel {}

impl TabPanel {
    pub fn new<U, F>(
        cx: &mut Context,
        index: usize,
        selected_index: impl Res<U> + 'static,
        content: F,
    ) -> Handle<Self>
    where
        U: Into<usize> + Clone + 'static,
        F: 'static + Fn(&mut Context),
    {
        let selected_index = selected_index.to_signal(cx);

        Self {}
            .build(cx, move |cx| {
                (content)(cx);
            })
            .display(selected_index.map(move |selected| {
                if selected.clone().into() == index { Display::Flex } else { Display::None }
            }))
    }
}

impl View for TabPanel {
    fn element(&self) -> Option<&'static str> {
        Some("tabpanel")
    }
}

pub struct TabPair {
    pub header: Box<dyn Fn(&mut Context)>,
    pub content: Box<dyn Fn(&mut Context)>,
    pub menu: Option<Box<dyn for<'a> Fn(&'a mut Context) -> Handle<'a, Popover>>>,
    pub closeable: bool,
}

impl TabPair {
    pub fn new<H, C>(header: H, content: C) -> Self
    where
        H: 'static + Fn(&mut Context),
        C: 'static + Fn(&mut Context),
    {
        Self { header: Box::new(header), content: Box::new(content), menu: None, closeable: false }
    }

    pub fn menu<M>(mut self, menu: M) -> Self
    where
        M: 'static + for<'a> Fn(&'a mut Context) -> Handle<'a, Popover>,
    {
        self.menu = Some(Box::new(menu));
        self
    }

    pub fn closeable(mut self, closeable: bool) -> Self {
        self.closeable = closeable;
        self
    }
}

pub struct Tab {
    index: usize,
    on_close: Option<Arc<dyn Fn(&mut EventContext) + Send + Sync>>,
    has_close: Signal<bool>,
}

impl Tab {
    pub fn with_content<F>(cx: &mut Context, index: usize, content: F) -> Handle<Self>
    where
        F: 'static + Fn(&mut Context),
    {
        let has_close = Signal::new(false);

        Self { index, on_close: None, has_close }
            .build(cx, move |cx| {
                (content)(cx);

                Binding::new(cx, has_close, move |cx| {
                    if has_close.get() {
                        let on_close = cx.data::<Tab>().on_close.clone().unwrap();
                        Button::new(cx, |cx| Svg::new(cx, ICON_X))
                            .name(Localized::new("tab-close-name"))
                            .class("close")
                            .variant(ButtonVariant::Text)
                            .navigable(false)
                            .focusable(true)
                            .on_press(move |cx| (on_close)(cx));
                    }
                });
            })
            .role(Role::Tab)
            .navigable(false)
            .focusable(false)
            .toggle_class("closeable", has_close)
            .layout_type(LayoutType::Row)
            .on_press(move |cx| {
                cx.emit(ListEvent::Select(index));
            })
    }

    pub fn new<T: ToStringLocalized + 'static>(
        cx: &mut Context,
        index: usize,
        label: impl Res<T> + Clone + 'static,
        selected: impl Res<bool> + 'static,
    ) -> Handle<Self> {
        Self::with_content(cx, index, move |cx| {
            Label::new(cx, label.clone()).hoverable(false);
        })
        .checked(selected)
    }
}

impl View for Tab {
    fn element(&self) -> Option<&'static str> {
        Some("tab")
    }

    fn accessibility(&self, _cx: &mut AccessContext, node: &mut AccessNode) {
        node.node_builder.add_action(Action::Click);
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        // Assistive technologies select a tab by clicking it.
        event.map(|window_event, _| {
            if let WindowEvent::ActionRequest(request) = window_event
                && request.action == Action::Click
                && !cx.is_disabled()
            {
                cx.emit(ListEvent::Select(self.index));
            }
        });
    }
}

impl Handle<'_, Tab> {
    /// Set the callback triggered when the close button of the tab is pressed.
    /// The tab close button is not displayed by default. Setting this callback causes the close button to be displayed.
    pub fn on_close(self, callback: impl Fn(&mut EventContext) + 'static + Send + Sync) -> Self {
        self.modify(|tab: &mut Tab| {
            tab.on_close = Some(Arc::new(callback));
            tab.has_close.set(true);
        })
    }
}

pub struct TabList {
    is_vertical: Signal<bool>,
    selected_index: Signal<Option<usize>>,
    selected_indices: Signal<Vec<usize>>,
    on_select: Option<Box<dyn Fn(&mut EventContext, usize)>>,
    on_close: Option<Box<dyn Fn(&mut EventContext, usize)>>,
}

impl TabList {
    pub fn new<S, V, T, F, H>(cx: &mut Context, list: S, item_content: F) -> Handle<Self>
    where
        S: Res<V> + 'static,
        V: Deref<Target = [T]> + Clone + 'static,
        T: PartialEq + Clone + 'static,
        F: 'static + Clone + for<'a> Fn(&'a mut Context, usize, T, Memo<bool>) -> Handle<'a, H>,
        H: View,
    {
        let is_vertical = Signal::new(false);
        let selected_index = Signal::new(Some(0));
        let selected_indices = Signal::new(vec![0usize]);

        Self { is_vertical, selected_index, selected_indices, on_select: None, on_close: None }
            .build(cx, move |cx| {
                let item_content = item_content.clone();
                let selected_indices = selected_indices;
                let list_entity = List::new_custom_items_with_selection(
                    cx,
                    list,
                    move |cx, index, item, is_selected| {
                        let is_selected_for_scroll = is_selected;
                        (item_content)(cx, index, item.get(), is_selected)
                            .bind(is_selected_for_scroll, move |handle| {
                                if is_selected_for_scroll.get() {
                                    handle.cx.emit(ScrollEvent::ScrollToView(handle.entity()));
                                }
                            })
                            .on_geo_changed(move |cx, geo| {
                                if is_selected_for_scroll.get()
                                    && geo.intersects(GeoChanged::WIDTH_CHANGED)
                                {
                                    cx.emit(ScrollEvent::ScrollToView(cx.current()));
                                }
                            })
                    },
                )
                .horizontal(is_vertical.map(|vertical| !*vertical))
                .selectable(Selectable::Single)
                .min_selected(1)
                .selection(selected_indices)
                .selection_follows_focus(true)
                .on_select(|cx, index| cx.emit(TabListEvent::SetSelected(index)))
                .role(Role::TabList)
                .show_horizontal_scrollbar(is_vertical.map(|vertical| !*vertical))
                .show_vertical_scrollbar(is_vertical.map(|vertical| *vertical))
                .entity();

                // Add to the list's own keymap, since a second keymap would replace it.
                cx.emit_to(
                    list_entity,
                    KeymapEvent::InsertAction(
                        KeyChord::new(Modifiers::empty(), Code::Delete),
                        KeymapEntry::new("Close Focused Tab", |cx| {
                            cx.emit(TabListEvent::CloseFocused)
                        }),
                    ),
                );
            })
            .toggle_class("vertical", is_vertical)
    }
}

impl Handle<'_, TabList> {
    pub fn selection<U: Into<usize> + Clone + 'static>(
        self,
        selected: impl Res<U> + 'static,
    ) -> Self {
        let selected = selected.to_signal(self.cx);
        self.bind(selected, move |handle| {
            let index = selected.get().into();
            handle.modify(|tablist: &mut TabList| {
                tablist.selected_indices.set(vec![index]);
                tablist.selected_index.set(Some(index));
            });
        })
    }

    pub fn vertical(self, vertical: impl Res<bool> + 'static) -> Self {
        let vertical = vertical.to_signal(self.cx);
        self.bind(vertical, move |handle| {
            let vertical = vertical.get();
            handle.modify(|tablist: &mut TabList| tablist.is_vertical.set(vertical));
        })
    }

    pub fn on_select(self, callback: impl Fn(&mut EventContext, usize) + 'static) -> Self {
        self.modify(|tablist: &mut TabList| tablist.on_select = Some(Box::new(callback)))
    }

    pub fn on_close(self, callback: impl Fn(&mut EventContext, usize) + 'static) -> Self {
        self.modify(|tablist: &mut TabList| tablist.on_close = Some(Box::new(callback)))
    }
}

impl View for TabList {
    fn element(&self) -> Option<&'static str> {
        Some("tablist")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|tab_list_event, meta| match tab_list_event {
            TabListEvent::SetSelected(index) => {
                self.selected_indices.set(vec![*index]);
                self.selected_index.set(Some(*index));
                if let Some(callback) = &self.on_select {
                    (callback)(cx, *index);
                }
                meta.consume();
            }

            TabListEvent::CloseFocused => {
                if let Some(index) = self.selected_index.get()
                    && let Some(callback) = &self.on_close
                {
                    (callback)(cx, index);
                }
                meta.consume();
            }

            TabListEvent::RequestClose(_) => {}

            TabListEvent::SetTabListName(_) => {}

            TabListEvent::SetTabListLabeledBy(_) => {}
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accessibility::IntoNode;
    use crate::context::WindowState;
    use crate::events::EventManager;
    use crate::systems::accessibility::initial_accessibility_system;
    use std::{cell::RefCell, rc::Rc};
    struct Fixture {
        cx: Context,
        tabview: Entity,
        tablist: Entity,
        closed: Rc<RefCell<Vec<usize>>>,
    }

    impl Fixture {
        fn new(vertical: bool) -> Self {
            let mut cx = Context::default();
            cx.add_built_in_styles();
            cx.windows.insert(Entity::root(), WindowState::default());
            let items = Signal::new(vec!["One", "Two", "Three"]);
            let closed = Rc::new(RefCell::new(Vec::new()));
            let closed_in = closed.clone();
            let mut handle = TabView::new(&mut cx, items, |_cx, _index, item| {
                TabPair::new(
                    move |cx| {
                        Label::new(cx, item).hoverable(false);
                    },
                    move |cx| {
                        Label::new(cx, "Content").hoverable(false);
                    },
                )
            })
            .on_close(move |_, index| closed_in.borrow_mut().push(index));
            if vertical {
                handle = handle.vertical();
            }
            let tabview = handle.entity();
            let mut fixture = Self { cx, tabview, tablist: Entity::null(), closed };
            fixture.frame();
            // The focusable list inside the TabList view holds the tab list role.
            fixture.tablist = fixture
                .tab(0)
                .parent_iter(&fixture.cx.tree)
                .find(|entity| fixture.cx.style.role.get(*entity) == Some(&Role::TabList))
                .unwrap();
            fixture
        }

        fn frame(&mut self) {
            vizia_reactive::Runtime::drain_pending_work();
            EventManager::new().flush_events(&mut self.cx, |_| {});
            crate::systems::style_system(&mut self.cx);
        }

        fn press(&mut self, code: Code) {
            self.cx.focused = self.tablist;
            self.cx.send_event(
                Event::new(WindowEvent::KeyDown(code, None))
                    .origin(Entity::root())
                    .propagate(Propagation::Up),
            );
            self.frame();
        }

        fn selected(&self) -> usize {
            self.cx
                .views
                .get(&self.tabview)
                .unwrap()
                .downcast_ref::<TabView>()
                .unwrap()
                .selected_index
                .get()
        }

        fn tab(&self, index: usize) -> Entity {
            self.cx
                .entity_identifiers
                .get(&format!("{}-tab-{}", self.tabview, index))
                .copied()
                .unwrap()
        }

        fn panel(&self, index: usize) -> Entity {
            self.cx
                .entity_identifiers
                .get(&format!("{}-panel-{}", self.tabview, index))
                .copied()
                .unwrap()
        }
    }

    #[test]
    fn arrow_keys_home_and_end_select_tabs_in_a_horizontal_tab_view() {
        let mut fixture = Fixture::new(false);
        assert_eq!(fixture.selected(), 0);

        fixture.press(Code::ArrowRight);
        assert_eq!(fixture.selected(), 1);
        fixture.press(Code::ArrowRight);
        assert_eq!(fixture.selected(), 2);
        fixture.press(Code::ArrowLeft);
        assert_eq!(fixture.selected(), 1);
        fixture.press(Code::End);
        assert_eq!(fixture.selected(), 2);
        fixture.press(Code::Home);
        assert_eq!(fixture.selected(), 0);
    }

    #[test]
    fn the_close_button_of_a_tab_has_a_name() {
        let mut cx = Context::default();
        cx.add_built_in_styles();
        cx.windows.insert(Entity::root(), WindowState::default());
        let items = Signal::new(vec!["One"]);
        let tabview = TabView::new(&mut cx, items, |_cx, _index, item| {
            TabPair::new(
                move |cx| {
                    Label::new(cx, item).hoverable(false);
                },
                |_| {},
            )
            .closeable(true)
        })
        .on_close(|_, _| {})
        .entity();
        for _ in 0..2 {
            vizia_reactive::Runtime::drain_pending_work();
            EventManager::new().flush_events(&mut cx, |_| {});
        }

        let button = vizia_storage::TreeIterator::subtree(&cx.tree, tabview)
            .find(|entity| cx.views.get(entity).and_then(|view| view.element()) == Some("button"))
            .expect("a close button");
        assert_eq!(cx.style.name.get(button).map(String::as_str), Some("Close"));
    }

    #[test]
    fn delete_requests_closing_the_selected_tab() {
        let mut fixture = Fixture::new(false);
        fixture.press(Code::ArrowRight);
        fixture.press(Code::Delete);
        assert_eq!(*fixture.closed.borrow(), vec![1]);
    }

    #[test]
    fn up_and_down_select_tabs_in_a_vertical_tab_view() {
        let mut fixture = Fixture::new(true);
        fixture.press(Code::ArrowDown);
        assert_eq!(fixture.selected(), 1);
        fixture.press(Code::ArrowUp);
        assert_eq!(fixture.selected(), 0);
    }

    #[test]
    fn only_the_selected_panel_is_displayed_and_exposed() {
        let mut fixture = Fixture::new(false);
        fixture.press(Code::ArrowRight);

        let style = &fixture.cx.style;
        for index in 0..3 {
            let selected = index == 1;
            assert_eq!(style.hidden.get(fixture.panel(index)), Some(&!selected), "panel {index}");
            assert_eq!(
                style.display.get(fixture.panel(index)),
                Some(if selected { &Display::Flex } else { &Display::None }),
                "panel {index}"
            );
            assert_eq!(style.selected.get(fixture.tab(index)), Some(&selected), "tab {index}");
        }
    }

    #[test]
    fn the_tab_list_reports_the_selected_tab_as_its_active_descendant() {
        let mut fixture = Fixture::new(false);
        let active = |fixture: &mut Fixture| {
            let id = fixture.tablist.accesskit_id();
            let update = initial_accessibility_system(&mut fixture.cx);
            let node = update.nodes.into_iter().find(|(node_id, _)| *node_id == id).unwrap().1;
            node.active_descendant()
        };

        assert_eq!(active(&mut fixture), Some(fixture.tab(0).accesskit_id()));
        fixture.press(Code::ArrowRight);
        assert_eq!(active(&mut fixture), Some(fixture.tab(1).accesskit_id()));
    }

    #[test]
    fn assistive_technology_can_select_a_tab() {
        let mut fixture = Fixture::new(false);
        let tab = fixture.tab(2);
        let request = accesskit::ActionRequest {
            action: Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: tab.accesskit_id(),
            data: None,
        };
        fixture.cx.send_event(Event::new(WindowEvent::ActionRequest(request)).direct(tab));
        fixture.frame();
        assert_eq!(fixture.selected(), 2);
    }
}
