use vizia::prelude::*;

fn main() -> Result<(), ApplicationError> {
    Application::new(|cx| {
        Window::new(cx, |cx| {
            ScrollView::new(cx, |cx| {
                Markdown::new(
                    cx,
                    r#"
# Markdown in Vizia

Markdown is rendered as rich text inside the view. This paragraph demonstrates *emphasis*,
**strong text**, ~~strikethrough~~, and `inline code`. A soft source newline is rendered as a
space. A hard line break ends the source line with a backslash:\
This continues the same paragraph on a new rendered line.

## Blockquotes

> Quotes can contain formatted text such as **strong emphasis**.
>
> They can also contain multiple paragraphs.

---

## Headings

### Heading level three

#### Heading level four

##### Heading level five

###### Heading level six

## Nested lists

- Lists can contain multiple items.
- Items can contain nested lists:
  - This is a nested item.
  - Nested items can contain another level:
    - This is a third-level item.
- The list continues after nested items.

## Loose lists

- An item can contain multiple paragraphs.

  This paragraph remains separate from the first.

- Other items retain paragraph spacing too.

## Ordered lists

3. Ordered lists keep their starting number.
4. The following items continue numbering.

1) Parenthesized markers are supported too.
2) Their delimiter is preserved.

## Task lists

- [x] Completed tasks start checked.
- [ ] Unfinished tasks can be checked interactively.

## Code

Here is a fenced code block with a language tag:

```rust
fn greeting(name: &str) -> String {
    format!("Hello, {name}!")
}
```

## Links

Links are clickable:

[Visit the Vizia repository on GitHub](https://github.com/vizia/vizia)

Bare URLs such as https://vizia.dev and email addresses like hello@example.com are automatically linked.

## Images

[![A sample hut from the local example assets](examples/resources/images/sample-hut-400x300.png)](https://github.com/vizia/vizia)

## Tables

Tables support header and body rows:

| Month    | Savings | Note           |
| :------- | ------: | :------------: |
| January  | $250    | First deposit  |
| February | $80     | Small purchase |
| March    | $420    | Saved extra    |
"#,
                )
                .code_theme(MarkdownCodeTheme::InspiredGitHub);
            });
        })
        .title(Localized::new("view-title-markdown"))
        .inner_size((700, 500));
    })
    .run()
}
