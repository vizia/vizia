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

/// A built-in syntax highlighting theme for Markdown code blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MarkdownCodeTheme {
    /// Base16 Ocean, dark variant (the default).
    #[default]
    Base16OceanDark,
    /// Base16 Ocean, light variant.
    Base16OceanLight,
    /// Base16 Eighties, dark variant.
    Base16EightiesDark,
    /// Base16 Mocha, dark variant.
    Base16MochaDark,
    /// GitHub-inspired light theme.
    InspiredGitHub,
    /// Solarized, dark variant.
    SolarizedDark,
    /// Solarized, light variant.
    SolarizedLight,
}

crate::impl_res_simple!(MarkdownCodeTheme);

impl MarkdownCodeTheme {
    fn theme(self) -> &'static Theme {
        let name = match self {
            Self::Base16OceanDark => "base16-ocean.dark",
            Self::Base16OceanLight => "base16-ocean.light",
            Self::Base16EightiesDark => "base16-eighties.dark",
            Self::Base16MochaDark => "base16-mocha.dark",
            Self::InspiredGitHub => "InspiredGitHub",
            Self::SolarizedDark => "Solarized (dark)",
            Self::SolarizedLight => "Solarized (light)",
        };
        &THEME_SET.themes[name]
    }
}

/// A view which parses and displays markdown as rich text.
pub struct Markdown {
    code_theme: Signal<MarkdownCodeTheme>,
}

impl Markdown {
    /// Create a new [Markdown] view.
    pub fn new<'a>(cx: &'a mut Context, document: &str) -> Handle<'a, Self> {
        Self { code_theme: Signal::new(MarkdownCodeTheme::default()) }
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

impl Handle<'_, Markdown> {
    /// Sets the syntax highlighting theme for fenced and indented code blocks.
    ///
    /// Accepts a [`MarkdownCodeTheme`] or a reactive signal of one. The default is
    /// [`MarkdownCodeTheme::Base16OceanDark`]. Inline code is not affected.
    ///
    /// ```
    /// # use vizia_core::prelude::*;
    /// # let cx = &mut Context::default();
    /// Markdown::new(cx, "```rust\nfn main() {}\n```")
    ///     .code_theme(MarkdownCodeTheme::InspiredGitHub);
    /// ```
    pub fn code_theme(self, theme: impl Res<MarkdownCodeTheme> + 'static) -> Self {
        let theme = theme.to_signal(self.cx);
        self.bind(theme, move |handle| {
            handle.modify(|markdown| markdown.code_theme.set(theme.get()));
        })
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
            Image::new(cx, link.url.clone()).role(Role::Image).name(image_alt_text(node));
        }

        NodeValue::CodeBlock(code_block) => {
            let theme = cx.data::<Markdown>().code_theme;
            let language = code_block.info.clone();
            let code = code_block.literal.clone();
            ScrollView::new(cx, move |cx| {
                let language = language.clone();
                let code = code.clone();
                Binding::new(cx, theme, move |cx| {
                    let theme = theme.get().theme();
                    let highlighted = highlight_code(&language, &code, theme);
                    Label::rich(cx, "", |cx| {
                        for (text, color) in &highlighted {
                            TextSpan::new(cx, text, |_| {}).color(*color);
                        }
                    })
                    .class("code")
                    .background_color(syntax_color(
                        theme.settings.background.expect("code theme has a background"),
                    ))
                    .name(code.clone());
                });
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

fn syntax_color(color: syntect::highlighting::Color) -> Color {
    Color::rgba(color.r, color.g, color.b, color.a)
}

fn highlight_code(language: &str, code: &str, theme: &Theme) -> Vec<(String, Color)> {
    let token = language.split_whitespace().next().unwrap_or_default();
    let syntax = SYNTAX_SET
        .find_syntax_by_token(token)
        .unwrap_or_else(|| SYNTAX_SET.find_syntax_plain_text());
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
                    open_markdown_link(&url, |url| open::that(url));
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
    let tight = is_tight_list_paragraph(node);
    let children = node.children().collect::<Vec<_>>();
    if !children.iter().any(|child| contains_image(child)) {
        let parts = children
            .into_iter()
            .map(|node| InlinePart { node, wrappers: Vec::new() })
            .collect::<Vec<_>>();
        render_inline_label(cx, &parts, list_level, class, alignment, tight);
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
                    render_inline_label(cx, &text_parts, list_level, class, alignment, tight);
                    text_parts.clear();
                }
                let link = part.wrappers.iter().rev().find_map(|wrapper| {
                    match &wrapper.data.borrow().value {
                        NodeValue::Link(link) => Some(link.url.clone()),
                        _ => None,
                    }
                });
                let image_view = Image::new(cx, image.url.clone())
                    .role(Role::Image)
                    .name(image_alt_text(part.node));
                if let Some(url) = link {
                    image_view
                        .role(Role::Link)
                        .navigable(true)
                        .cursor(CursorIcon::Hand)
                        .pointer_events(PointerEvents::Auto)
                        .on_press(move |_| {
                            open_markdown_link(&url, |url| open::that(url));
                        });
                }
            } else {
                text_parts.push(InlinePart { node: part.node, wrappers: part.wrappers.clone() });
            }
        }
        if !text_parts.is_empty() {
            render_inline_label(cx, &text_parts, list_level, class, alignment, tight);
        }
    })
    .width(Stretch(1.0))
    .height(Auto);
}

fn is_tight_list_paragraph<'a>(node: &'a MarkdownNode<'a>) -> bool {
    if !matches!(node.data.borrow().value, NodeValue::Paragraph) {
        return false;
    }
    let Some(item) = node.parent() else { return false };
    if !matches!(item.data.borrow().value, NodeValue::Item(_) | NodeValue::TaskItem(_)) {
        return false;
    }
    item.parent().is_some_and(
        |list| matches!(&list.data.borrow().value, NodeValue::List(list) if list.tight),
    )
}

fn open_markdown_link(url: &str, opener: impl FnOnce(&str) -> std::io::Result<()>) {
    if let Err(error) = opener(url) {
        log::warn!("Failed to open Markdown link {url:?}: {error}");
    }
}

fn render_inline_label<'a>(
    cx: &mut Context,
    parts: &[InlinePart<'a>],
    list_level: usize,
    class: &'static str,
    alignment: Option<TextAlign>,
    tight: bool,
) {
    let label = Label::rich(cx, "", |cx| {
        for part in parts {
            render_wrapped_inline(cx, part.node, &part.wrappers, list_level);
        }
    })
    .class(class)
    .toggle_class("tight", tight);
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

fn first_block_marker_class<'a>(node: &'a MarkdownNode<'a>) -> Option<&'static str> {
    let first = node.first_child()?;
    match &first.data.borrow().value {
        NodeValue::BlockQuote
        | NodeValue::List(_)
        | NodeValue::Item(_)
        | NodeValue::TaskItem(_) => first_block_marker_class(first),
        NodeValue::Paragraph if !is_tight_list_paragraph(first) => {
            let mut parts = Vec::new();
            for child in first.children() {
                collect_inline_parts(child, &mut Vec::new(), &mut parts);
            }
            parts
                .first()
                .filter(|part| !matches!(part.node.data.borrow().value, NodeValue::Image(_)))
                .map(|_| "paragraph-first")
        }
        NodeValue::CodeBlock(_) => Some("code-first"),
        NodeValue::Table(_) => Some("table-first"),
        _ => None,
    }
}

fn render_list_item<'a>(
    cx: &mut Context,
    node: &'a comrak::arena_tree::Node<'a, RefCell<Ast>>,
    list_level: usize,
    marker: String,
) {
    let marker_class = first_block_marker_class(node);
    HStack::new(cx, |cx| {
        VStack::new(cx, |cx| {
            Label::new(cx, marker).width(Auto);
        })
        .class("list-marker")
        .width(Auto)
        .height(Auto);
        VStack::new(cx, |cx| {
            for child in node.children() {
                parse_node(cx, child, list_level + 1);
            }
        })
        .height(Auto);
    })
    .class("li")
    .toggle_class("paragraph-first", marker_class == Some("paragraph-first"))
    .toggle_class("code-first", marker_class == Some("code-first"))
    .toggle_class("table-first", marker_class == Some("table-first"))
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
    let marker_class = first_block_marker_class(node);
    let mut name = String::new();
    if let Some(paragraph) =
        node.children().find(|child| matches!(child.data.borrow().value, NodeValue::Paragraph))
    {
        append_inline_text(paragraph, &mut name);
    }

    HStack::new(cx, |cx| {
        if !marker.is_empty() {
            VStack::new(cx, |cx| {
                Label::new(cx, marker).width(Auto);
            })
            .class("list-marker")
            .width(Auto)
            .height(Auto);
        }
        VStack::new(cx, |cx| {
            Checkbox::new(cx, checked_state)
                .name(name)
                .on_toggle(move |_| checked_state.set(!checked_state.get()));
        })
        .class("list-marker")
        .width(Auto)
        .height(Auto);
        VStack::new(cx, |cx| {
            for child in node.children() {
                parse_node(cx, child, list_level + 1);
            }
        })
        .height(Auto);
    })
    .class("li")
    .class("task-li")
    .toggle_class("paragraph-first", marker_class == Some("paragraph-first"))
    .toggle_class("code-first", marker_class == Some("code-first"))
    .toggle_class("table-first", marker_class == Some("table-first"))
    .alignment(Alignment::TopLeft)
    .height(Auto);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accessibility::IntoNode;
    use vizia_storage::TreeIterator;

    #[test]
    fn link_open_errors_do_not_panic() {
        let called = std::cell::Cell::new(false);
        open_markdown_link("test:unavailable", |url| {
            assert_eq!(url, "test:unavailable");
            called.set(true);
            Err(std::io::Error::other("no handler"))
        });
        assert!(called.get());
    }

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
    fn tight_and_loose_list_paragraphs_keep_their_own_spacing() {
        let mut cx = Context::default();
        cx.add_stylesheet(include_str!("../../resources/themes/markdown.css")).unwrap();
        let markdown = Markdown::new(
            &mut cx,
            "- Tight item\n- [ ] Tight task\n\n\
             # Separation\n\n\
             - Loose first\n\n  Loose second\n\n  - Nested tight\n  - Nested item\n\n\
             - Loose sibling\n",
        )
        .entity();
        crate::systems::style_system(&mut cx);

        for (text, padding) in [
            ("Tight item", 0.0),
            ("Tight task", 0.0),
            ("Loose first", 16.0),
            ("Loose second", 16.0),
            ("Nested tight", 0.0),
            ("Nested item", 0.0),
            ("Loose sibling", 16.0),
        ] {
            let span = TreeIterator::subtree(&cx.tree, markdown)
                .find(|entity| cx.style.text.get(*entity).is_some_and(|value| value == text))
                .unwrap_or_else(|| panic!("missing text: {text}"));
            let label = cx.tree.get_parent(span).expect("paragraph label");
            let expected = Some(Pixels(padding));
            assert_eq!(
                cx.style.padding_top.get_resolved(label, &cx.style.custom_units_props),
                expected,
                "{text}"
            );
            assert_eq!(
                cx.style.padding_bottom.get_resolved(label, &cx.style.custom_units_props),
                expected,
                "{text}"
            );
        }
    }

    #[test]
    fn list_markers_align_with_the_first_block() {
        use crate::backend::BackendContext;

        for (document, text, checkbox) in [
            ("- Tight bullet\n- Next\n", "Tight bullet", false),
            ("- Loose bullet\n\n- Next\n", "Loose bullet", false),
            ("3. Loose ordered\n\n4. Next\n", "Loose ordered", false),
            ("- [ ] Loose task\n\n- [ ] Next\n", "Loose task", true),
            ("3. [ ] Loose ordered task\n\n4. [ ] Next\n", "Loose ordered task", true),
            ("- ## Heading item\n\n- Next\n", "Heading item", false),
            ("- Parent\n\n  - Nested tight\n  - More\n\n- Next\n", "Nested tight", false),
            ("- > Quoted text\n", "Quoted text", false),
            ("- \n  - Nested first\n\n  - More\n", "Nested first", false),
            ("- ```text\n  Code text\n  ```\n", "Code text", false),
            ("- | Table text |\n  | --- |\n  | Cell |\n", "Table text", false),
        ] {
            for scale in [1.0, 2.0] {
                let mut cx = Context::default();
                cx.windows.insert(Entity::root(), Default::default());
                cx.add_stylesheet(include_str!("../../resources/themes/default_layout.css"))
                    .unwrap();
                cx.add_stylesheet(include_str!("../../resources/themes/markdown.css")).unwrap();
                if text == "Loose ordered" {
                    cx.add_stylesheet("markdown { --markdown-paragraph-padding-top: 24px; }")
                        .unwrap();
                }
                let markdown = Markdown::new(&mut cx, document).entity();
                let span = TreeIterator::subtree(&cx.tree, markdown)
                    .find(|entity| {
                        cx.style.text.get(*entity).is_some_and(|value| value.trim_end() == text)
                    })
                    .unwrap_or_else(|| panic!("missing text for {document:?}"));
                let paragraph = cx.tree.get_parent(span).expect("paragraph");
                let mut content = paragraph;
                let item = loop {
                    let parent = cx.tree.get_parent(content).expect("list item");
                    if cx.style.classes.get(parent).is_some_and(|classes| classes.contains("li")) {
                        break parent;
                    }
                    content = parent;
                };
                let mut controls = item
                    .child_iter(&cx.tree)
                    .filter(|entity| *entity != content)
                    .flat_map(|wrapper| TreeIterator::subtree(&cx.tree, wrapper).skip(1))
                    .filter(|entity| {
                        cx.style.role.get(*entity) == Some(&Role::CheckBox)
                            || cx.style.text.get(*entity).is_some()
                    })
                    .collect::<Vec<_>>();
                if text == "Nested first" {
                    let mut ancestor = item;
                    loop {
                        ancestor = cx.tree.get_parent(ancestor).expect("outer list item");
                        if cx
                            .style
                            .classes
                            .get(ancestor)
                            .is_some_and(|classes| classes.contains("li"))
                        {
                            let wrapper = ancestor.child_iter(&cx.tree).next().unwrap();
                            controls.push(wrapper.child_iter(&cx.tree).next().unwrap());
                            break;
                        }
                    }
                }
                assert!(!controls.is_empty(), "{document}");
                assert_eq!(
                    controls
                        .iter()
                        .any(|entity| cx.style.role.get(*entity) == Some(&Role::CheckBox)),
                    checkbox,
                    "{document}"
                );

                let mut backend = BackendContext::new(cx);
                backend.set_scale_factor(scale);
                backend.set_window_size(Entity::root(), 800.0, 600.0);
                backend.process_style_updates();
                backend.process_visual_updates();
                let cx = &backend.0;
                let padding = match cx
                    .style
                    .padding_top
                    .get_resolved(paragraph, &cx.style.custom_units_props)
                {
                    Some(Pixels(padding)) => padding * scale as f32,
                    other => panic!("unexpected paragraph padding: {other:?}"),
                };
                if text == "Loose ordered" {
                    assert_eq!(padding, 24.0 * scale as f32);
                }
                let text_top = cx.cache.get_bounds(paragraph).y + padding;
                for control in controls {
                    let marker_top = cx.cache.get_bounds(control).y;
                    assert!(
                        (marker_top - text_top).abs() < 1.0,
                        "{document} at scale {scale}: marker {marker_top}, text {text_top}"
                    );
                }
            }
        }
    }

    #[test]
    fn loose_list_marker_aligns_with_an_initial_image() {
        use crate::backend::BackendContext;
        use crate::resource::ImageRetentionPolicy;

        let mut cx = Context::default();
        cx.windows.insert(Entity::root(), Default::default());
        cx.add_stylesheet(include_str!("../../resources/themes/default_layout.css")).unwrap();
        cx.add_stylesheet(include_str!("../../resources/themes/markdown.css")).unwrap();
        let mut surface = skia_safe::surfaces::raster_n32_premul((32, 24)).unwrap();
        crate::context::ResourceContext::new(&mut cx).load_image(
            "image.png".into(),
            surface.image_snapshot(),
            ImageRetentionPolicy::Forever,
        );
        let markdown = Markdown::new(&mut cx, "- ![alt](image.png)\n\n- Next\n").entity();
        let image = TreeIterator::subtree(&cx.tree, markdown)
            .find(|entity| cx.style.name.get(*entity).is_some_and(|name| name == "alt"))
            .expect("image");
        let paragraph = cx.tree.get_parent(image).expect("paragraph");
        let content = cx.tree.get_parent(paragraph).expect("item content");
        let item = cx.tree.get_parent(content).expect("list item");
        let wrapper = item.child_iter(&cx.tree).next().expect("marker wrapper");
        let marker = wrapper.child_iter(&cx.tree).next().expect("marker");

        let mut backend = BackendContext::new(cx);
        backend.set_window_size(Entity::root(), 400.0, 300.0);
        backend.process_style_updates();
        backend.process_visual_updates();
        let image_bounds = backend.0.cache.get_bounds(image);
        let marker_bounds = backend.0.cache.get_bounds(marker);
        assert!(image_bounds.w > 0.0 && image_bounds.h > 0.0);
        assert!((image_bounds.y - marker_bounds.y).abs() < 1.0);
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
    fn images_expose_alt_text_and_their_accessibility_role() {
        for (document, expected_role) in [
            ("![alt](image.png)", Role::Image),
            ("*![alt](image.png)*", Role::Image),
            ("[![alt](image.png)](https://example.com)", Role::Link),
        ] {
            let mut cx = Context::default();
            let markdown = Markdown::new(&mut cx, document).entity();
            let image = TreeIterator::subtree(&cx.tree, markdown)
                .find(|entity| cx.style.name.get(*entity).is_some_and(|name| name == "alt"))
                .expect("image with alt text");
            let update = crate::systems::initial_accessibility_system(&mut cx);
            let node = update
                .nodes
                .iter()
                .find(|(id, _)| *id == image.accesskit_id())
                .map(|(_, node)| node)
                .expect("accessible image");
            assert_eq!(node.role(), expected_role);
            assert_eq!(node.label(), Some("alt"));
        }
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
        let spans = highlight_code("rust", code, MarkdownCodeTheme::default().theme());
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
        let theme = MarkdownCodeTheme::default().theme();
        let expected = syntax_color(theme.settings.background.expect("theme background"));
        assert_eq!(cx.style.background_color.get(label), Some(&expected));

        let foreground = syntax_color(theme.settings.foreground.expect("theme foreground"));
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
    fn code_theme_modifier_updates_code_blocks_without_rebuilding_other_content() {
        let mut cx = Context::default();
        let theme = Signal::new(MarkdownCodeTheme::InspiredGitHub);
        let markdown = Markdown::new(
            &mut cx,
            "- [ ] Task\n\n```rust\nfn main() {}\n```\n\n```\nplain text\n```\n",
        )
        .code_theme(theme)
        .entity();
        let other = Markdown::new(&mut cx, "```rust\nfn other() {}\n```\n").entity();
        let static_theme = Markdown::new(&mut cx, "```rust\nfn light() {}\n```\n")
            .code_theme(MarkdownCodeTheme::Base16OceanLight)
            .entity();
        let checkbox = TreeIterator::subtree(&cx.tree, markdown)
            .find(|entity| cx.style.role.get(*entity) == Some(&Role::CheckBox))
            .expect("task checkbox");

        let assert_theme =
            |cx: &Context, entity, source: &str, language: &str, theme: MarkdownCodeTheme| {
                let label = TreeIterator::subtree(&cx.tree, entity)
                    .find(|node| cx.style.name.get(*node).is_some_and(|name| name == source))
                    .expect("code label");
                let expected =
                    syntax_color(theme.theme().settings.background.expect("theme background"));
                assert_eq!(cx.style.background_color.get(label), Some(&expected));
                let text = TreeIterator::subtree(&cx.tree, label)
                    .filter_map(|node| cx.style.text.get(node))
                    .map(String::as_str)
                    .collect::<String>();
                assert_eq!(text, source);
                let spans = TreeIterator::subtree(&cx.tree, label)
                    .filter_map(|node| {
                        let text = cx.style.text.get(node).filter(|text| !text.is_empty())?;
                        let color = cx
                            .style
                            .font_color
                            .get_resolved(node, &cx.style.custom_color_props)
                            .expect("highlight color");
                        Some((text.clone(), color))
                    })
                    .collect::<Vec<_>>();
                assert_eq!(spans, highlight_code(language, source, theme.theme()));
                label
            };

        crate::systems::binding_system(&mut cx);
        assert_theme(&cx, markdown, "fn main() {}\n", "rust", MarkdownCodeTheme::InspiredGitHub);
        assert_theme(&cx, markdown, "plain text\n", "", MarkdownCodeTheme::InspiredGitHub);
        let other_label =
            assert_theme(&cx, other, "fn other() {}\n", "rust", MarkdownCodeTheme::Base16OceanDark);
        assert_theme(
            &cx,
            static_theme,
            "fn light() {}\n",
            "rust",
            MarkdownCodeTheme::Base16OceanLight,
        );

        theme.set(MarkdownCodeTheme::SolarizedDark);
        crate::systems::binding_system(&mut cx);
        crate::systems::binding_system(&mut cx);
        assert_theme(&cx, markdown, "fn main() {}\n", "rust", MarkdownCodeTheme::SolarizedDark);
        assert_theme(&cx, markdown, "plain text\n", "", MarkdownCodeTheme::SolarizedDark);
        assert_eq!(
            assert_theme(&cx, other, "fn other() {}\n", "rust", MarkdownCodeTheme::Base16OceanDark),
            other_label
        );
        assert_eq!(cx.style.role.get(checkbox), Some(&Role::CheckBox));
    }

    #[test]
    fn built_in_code_themes_have_foreground_and_background() {
        for theme in [
            MarkdownCodeTheme::Base16OceanDark,
            MarkdownCodeTheme::Base16OceanLight,
            MarkdownCodeTheme::Base16EightiesDark,
            MarkdownCodeTheme::Base16MochaDark,
            MarkdownCodeTheme::InspiredGitHub,
            MarkdownCodeTheme::SolarizedDark,
            MarkdownCodeTheme::SolarizedLight,
        ] {
            assert!(theme.theme().settings.foreground.is_some(), "{theme:?}");
            assert!(theme.theme().settings.background.is_some(), "{theme:?}");
        }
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
