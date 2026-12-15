#![cfg(feature = "markdown")]

use std::cell::RefCell;

use comrak::nodes::{Ast, ListDelimType, ListType, NodeList, NodeTaskItem, NodeValue};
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
                options.extension.tasklist = true;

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
            render_paragraph(cx, node, list_level);
        }

        NodeValue::BlockQuote => {
            VStack::new(cx, |cx| {
                for child in node.children() {
                    parse_node(cx, child, list_level);
                }
            })
            .class("blockquote")
            .height(Auto)
            .width(Stretch(1.0));
        }

        NodeValue::ThematicBreak => {
            Divider::horizontal(cx);
        }

        NodeValue::Heading(heading) => {
            Label::rich(cx, "", |cx| {
                for child in node.children() {
                    parse_node(cx, child, list_level);
                }
            })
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

        NodeValue::List(list) => {
            let list = *list;
            VStack::new(cx, |cx| {
                for (index, child) in node.children().enumerate() {
                    match &child.data.borrow().value {
                        NodeValue::Item(_) => {
                            render_list_item(cx, child, list_level, list_marker(list, index));
                        }
                        NodeValue::TaskItem(task) => {
                            let marker = if list.list_type == ListType::Ordered {
                                list_marker(list, index)
                            } else {
                                String::new()
                            };
                            render_task_item(cx, child, list_level, *task, marker);
                        }
                        _ => parse_node(cx, child, list_level),
                    }
                }
            })
            .height(Auto)
            .left(Pixels(20.0));
        }

        NodeValue::Item(_list) => {
            render_list_item(cx, node, list_level, "\u{2022} ".to_string());
        }

        NodeValue::TaskItem(task) => {
            render_task_item(cx, node, list_level, *task, String::new());
        }

        NodeValue::Code(code) => {
            TextSpan::new(cx, &code.literal.to_owned(), |_| {}).class("code");
        }

        NodeValue::Image(link) => {
            Image::new(cx, link.url.clone())
                .width(Pixels(240.0))
                .height(Pixels(180.0))
                .background_size(vec![BackgroundSize::Contain])
                .name(image_alt_text(node));
        }

        NodeValue::CodeBlock(code_block) => {
            let mut code = code_block.literal.to_owned();
            code.pop().unwrap();
            ScrollView::new(cx, |cx| {
                Label::new(cx, code).class("code");
            })
            .show_vertical_scrollbar(false)
            .height(Auto)
            .width(Stretch(1.0));
        }

        NodeValue::Link(link) => {
            let url = link.url.clone();
            TextSpan::new(cx, "", |cx| {
                for child in node.children() {
                    parse_node(cx, child, list_level);
                }
            })
            .cursor(CursorIcon::Hand)
            .pointer_events(PointerEvents::Auto)
            .on_press(move |_| {
                open::that(url.as_str()).unwrap();
            })
            .class("link");
        }

        NodeValue::SoftBreak => {
            TextSpan::new(cx, " ", |_| {});
        }

        NodeValue::LineBreak => {
            TextSpan::new(cx, "\n", |_| {});
        }

        NodeValue::Table(_table) => {
            VStack::new(cx, |cx| {
                for child in node.children() {
                    parse_node(cx, child, list_level);
                }
            })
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
            .toggle_class("table-headers", *headers)
            .width(Stretch(1.0))
            .height(Auto);
            Divider::horizontal(cx);
        }

        NodeValue::TableCell => {
            Label::rich(cx, "", |cx| {
                for child in node.children() {
                    parse_node(cx, child, list_level);
                }
            })
            .class("table-cell")
            .width(Stretch(1.0));
        }

        _ => {}
    }
}

fn render_paragraph<'a>(
    cx: &mut Context,
    node: &'a comrak::arena_tree::Node<'a, RefCell<Ast>>,
    list_level: usize,
) {
    let children = node.children().collect::<Vec<_>>();
    if !children.iter().any(|child| matches!(&child.data.borrow().value, NodeValue::Image(_))) {
        render_inline_label(cx, &children, list_level);
        return;
    }

    VStack::new(cx, |cx| {
        let mut inline_nodes = Vec::new();
        for child in children {
            if matches!(&child.data.borrow().value, NodeValue::Image(_)) {
                if !inline_nodes.is_empty() {
                    render_inline_label(cx, &inline_nodes, list_level);
                    inline_nodes.clear();
                }
                parse_node(cx, child, list_level);
            } else {
                inline_nodes.push(child);
            }
        }
        if !inline_nodes.is_empty() {
            render_inline_label(cx, &inline_nodes, list_level);
        }
    })
    .height(Auto);
}

fn render_inline_label<'a>(
    cx: &mut Context,
    nodes: &[&'a comrak::arena_tree::Node<'a, RefCell<Ast>>],
    list_level: usize,
) {
    Label::rich(cx, "", |cx| {
        for child in nodes {
            parse_node(cx, child, list_level);
        }
    })
    .class("p");
}

fn image_alt_text<'a>(node: &'a comrak::arena_tree::Node<'a, RefCell<Ast>>) -> String {
    let mut text = String::new();
    for child in node.children() {
        append_inline_text(child, &mut text);
    }
    text
}

fn append_inline_text<'a>(
    node: &'a comrak::arena_tree::Node<'a, RefCell<Ast>>,
    output: &mut String,
) {
    match &node.data.borrow().value {
        NodeValue::Text(text) => output.push_str(text),
        NodeValue::Code(code) => output.push_str(&code.literal),
        NodeValue::SoftBreak | NodeValue::LineBreak => output.push(' '),
        _ => {
            for child in node.children() {
                append_inline_text(child, output);
            }
        }
    }
}

fn list_marker(list: NodeList, item_index: usize) -> String {
    match list.list_type {
        ListType::Bullet => "\u{2022} ".to_string(),
        ListType::Ordered => {
            let delimiter = match list.delimiter {
                ListDelimType::Period => '.',
                ListDelimType::Paren => ')',
            };
            format!("{}{delimiter} ", list.start + item_index)
        }
    }
}

fn render_list_item<'a>(
    cx: &mut Context,
    node: &'a comrak::arena_tree::Node<'a, RefCell<Ast>>,
    list_level: usize,
    marker: String,
) {
    HStack::new(cx, |cx| {
        Label::new(cx, marker).width(Auto);
        VStack::new(cx, |cx| {
            for child in node.children() {
                parse_node(cx, child, list_level + 1);
            }
        })
        .height(Auto);
    })
    .class("li")
    .alignment(Alignment::TopLeft)
    .height(Auto);
}

fn render_task_item<'a>(
    cx: &mut Context,
    node: &'a comrak::arena_tree::Node<'a, RefCell<Ast>>,
    list_level: usize,
    task: NodeTaskItem,
    marker: String,
) {
    let checked = task.symbol.is_some();
    let checked_state = Signal::new(checked);

    HStack::new(cx, |cx| {
        if !marker.is_empty() {
            Label::new(cx, marker).width(Auto);
        }
        Checkbox::new(cx, checked_state)
            .on_toggle(move |_| checked_state.set(!checked_state.get()));
        VStack::new(cx, |cx| {
            for child in node.children() {
                parse_node(cx, child, list_level + 1);
            }
        })
        .height(Auto);
    })
    .class("li")
    .alignment(Alignment::TopLeft)
    .height(Auto);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_list_markers_preserve_start_and_delimiter() {
        let period_list = NodeList {
            list_type: ListType::Ordered,
            start: 3,
            delimiter: ListDelimType::Period,
            ..Default::default()
        };
        let paren_list = NodeList { delimiter: ListDelimType::Paren, ..period_list };

        assert_eq!(list_marker(period_list, 0), "3. ");
        assert_eq!(list_marker(period_list, 1), "4. ");
        assert_eq!(list_marker(paren_list, 0), "3) ");
    }

    #[test]
    fn image_alt_text_includes_nested_inline_text() {
        let arena = Arena::new();
        let root = parse_document(&arena, "![a **bold** image](image.png)", &Options::default());
        let paragraph = root.children().next().expect("paragraph node");
        let image = paragraph.children().next().expect("image node");

        assert_eq!(image_alt_text(image), "a bold image");
    }
}
