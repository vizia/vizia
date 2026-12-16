use crate::context::TreeProps;
use crate::{icons::ICON_CHEVRON_DOWN, prelude::*};

/// Events that can be triggered by the collapsible view.
pub enum CollapsibleEvent {
    ToggleOpen,
}

/// A collapsible view that can be opened or closed to hide content.
///
/// # Example
/// ```no_run
/// # use vizia_core::prelude::*;
/// # let cx = &mut Context::default();
/// Collapsible::new(
///     cx,
///     |cx| {
///         Label::new(cx, "Click me to collapse the content").hoverable(false);
///     },
///     |cx| {
///         Label::new(cx, "Line 1\nLine 2\nLine 3\nLine 4\nLine 5").hoverable(false);
///     },
/// )
/// .width(Pixels(300.0));
/// ```
pub struct Collapsible {
    is_open: Signal<bool>,
    on_toggle: Option<Box<dyn Fn(&mut EventContext, bool)>>,
}

impl Collapsible {
    /// Create a new collapsible view with a header and content.
    pub fn new(
        cx: &mut Context,
        header: impl Fn(&mut Context),
        content: impl Fn(&mut Context),
    ) -> Handle<Self> {
        let is_open = Signal::new(false);

        Self { is_open, on_toggle: None }
            .build(cx, |cx| {
                let entity = cx.current();

                // Assistive technologies can expand and collapse the header without pressing it.
                cx.add_listener(|collapsible: &mut Self, cx, event| {
                    event.map(|window_event, meta| {
                        if let WindowEvent::ActionRequest(request) = window_event
                            && meta.target == cx.first_child()
                        {
                            let is_open = collapsible.is_open.get();
                            match request.action {
                                Action::Expand if !is_open => cx.emit(CollapsibleEvent::ToggleOpen),
                                Action::Collapse if is_open => {
                                    cx.emit(CollapsibleEvent::ToggleOpen)
                                }
                                _ => {}
                            }
                        }
                    });
                });

                // Header
                HStack::new(cx, |cx| {
                    header(cx);
                    Svg::new(cx, ICON_CHEVRON_DOWN)
                        .class("expand-icon")
                        .on_press(|cx| cx.emit(CollapsibleEvent::ToggleOpen));
                })
                .navigable(true)
                .role(Role::Button)
                .expanded(is_open)
                .class("header")
                .id(format!("{}-header", entity))
                .controls(format!("{}", entity))
                .on_press(|cx| cx.emit(CollapsibleEvent::ToggleOpen));

                // Content. The theme hides it with `display: none` while collapsed, so it is skipped by
                // layout and keyboard navigation, and it is hidden from assistive technologies.
                VStack::new(cx, |cx| {
                    content(cx);
                })
                .id(format!("{}", entity))
                .class("content")
                .role(Role::Group)
                .labeled_by(format!("{}-header", entity))
                .hidden(is_open.map(|open| !*open));
            })
            .toggle_class("open", is_open)
    }
}

impl View for Collapsible {
    fn element(&self) -> Option<&'static str> {
        Some("collapsible")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|collapsible_event, _| match collapsible_event {
            CollapsibleEvent::ToggleOpen => {
                if self.is_open.get() {
                    if let Some(header) = cx.tree.get_first_child(cx.current()) {
                        if let Some(content) = cx.tree.get_next_sibling(header)
                            && cx.focused().is_descendant_of(cx.tree, content)
                        {
                            cx.with_current(header, |cx| cx.focus());
                        }
                    }
                }
                self.is_open.set(!self.is_open.get());

                if let Some(callback) = &self.on_toggle {
                    (callback)(cx, self.is_open.get());
                }
            }
        });
    }
}

impl Handle<'_, Collapsible> {
    /// Set the open state of the collapsible view.
    pub fn open(self, open: impl Res<bool> + 'static) -> Self {
        let open = open.to_signal(self.cx);
        self.bind(open, move |handle| {
            let open = open.get();
            handle.modify(|collapsible| {
                collapsible.is_open.set_if_changed(open);
            });
        })
    }

    /// Set the callback which is triggered when the open state changes.
    pub fn on_toggle(self, callback: impl Fn(&mut EventContext, bool) + 'static) -> Self {
        self.modify(|collapsible| collapsible.on_toggle = Some(Box::new(callback)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accessibility::IntoNode;
    use crate::context::WindowState;
    use crate::events::EventManager;
    use crate::systems::accessibility::initial_accessibility_system;

    struct Fixture {
        cx: Context,
        header: Entity,
        content: Entity,
        button: Entity,
    }

    impl Fixture {
        fn new() -> Self {
            let mut cx = Context::default();
            cx.add_built_in_styles();
            cx.windows.insert(Entity::root(), WindowState::default());
            let mut button = Entity::null();
            let collapsible = Collapsible::new(
                &mut cx,
                |cx| {
                    Label::new(cx, "Header");
                },
                |cx| {
                    Button::new(cx, |cx| Label::new(cx, "Inside"));
                },
            )
            .entity();
            let header = cx.tree.get_first_child(collapsible).unwrap();
            let content = cx.entity_identifiers.get(&format!("{}", collapsible)).copied().unwrap();
            if let Some(first) = cx.tree.get_first_child(content) {
                button = first;
            }
            let mut fixture = Self { cx, header, content, button };
            fixture.flush();
            crate::systems::style_system(&mut fixture.cx);
            fixture
        }

        fn flush(&mut self) {
            EventManager::new().flush_events(&mut self.cx, |_| {});
        }

        fn press(&mut self, code: Code) {
            self.cx.focused = self.header;
            for event in [WindowEvent::KeyDown(code, None), WindowEvent::KeyUp(code, None)] {
                self.cx.send_event(
                    Event::new(event).origin(Entity::root()).propagate(Propagation::Up),
                );
                self.flush();
            }
            crate::systems::style_system(&mut self.cx);
        }

        fn request(&mut self, action: Action) {
            let request = accesskit::ActionRequest {
                action,
                target_tree: accesskit::TreeId::ROOT,
                target_node: self.header.accesskit_id(),
                data: None,
            };
            self.cx.send_event(Event::new(WindowEvent::ActionRequest(request)).direct(self.header));
            self.flush();
        }

        fn is_open(&self) -> bool {
            self.cx.style.expanded.get(self.header).copied().unwrap_or_default()
        }
    }

    #[test]
    fn enter_and_space_toggle_the_focused_header() {
        let mut fixture = Fixture::new();
        assert!(!fixture.is_open());

        fixture.press(Code::Enter);
        assert!(fixture.is_open());
        fixture.press(Code::Space);
        assert!(!fixture.is_open());
    }

    #[test]
    fn opening_animates_the_max_height_towards_the_measured_content_height() {
        let mut fixture = Fixture::new();
        fixture.press(Code::Enter);

        crate::systems::animation_system(&mut fixture.cx);
        std::thread::sleep(std::time::Duration::from_millis(60));
        crate::systems::animation_system(&mut fixture.cx);

        // Still animating from zero, not jumped straight to its final auto height.
        match fixture.cx.style.max_height.get(fixture.content) {
            Some(Units::Pixels(height)) => assert!(*height > 0.0, "the target was measured"),
            other => panic!("expected an animated pixel height, got {other:?}"),
        }
    }

    #[test]
    fn closing_keeps_the_content_displayed_until_the_transition_ends() {
        let mut fixture = Fixture::new();
        fixture.press(Code::Enter);
        crate::systems::animation_system(&mut fixture.cx);
        fixture.press(Code::Enter);
        crate::systems::animation_system(&mut fixture.cx);
        std::thread::sleep(std::time::Duration::from_millis(60));
        crate::systems::animation_system(&mut fixture.cx);

        assert!(!fixture.is_open());
        assert_eq!(fixture.cx.style.display.get(fixture.content), Some(&Display::Flex));
    }

    #[test]
    fn content_is_skipped_by_navigation_and_hidden_from_assistive_technology_while_collapsed() {
        let mut fixture = Fixture::new();
        let style = &fixture.cx.style;
        assert_eq!(style.display.get(fixture.content), Some(&Display::None));
        assert_eq!(style.hidden.get(fixture.content), Some(&true));
        assert_eq!(style.role.get(fixture.content), Some(&Role::Group));

        // Tab from the header does not reach the button inside the collapsed content.
        fixture.press(Code::Tab);
        assert_ne!(fixture.cx.focused, fixture.button);

        fixture.press(Code::Enter);
        assert_eq!(fixture.cx.style.hidden.get(fixture.content), Some(&false));
    }

    #[test]
    fn the_header_advertises_the_matching_expand_action() {
        let mut fixture = Fixture::new();
        let node = |fixture: &mut Fixture| {
            let id = fixture.header.accesskit_id();
            let update = initial_accessibility_system(&mut fixture.cx);
            update.nodes.into_iter().find(|(node_id, _)| *node_id == id).unwrap().1
        };

        let closed = node(&mut fixture);
        assert!(closed.supports_action(Action::Expand));
        assert!(!closed.supports_action(Action::Collapse));

        fixture.press(Code::Enter);
        let open = node(&mut fixture);
        assert!(open.supports_action(Action::Collapse));
        assert!(!open.supports_action(Action::Expand));
    }

    #[test]
    fn expand_and_collapse_requests_open_and_close_the_content() {
        let mut fixture = Fixture::new();
        fixture.request(Action::Collapse);
        assert!(!fixture.is_open());

        fixture.request(Action::Expand);
        assert!(fixture.is_open());
        fixture.request(Action::Expand);
        assert!(fixture.is_open());

        fixture.request(Action::Collapse);
        assert!(!fixture.is_open());
    }
}
