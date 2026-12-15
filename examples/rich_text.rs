use vizia::prelude::*;

fn main() -> Result<(), ApplicationError> {
    Application::new(|cx| {
        cx.add_stylesheet(
            r#"
            .rich-label {
                width: 1s;
                padding: 24px;
                text-wrap: true;
                font-size: 16px;
            }

            .accent {
                color: #6750a4;
                font-weight: bold;
            }

            .highlight {
                color: #7a3e00;
                background-color: #ffe0a3;
            }

            .underlined {
                text-decoration-line: underline;
            }

            .struck {
                text-decoration-line: strikethrough;
            }

            .code {
                font-family: monospace;
                background-color: #e8e8e8;
            }

            .inline-link {
                color: #2457a7;
                text-decoration-line: underline;
            }

            .inline-link:hover {
                color: #7c3aed;
            }

            .inline-link:focus-visible {
                outline-width: 1px;
                outline-color: #7c3aed;
            }
            "#,
        )
        .expect("Failed to add rich text example stylesheet");

        Window::new(cx, |cx| {
            Label::rich(cx, "", |cx| {
                TextSpan::new(cx, "Text spans can mix ", |_| {});
                TextSpan::new(cx, "bold", |_| {}).font_weight(FontWeightKeyword::Bold);
                TextSpan::new(cx, ", ", |_| {});
                TextSpan::new(cx, "italic", |_| {}).font_slant(FontSlant::Italic);
                TextSpan::new(cx, ", and ", |_| {});
                TextSpan::new(cx, "colored text", |_| {}).class("accent");
                TextSpan::new(cx, ". Add ", |_| {});
                TextSpan::new(cx, "highlighted", |_| {}).class("highlight");
                TextSpan::new(cx, ", ", |_| {});
                TextSpan::new(cx, "underlined", |_| {}).class("underlined");
                TextSpan::new(cx, ", or ", |_| {});
                TextSpan::new(cx, "struck-through", |_| {}).class("struck");
                TextSpan::new(cx, " text, too. Spans can nest: ", |_| {});
                TextSpan::new(cx, "this whole phrase is ", |cx| {
                    TextSpan::new(cx, "bold", |_| {}).font_weight(FontWeightKeyword::Bold);
                    TextSpan::new(cx, " and italic", |_| {});
                })
                .class("accent")
                .font_slant(FontSlant::Italic);
                TextSpan::new(cx, ". Code-like ", |_| {});
                TextSpan::new(cx, "text", |_| {}).class("code");
                TextSpan::new(cx, " can have its own font and background. Visit ", |_| {});
                TextSpan::new(cx, "the Vizia repository on GitHub", |_| {})
                    .class("inline-link")
                    .pointer_events(PointerEvents::Auto)
                    .cursor(CursorIcon::Hand)
                    .navigable(true)
                    .role(Role::Link)
                    .name("the Vizia repository on GitHub")
                    .on_press(|_| {
                        open::that("https://github.com/vizia/vizia")
                            .expect("Failed to open the Vizia GitHub repository");
                    });
                TextSpan::new(cx, ". Font sizes can mix inline: ", |_| {});
                TextSpan::new(cx, "small", |_| {}).font_size(12.0);
                TextSpan::new(cx, ", regular, and ", |_| {});
                TextSpan::new(cx, "large", |_| {}).font_size(24.0).class("accent");
                TextSpan::new(cx, " text can share a line and wrap naturally when needed.", |_| {});
            })
            .class("rich-label");
        })
        .title("Rich text")
        .inner_size((500, 300));
    })
    .run()
}
