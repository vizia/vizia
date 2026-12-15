#![cfg(feature = "markdown")]

use std::cell::RefCell;
use std::sync::LazyLock;

use comrak::nodes::{
    Ast, ListDelimType, ListType, NodeList, NodeTaskItem, NodeValue, TableAlignment,
};
use comrak::{Arena, Options, parse_document};
use syntect::easy::HighlightLines;
use syntect::highlighting::{Theme, ThemeSet};
use syntect::parsing::SyntaxSet;
use syntect::util::LinesWithEndings;

use crate::prelude::*;

static SYNTAX_SET: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
static THEME_SET: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);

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
                options.extension.autolink = true;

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
            render_inline_content(cx, node, list_level, "p", None);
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
            VStack::new(cx, |cx| {
                Divider::horizontal(cx);
            })
            .class("thematic-break")
            .width(Stretch(1.0))
            .height(Auto);
        }

        NodeValue::Heading(heading) => {
            let class = match heading.level {
                1 => "h1",
                2 => "h2",
                3 => "h3",
                4 => "h4",
                5 => "h5",
                6 => "h6",
                _ => "h6",
            };
            render_inline_content(cx, node, list_level, class, None);
        }

        NodeValue::Text(text) => {
            TextSpan::new(cx, text, |_| {}).class("span");
        }

        NodeValue::Emph | NodeValue::Strong | NodeValue::Strikethrough | NodeValue::Link(_) => {
            render_inline_wrapper(cx, node, |cx| {
                for child in node.children() {
                    parse_node(cx, child, list_level);
                }
            });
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
            Image::new(cx, link.url.clone()).name(image_alt_text(node));
        }

        NodeValue::CodeBlock(code_block) => {
            let code = highlight_code(&code_block.info, &code_block.literal);
            let accessible_code = code_block.literal.clone();
            ScrollView::new(cx, move |cx| {
                Label::rich(cx, "", |cx| {
                    for (text, color) in &code {
                        TextSpan::new(cx, text, |_| {}).color(*color);
                    }
                })
                .class("code")
                .background_color(syntax_color(
                    code_theme().settings.background.expect("code theme has a background"),
                ))
                .name(accessible_code.clone());
            })
            .show_vertical_scrollbar(false)
            .height(Auto)
            .width(Stretch(1.0));
        }

        NodeValue::SoftBreak => {
            TextSpan::new(cx, " ", |_| {});
        }

        NodeValue::LineBreak => {
            TextSpan::new(cx, "\n", |_| {});
        }

        NodeValue::Table(table) => {
            let alignments = table.alignments.clone();
            VStack::new(cx, move |cx| {
                for child in node.children() {
                    match &child.data.borrow().value {
                        NodeValue::TableRow(headers) => {
                            render_table_row(cx, child, list_level, &alignments, *headers);
                        }
                        _ => parse_node(cx, child, list_level),
                    }
                }
            })
            .class("table")
            .width(Stretch(1.0))
            .height(Auto);
        }

        NodeValue::TableRow(headers) => render_table_row(cx, node, list_level, &[], *headers),

        NodeValue::TableCell => render_table_cell(cx, node, list_level, TableAlignment::None),

        _ => {}
    }
}

fn render_table_row<'a>(
    cx: &mut Context,
    node: &'a comrak::arena_tree::Node<'a, RefCell<Ast>>,
    list_level: usize,
    alignments: &[TableAlignment],
    headers: bool,
) {
    HStack::new(cx, |cx| {
        for (index, child) in node.children().enumerate() {
            render_table_cell(
                cx,
                child,
                list_level,
                alignments.get(index).copied().unwrap_or(TableAlignment::None),
            );
        }
    })
    .class("table-row")
    .toggle_class("table-headers", headers)
    .width(Stretch(1.0))
    .height(Auto);
    Divider::horizontal(cx);
}

fn render_table_cell<'a>(
    cx: &mut Context,
    node: &'a comrak::arena_tree::Node<'a, RefCell<Ast>>,
    list_level: usize,
    alignment: TableAlignment,
) {
    render_inline_content(cx, node, list_level, "table-cell", Some(text_alignment(alignment)));
}

fn text_alignment(alignment: TableAlignment) -> TextAlign {
    match alignment {
        TableAlignment::Left | TableAlignment::None => TextAlign::Left,
        TableAlignment::Center => TextAlign::Center,
        TableAlignment::Right => TextAlign::Right,
    }
}

fn code_theme() -> &'static Theme {
    &THEME_SET.themes["base16-ocean.dark"]
}

fn syntax_color(color: syntect::highlighting::Color) -> Color {
    Color::rgba(color.r, color.g, color.b, color.a)
}

fn highlight_code(language: &str, code: &str) -> Vec<(String, Color)> {
    let token = language.split_whitespace().next().unwrap_or_default();
    let syntax = SYNTAX_SET
        .find_syntax_by_token(token)
        .unwrap_or_else(|| SYNTAX_SET.find_syntax_plain_text());
    let theme = code_theme();
    let mut highlighter = HighlightLines::new(syntax, theme);
    let mut spans: Vec<(String, Color)> = Vec::new();

    for line in LinesWithEndings::from(code) {
        match highlighter.highlight_line(line, &SYNTAX_SET) {
            Ok(ranges) => {
                for (style, text) in ranges {
                    let color = syntax_color(style.foreground);
                    if let Some((previous_text, previous_color)) = spans.last_mut() {
                        if *previous_color == color {
                            previous_text.push_str(text);
                            continue;
                        }
                    }
                    spans.push((text.to_owned(), color));
                }
            }
            Err(error) => {
                log::warn!("Failed to highlight Markdown code block: {error}");
                return vec![(
                    code.to_owned(),
                    syntax_color(theme.settings.foreground.expect("code theme has a foreground")),
                )];
            }
        }
    }

    spans
}

type MarkdownNode<'a> = comrak::arena_tree::Node<'a, RefCell<Ast>>;

struct InlinePart<'a> {
    node: &'a MarkdownNode<'a>,
    wrappers: Vec<&'a MarkdownNode<'a>>,
}

fn contains_image<'a>(node: &'a MarkdownNode<'a>) -> bool {
    matches!(node.data.borrow().value, NodeValue::Image(_)) || node.children().any(contains_image)
}

fn collect_inline_parts<'a>(
    node: &'a MarkdownNode<'a>,
    wrappers: &mut Vec<&'a MarkdownNode<'a>>,
    parts: &mut Vec<InlinePart<'a>>,
) {
    if matches!(node.data.borrow().value, NodeValue::Image(_)) || !contains_image(node) {
        parts.push(InlinePart { node, wrappers: wrappers.clone() });
    } else {
        wrappers.push(node);
        for child in node.children() {
            collect_inline_parts(child, wrappers, parts);
        }
        wrappers.pop();
    }
}

fn render_inline_wrapper<'a>(
    cx: &mut Context,
    node: &'a MarkdownNode<'a>,
    children: impl Fn(&mut Context),
) {
    match &node.data.borrow().value {
        NodeValue::Emph => {
            TextSpan::new(cx, "", children).class("emph");
        }
        NodeValue::Strong => {
            TextSpan::new(cx, "", children).class("strong");
        }
        NodeValue::Strikethrough => {
            TextSpan::new(cx, "", children).class("strikethrough");
        }
        NodeValue::Link(link) => {
            let url = link.url.clone();
            TextSpan::new(cx, "", children)
                .cursor(CursorIcon::Hand)
                .pointer_events(PointerEvents::Auto)
                .on_press(move |_| {
                    open::that(url.as_str()).unwrap();
                })
                .class("link");
        }
        _ => children(cx),
    }
}

fn render_inline_content<'a>(
    cx: &mut Context,
    node: &'a MarkdownNode<'a>,
    list_level: usize,
    class: &'static str,
    alignment: Option<TextAlign>,
) {
    let children = node.children().collect::<Vec<_>>();
    if !children.iter().any(|child| contains_image(child)) {
        let parts = children
            .into_iter()
            .map(|node| InlinePart { node, wrappers: Vec::new() })
            .collect::<Vec<_>>();
        render_inline_label(cx, &parts, list_level, class, alignment);
        return;
    }

    let mut parts = Vec::new();
    for child in children {
        collect_inline_parts(child, &mut Vec::new(), &mut parts);
    }

    VStack::new(cx, |cx| {
        let mut text_parts = Vec::new();
        for part in &parts {
            if let NodeValue::Image(image) = &part.node.data.borrow().value {
                if !text_parts.is_empty() {
                    render_inline_label(cx, &text_parts, list_level, class, alignment);
                    text_parts.clear();
                }
                let link = part.wrappers.iter().rev().find_map(|wrapper| {
                    match &wrapper.data.borrow().value {
                        NodeValue::Link(link) => Some(link.url.clone()),
                        _ => None,
                    }
                });
                let image_view = Image::new(cx, image.url.clone()).name(image_alt_text(part.node));
                if let Some(url) = link {
                    image_view
                        .role(Role::Link)
                        .navigable(true)
                        .cursor(CursorIcon::Hand)
                        .pointer_events(PointerEvents::Auto)
                        .on_press(move |_| {
                            open::that(url.as_str()).unwrap();
                        });
                }
            } else {
                text_parts.push(InlinePart { node: part.node, wrappers: part.wrappers.clone() });
            }
        }
        if !text_parts.is_empty() {
            render_inline_label(cx, &text_parts, list_level, class, alignment);
        }
    })
    .width(Stretch(1.0))
    .height(Auto);
}

fn render_inline_label<'a>(
    cx: &mut Context,
    parts: &[InlinePart<'a>],
    list_level: usize,
    class: &'static str,
    alignment: Option<TextAlign>,
) {
    let label = Label::rich(cx, "", |cx| {
        for part in parts {
            render_wrapped_inline(cx, part.node, &part.wrappers, list_level);
        }
    })
    .class(class);
    if let Some(alignment) = alignment {
        label.width(Stretch(1.0)).text_align(alignment);
    }
}

fn render_wrapped_inline<'a>(
    cx: &mut Context,
    node: &'a MarkdownNode<'a>,
    wrappers: &[&'a MarkdownNode<'a>],
    list_level: usize,
) {
    if let Some((wrapper, rest)) = wrappers.split_first() {
        render_inline_wrapper(cx, wrapper, |cx| render_wrapped_inline(cx, node, rest, list_level));
    } else {
        parse_node(cx, node, list_level);
    }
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
    let mut name = String::new();
    if let Some(paragraph) =
        node.children().find(|child| matches!(child.data.borrow().value, NodeValue::Paragraph))
    {
        append_inline_text(paragraph, &mut name);
    }

    HStack::new(cx, |cx| {
        if !marker.is_empty() {
            Label::new(cx, marker).width(Auto);
        }
        Checkbox::new(cx, checked_state)
            .name(name)
            .on_toggle(move |_| checked_state.set(!checked_state.get()));
        VStack::new(cx, |cx| {
            for child in node.children() {
                parse_node(cx, child, list_level + 1);
            }
        })
        .height(Auto);
    })
    .class("li")
    .class("task-li")
    .alignment(Alignment::TopLeft)
    .height(Auto);
}

#[cfg(test)]
mod tests {
    use super::*;
    use vizia_storage::TreeIterator;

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
    fn task_checkboxes_are_named_from_their_own_first_paragraph() {
        let mut cx = Context::default();
        let markdown = Markdown::new(
            &mut cx,
            "- [x] A **bold** task with `code`\n  - [ ] Nested task\n- [ ] See ![image alt](image.png)\n",
        )
        .entity();
        let names = TreeIterator::subtree(&cx.tree, markdown)
            .filter(|entity| cx.style.role.get(*entity) == Some(&Role::CheckBox))
            .map(|entity| cx.style.name.get(entity).expect("checkbox name").clone())
            .collect::<Vec<_>>();

        assert_eq!(names, ["A bold task with code", "Nested task", "See image alt"]);
    }

    #[test]
    fn image_alt_text_includes_nested_inline_text() {
        let arena = Arena::new();
        let root = parse_document(&arena, "![a **bold** image](image.png)", &Options::default());
        let paragraph = root.children().next().expect("paragraph node");
        let image = paragraph.children().next().expect("image node");

        assert_eq!(image_alt_text(image), "a bold image");
    }

    #[test]
    fn formatted_images_are_laid_out_and_linked_images_are_interactive() {
        for document in [
            "before *emphasis ![alt](image.png) after* end",
            "# before *emphasis ![alt](image.png) after* end",
            "| heading |\n| --- |\n| before *emphasis ![alt](image.png) after* end |",
            "before [![alt](image.png)](https://example.com) end",
        ] {
            let mut cx = Context::default();
            let markdown = Markdown::new(&mut cx, document).entity();
            let entities = TreeIterator::subtree(&cx.tree, markdown).collect::<Vec<_>>();
            let image = *entities
                .iter()
                .find(|entity| cx.style.name.get(**entity).is_some_and(|name| name == "alt"))
                .expect("image with alt text");
            let parent = cx.tree.get_parent(image).expect("image parent");
            assert_ne!(cx.style.text_span.get(parent), Some(&true), "{document}");

            let before = entities
                .iter()
                .position(|entity| {
                    cx.style.text.get(*entity).is_some_and(|text| text.contains("before"))
                })
                .expect("text before image");
            let after = entities
                .iter()
                .position(|entity| {
                    cx.style.text.get(*entity).is_some_and(|text| text.contains("end"))
                })
                .expect("text after image");
            let image_index = entities.iter().position(|entity| *entity == image).unwrap();
            assert!(before < image_index && image_index < after, "{document}");

            if document.contains("https://example.com") {
                assert_eq!(cx.style.role.get(image), Some(&Role::Link));
                assert!(cx.models.get(&image).is_some_and(|models| {
                    models.contains_key(&std::any::TypeId::of::<crate::modifiers::ActionsModel>())
                }));
            }
        }
    }

    #[test]
    fn code_highlighting_preserves_text_and_styles_language_tokens() {
        let code = "fn main() {\n    println!(\"hello\");\n}\n";
        let spans = highlight_code("rust", code);
        let rendered = spans.iter().map(|(text, _)| text.as_str()).collect::<String>();

        assert_eq!(rendered, code);
        assert!(spans.len() > 1);
    }

    #[test]
    fn code_block_exposes_its_text_to_accessibility() {
        let mut cx = Context::default();
        let markdown = Markdown::new(&mut cx, "```rust\nfn main() {}\n```\n").entity();
        let names = TreeIterator::subtree(&cx.tree, markdown)
            .filter_map(|entity| cx.style.name.get(entity))
            .collect::<Vec<_>>();

        assert!(names.iter().any(|name| name.as_str() == "fn main() {}\n"));
    }

    #[test]
    fn code_block_uses_highlighting_theme_background() {
        let mut cx = Context::default();
        let markdown = Markdown::new(&mut cx, "```rust\nfn main() {}\n```\n").entity();
        let label = TreeIterator::subtree(&cx.tree, markdown)
            .find(|entity| cx.style.name.get(*entity).is_some_and(|name| name == "fn main() {}\n"))
            .expect("code label");
        let expected = syntax_color(code_theme().settings.background.expect("theme background"));
        assert_eq!(cx.style.background_color.get(label), Some(&expected));

        let foreground = syntax_color(code_theme().settings.foreground.expect("theme foreground"));
        let luminance = |color: Color| {
            let channel = |value: u8| {
                let value = f64::from(value) / 255.0;
                if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
        };
        assert!((luminance(foreground) + 0.05) / (luminance(expected) + 0.05) >= 4.5);
    }

    #[test]
    fn table_alignments_map_to_text_alignment() {
        assert_eq!(text_alignment(TableAlignment::Left), TextAlign::Left);
        assert_eq!(text_alignment(TableAlignment::Center), TextAlign::Center);
        assert_eq!(text_alignment(TableAlignment::Right), TextAlign::Right);
        assert_eq!(text_alignment(TableAlignment::None), TextAlign::Left);
    }

    #[test]
    fn autolinks_parse_urls_and_email_addresses() {
        let arena = Arena::new();
        let mut options = Options::default();
        options.extension.autolink = true;
        let root = parse_document(
            &arena,
            "Visit https://example.com, www.example.org, or email dev@example.com.",
            &options,
        );
        let paragraph = root.children().next().expect("paragraph node");
        let urls = paragraph
            .children()
            .filter_map(|node| match &node.data.borrow().value {
                NodeValue::Link(link) => Some(link.url.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(
            urls,
            [
                "https://example.com".to_string(),
                "http://www.example.org".to_string(),
                "mailto:dev@example.com".to_string()
            ]
        );
    }
}
