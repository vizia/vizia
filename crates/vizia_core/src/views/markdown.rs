#![cfg(feature = "markdown")]

use std::cell::RefCell;

use comrak::nodes::{Ast, NodeValue};
use comrak::{Arena, Options, parse_document};

use crate::prelude::*;

/// A view which parses and displays markdown as rich text.
pub struct Markdown {}

impl Markdown {
    /// Create a new [Markdown] view.
    pub fn new<'a>(cx: &'a mut Context, document: &str) -> Handle<'a, Self> {
        Self {}
            .build(cx, |cx| {
                // The returned nodes are created in the supplied Arena, and are bound by its lifetime.
                let arena = Arena::new();

                let mut options = Options::default();
                options.extension.strikethrough = true;
                options.extension.table = true;

                // Parse the document into a root `AstNode`
                let root = parse_document(&arena, document, &options);

                for node in root.children() {
                    parse_node(cx, node, 0);
                }
            })
            .height(Auto)
    }
}

impl View for Markdown {
    fn element(&self) -> Option<&'static str> {
        Some("markdown")
    }
}

fn parse_node<'a>(
    cx: &mut Context,
    node: &'a comrak::arena_tree::Node<'a, RefCell<Ast>>,
    list_level: usize,
) {
    match &node.data.borrow().value {
        NodeValue::Paragraph => {
            Label::rich(cx, "", |cx| {
                for child in node.children() {
                    parse_node(cx, child, list_level);
                }
            })
            .role(Role::Paragraph)
            .name(plain_text(node))
            .class("p");
        }

        NodeValue::Heading(heading) => {
            Label::rich(cx, "", |cx| {
                for child in node.children() {
                    parse_node(cx, child, list_level);
                }
            })
            .role(Role::Heading)
            .level(heading.level as usize)
            .name(plain_text(node))
            .class(match heading.level {
                1 => "h1",
                2 => "h2",
                3 => "h3",
                4 => "h4",
                5 => "h5",
                6 => "h6",
                _ => "h6",
            });
        }

        NodeValue::Text(text) => {
            TextSpan::new(cx, text, |_| {}).class("span");
        }

        NodeValue::Emph => {
            TextSpan::new(cx, "", |cx| {
                for child in node.children() {
                    parse_node(cx, child, list_level);
                }
            })
            .class("emph");
        }

        NodeValue::Strong => {
            TextSpan::new(cx, "", |cx| {
                for child in node.children() {
                    parse_node(cx, child, list_level);
                }
            })
            .class("strong");
        }

        NodeValue::Strikethrough => {
            TextSpan::new(cx, "", |cx| {
                for child in node.children() {
                    parse_node(cx, child, list_level);
                }
            })
            .class("strikethrough");
        }

        NodeValue::List(_list) => {
            VStack::new(cx, |cx| {
                for child in node.children() {
                    parse_node(cx, child, list_level);
                }
            })
            .role(Role::List)
            .height(Auto)
            .left(Pixels(20.0));
        }

        NodeValue::Item(_list) => {
            HStack::new(cx, |cx| {
                Label::new(cx, "\u{2022} ").width(Auto).hidden(true);
                VStack::new(cx, |cx| {
                    for child in node.children() {
                        parse_node(cx, child, list_level + 1);
                    }
                })
                .height(Auto);
            })
            .class("li")
            .role(Role::ListItem)
            .position_in_set(position_in_parent(node))
            .size_of_set(node.parent().map_or(1, |parent| parent.children().count()))
            .alignment(Alignment::Left)
            .height(Auto);
        }

        NodeValue::Code(code) => {
            TextSpan::new(cx, &code.literal.to_owned(), |_| {}).class("code");
        }

        NodeValue::CodeBlock(code_block) => {
            let mut code = code_block.literal.to_owned();
            code.pop().unwrap();
            ScrollView::new(cx, |cx| {
                Label::new(cx, code).role(Role::Code).class("code");
            })
            .show_vertical_scrollbar(false)
            .height(Auto)
            .width(Stretch(1.0));
        }

        NodeValue::Link(link) => {
            let url = link.url.clone();
            let action_url = url.clone();
            TextSpan::new(cx, "", |cx| {
                // Assistive technologies activate the link without pressing it.
                let url = action_url.clone();
                cx.add_listener(move |_: &mut TextSpan, cx, event| {
                    event.map(|window_event, meta| {
                        if let WindowEvent::ActionRequest(request) = window_event
                            && request.action == Action::Click
                            && meta.target == cx.current()
                        {
                            open_url(&url);
                        }
                    });
                });

                for child in node.children() {
                    parse_node(cx, child, list_level);
                }
            })
            .role(Role::Link)
            .name(plain_text(node))
            .navigable(true)
            .cursor(CursorIcon::Hand)
            .pointer_events(PointerEvents::Auto)
            .on_press(move |_| open_url(&url))
            .class("link");
        }

        NodeValue::SoftBreak => {
            TextSpan::new(cx, "\n", |cx| {
                for child in node.children() {
                    parse_node(cx, child, list_level);
                }
            });
        }

        NodeValue::Table(_table) => {
            VStack::new(cx, |cx| {
                for child in node.children() {
                    parse_node(cx, child, list_level);
                }
            })
            .role(Role::Table)
            .row_count(node.children().count())
            .column_count(node.first_child().map_or(0, |row| row.children().count()))
            .class("table")
            .width(Stretch(1.0))
            .height(Auto);
        }

        NodeValue::TableRow(headers) => {
            HStack::new(cx, |cx| {
                for child in node.children() {
                    parse_node(cx, child, list_level);
                }
            })
            .class("table-row")
            .role(Role::Row)
            .row_index(position_in_parent(node) - 1)
            .toggle_class("table-headers", *headers)
            .width(Stretch(1.0))
            .height(Auto);
            Divider::horizontal(cx).hidden(true);
        }

        NodeValue::TableCell => {
            let is_header = node
                .parent()
                .is_some_and(|row| matches!(row.data.borrow().value, NodeValue::TableRow(true)));
            Label::rich(cx, "", |cx| {
                for child in node.children() {
                    parse_node(cx, child, list_level);
                }
            })
            .role(if is_header { Role::ColumnHeader } else { Role::Cell })
            .name(plain_text(node))
            .column_index(position_in_parent(node) - 1)
            .class("table-cell")
            .width(Stretch(1.0));
        }

        _ => {}
    }
}

/// The text of a node and its descendants, which is what assistive technologies read for it.
fn plain_text<'a>(node: &'a comrak::arena_tree::Node<'a, RefCell<Ast>>) -> String {
    let mut text = String::new();
    for descendant in node.descendants() {
        match &descendant.data.borrow().value {
            NodeValue::Text(literal) => text.push_str(literal),
            NodeValue::Code(code) => text.push_str(&code.literal),
            NodeValue::SoftBreak | NodeValue::LineBreak => text.push(' '),
            _ => {}
        }
    }
    text
}

/// The 1-based position of a node among its siblings.
fn position_in_parent<'a>(node: &'a comrak::arena_tree::Node<'a, RefCell<Ast>>) -> usize {
    node.preceding_siblings().count()
}

fn open_url(url: &str) {
    #[cfg(test)]
    tests::OPENED.with(|opened| opened.borrow_mut().push(url.to_string()));

    #[cfg(not(test))]
    if let Err(error) = open::that(url) {
        log::warn!("failed to open {url}: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accessibility::IntoNode;
    use crate::context::WindowState;
    use crate::events::EventManager;
    use crate::systems::accessibility::initial_accessibility_system;

    thread_local! {
        pub(super) static OPENED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    const DOCUMENT: &str = "# Title\n\nSome *emphasised* text with a [link](https://vizia.dev) in it.\n\n\
        - one\n- two\n\n```\nlet x = 1;\n```\n\n| name | id |\n|------|----|\n| Ada | 1 |\n";

    fn markdown() -> (Context, Entity) {
        let mut cx = Context::default();
        cx.add_built_in_styles();
        cx.windows.insert(Entity::root(), WindowState::default());
        let markdown = Markdown::new(&mut cx, DOCUMENT).entity();
        vizia_reactive::Runtime::drain_pending_work();
        crate::systems::style_system(&mut cx);
        (cx, markdown)
    }

    /// The accessibility nodes of the views under `root`, in tree order.
    fn nodes(cx: &mut Context, root: Entity) -> Vec<(Entity, accesskit::Node)> {
        let update = initial_accessibility_system(cx);
        vizia_storage::TreeIterator::subtree(&cx.tree, root)
            .filter_map(|entity| {
                let id = entity.accesskit_id();
                update
                    .nodes
                    .iter()
                    .find(|(node_id, _)| *node_id == id)
                    .map(|(_, n)| (entity, n.clone()))
            })
            .collect()
    }

    fn with_role(
        nodes: &[(Entity, accesskit::Node)],
        role: Role,
    ) -> Vec<&(Entity, accesskit::Node)> {
        nodes.iter().filter(|(_, node)| node.role() == role).collect()
    }

    fn label(node: &accesskit::Node) -> &str {
        node.label().unwrap_or_default()
    }

    #[test]
    fn headings_and_paragraphs_expose_their_text() {
        let (mut cx, markdown) = markdown();
        let nodes = nodes(&mut cx, markdown);

        let headings = with_role(&nodes, Role::Heading);
        assert_eq!(headings.len(), 1);
        assert_eq!((label(&headings[0].1), headings[0].1.level()), ("Title", Some(1)));

        let paragraphs = with_role(&nodes, Role::Paragraph);
        assert_eq!(label(&paragraphs[0].1), "Some emphasised text with a link in it.");
    }

    #[test]
    fn lists_report_their_items_without_the_bullets() {
        let (mut cx, markdown) = markdown();
        let nodes = nodes(&mut cx, markdown);

        assert_eq!(with_role(&nodes, Role::List).len(), 1);
        let items: Vec<_> = with_role(&nodes, Role::ListItem)
            .iter()
            .map(|(_, node)| (node.position_in_set(), node.size_of_set()))
            .collect();
        assert_eq!(items, vec![(Some(1), Some(2)), (Some(2), Some(2))]);
        assert!(
            nodes.iter().any(|(_, node)| node.is_hidden() && node.value() == Some("\u{2022} "))
        );
    }

    #[test]
    fn code_blocks_expose_their_code() {
        let (mut cx, markdown) = markdown();
        let nodes = nodes(&mut cx, markdown);

        let code = with_role(&nodes, Role::Code);
        assert_eq!(code.len(), 1);
        assert_eq!(label(&code[0].1), "let x = 1;");
    }

    #[test]
    fn tables_report_their_rows_columns_and_cells() {
        let (mut cx, markdown) = markdown();
        let nodes = nodes(&mut cx, markdown);

        let table = with_role(&nodes, Role::Table);
        assert_eq!((table[0].1.row_count(), table[0].1.column_count()), (Some(2), Some(2)));
        let rows: Vec<_> =
            with_role(&nodes, Role::Row).iter().map(|(_, n)| n.row_index()).collect();
        assert_eq!(rows, vec![Some(0), Some(1)]);
        let cells = |role| {
            with_role(&nodes, role)
                .iter()
                .map(|(_, node)| (label(node).to_string(), node.column_index()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            cells(Role::ColumnHeader),
            vec![("name".to_string(), Some(0)), ("id".to_string(), Some(1))]
        );
        assert_eq!(
            cells(Role::Cell),
            vec![("Ada".to_string(), Some(0)), ("1".to_string(), Some(1))]
        );
        assert!(with_role(&nodes, Role::Splitter).iter().all(|(_, node)| node.is_hidden()));
    }

    /// Presses and releases `code` with the focus where it is.
    fn press(cx: &mut Context, code: Code) {
        for event in [WindowEvent::KeyDown(code, None), WindowEvent::KeyUp(code, None)] {
            cx.send_event(Event::new(event).origin(Entity::root()).propagate(Propagation::Up));
            EventManager::new().flush_events(cx, |_| {});
        }
        crate::systems::style_system(cx);
    }

    fn link(cx: &Context, markdown: Entity) -> Entity {
        vizia_storage::TreeIterator::subtree(&cx.tree, markdown)
            .find(|entity| cx.style.role.get(*entity) == Some(&Role::Link))
            .unwrap()
    }

    #[test]
    fn tab_focuses_a_link_and_enter_opens_it() {
        let (mut cx, markdown) = markdown();
        let link = link(&cx, markdown);
        press(&mut cx, Code::Tab);
        assert_eq!(cx.focused, link);
        assert!(
            cx.style
                .pseudo_classes
                .get(link)
                .is_some_and(|classes| classes.contains(PseudoClassFlags::FOCUS_VISIBLE))
        );
        assert!(cx.style.background_color.get(link).is_some(), "the focused link is highlighted");

        OPENED.with(|opened| opened.borrow_mut().clear());
        press(&mut cx, Code::Enter);
        assert_eq!(OPENED.with(|opened| opened.borrow().clone()), vec!["https://vizia.dev"]);
    }

    #[test]
    fn shift_tab_reaches_a_link_from_the_end_of_the_document() {
        let (mut cx, markdown) = markdown();
        let link = link(&cx, markdown);

        cx.modifiers = Modifiers::SHIFT;
        press(&mut cx, Code::Tab);
        assert_eq!(cx.focused, link);
    }

    #[test]
    fn assistive_technology_can_activate_a_link() {
        let (mut cx, markdown) = markdown();
        let nodes = nodes(&mut cx, markdown);
        let links = with_role(&nodes, Role::Link);
        assert_eq!(links.len(), 1);
        let (link, node) = links[0];
        assert_eq!(label(node), "link");
        assert!(node.supports_action(accesskit::Action::Click));

        OPENED.with(|opened| opened.borrow_mut().clear());
        let request = accesskit::ActionRequest {
            action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: link.accesskit_id(),
            data: None,
        };
        cx.send_event(Event::new(WindowEvent::ActionRequest(request)).direct(*link));
        EventManager::new().flush_events(&mut cx, |_| {});

        assert_eq!(OPENED.with(|opened| opened.borrow().clone()), vec!["https://vizia.dev"]);
    }
}
