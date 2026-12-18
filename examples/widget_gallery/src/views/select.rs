use vizia::prelude::*;

use crate::DemoRegion;

struct SelectData {
    options: Signal<Vec<Localized>>,
    selected_option_1: Signal<Option<usize>>,
    selected_option_2: Signal<Option<usize>>,
    dynamic_options: Signal<Vec<Localized>>,
    dynamic_selection: Signal<Option<usize>>,
}

pub enum SelectEvent {
    SetOption1(usize),
    SetOption2(usize),
    AddOption,
    RemoveOption,
}

impl SelectData {
    fn add_option(&self) {
        self.dynamic_options.update(|items| {
            if items.len() == 2 {
                items.push(Localized::new("blue"));
            }
        });
    }

    fn remove_option(&self) {
        self.dynamic_options.update(|items| {
            if items.len() > 2 {
                if self.dynamic_selection.get() == Some(2) {
                    self.dynamic_selection.set(None);
                }
                items.pop();
            }
        });
    }
}

impl Model for SelectData {
    fn event(&mut self, _: &mut EventContext, event: &mut Event) {
        event.map(|select_event, _| match select_event {
            SelectEvent::SetOption1(index) => {
                self.selected_option_1.set(Some(*index));
            }

            SelectEvent::SetOption2(index) => {
                self.selected_option_2.set(Some(*index));
            }
            SelectEvent::AddOption => self.add_option(),
            SelectEvent::RemoveOption => self.remove_option(),
        });

        let _ = self.options;
    }
}

pub fn select(cx: &mut Context) {
    let options = Signal::new(
        ["red", "green", "blue", "yellow", "cyan", "magenta"].map(Localized::new).to_vec(),
    );
    let selected_option_1 = Signal::new(Some(0usize));
    let selected_option_2 = Signal::new(None);
    let clearable_selection = Signal::new(None);
    let grouped_selection = Signal::new(None);
    let color_groups = Signal::new(vec![
        SelectGroup::new(
            Localized::new("select-group-warm"),
            ["red", "yellow", "magenta"].map(Localized::new).to_vec(),
        ),
        SelectGroup::new(
            Localized::new("select-group-cool"),
            ["green", "blue", "cyan"].map(Localized::new).to_vec(),
        ),
    ]);
    let disabled_selection = Signal::new(Some(1usize));
    let dynamic_options = Signal::new(["red", "green"].map(Localized::new).to_vec());
    let dynamic_selection = Signal::new(None);
    let long_options =
        Signal::new(["select-long-option-1", "select-long-option-2"].map(Localized::new).to_vec());
    let long_selection = Signal::new(Some(0usize));
    let required_selection = Signal::new(Some(0usize));

    SelectData {
        options,
        selected_option_1,
        selected_option_2,
        dynamic_options,
        dynamic_selection,
    }
    .build(cx);

    VStack::new(cx, |cx| {
        Label::new(cx, Localized::new("select")).class("panel-title");

        Divider::new(cx);

        DemoRegion::new(cx, Localized::new("demo-region-select"), move |cx| {
            VStack::new(cx, |cx| {
                Label::new(cx, Localized::new("select-color-label")).class("field-label");
                Select::new(cx, options, selected_option_1, true)
                    .on_select(|cx, index| cx.emit(SelectEvent::SetOption1(index)))
                    .width(Pixels(150.0));
                Label::new(cx, Localized::new("select-current-label")).class("field-label");
                Label::new(
                    cx,
                    selected_option_1.map(move |selection| {
                        options.with(|options| {
                            selection
                                .and_then(|index| options.get(index).cloned())
                                .unwrap_or_else(|| Localized::new("select-no-selection"))
                        })
                    }),
                );
            })
            .gap(Pixels(2.0))
            .size(Auto);
        });

        DemoRegion::new(cx, Localized::new("demo-region-placeholder-select"), move |cx| {
            VStack::new(cx, |cx| {
                Label::new(cx, Localized::new("select-color-label")).class("field-label");
                Select::new(cx, options, selected_option_2, true)
                    .placeholder(Localized::new("select-placeholder"))
                    .on_select(|cx, index| cx.emit(SelectEvent::SetOption2(index)))
                    .width(Pixels(150.0));
            })
            .gap(Pixels(2.0))
            .size(Auto);
        });

        DemoRegion::new(cx, Localized::new("demo-region-placeholder-clear-select"), move |cx| {
            VStack::new(cx, |cx| {
                Label::new(cx, Localized::new("select-color-label")).class("field-label");
                Select::new(cx, options, clearable_selection, true)
                    .placeholder(Localized::new("select-placeholder"))
                    .on_select(move |_cx, index| clearable_selection.set(Some(index)))
                    .on_clear(move |_cx| clearable_selection.set(None))
                    .width(Pixels(150.0));
                Button::new(cx, |cx| Label::new(cx, Localized::new("select-clear")))
                    .on_press(move |_cx| clearable_selection.set(None))
                    .disabled(clearable_selection.map(|selection| selection.is_none()));
            })
            .gap(Pixels(2.0))
            .size(Auto);
        });

        DemoRegion::new(cx, Localized::new("select-grouped-demo"), move |cx| {
            VStack::new(cx, |cx| {
                Label::new(cx, Localized::new("select-color-label")).class("field-label");
                Select::grouped(cx, color_groups, grouped_selection, true)
                    .placeholder(Localized::new("select-placeholder"))
                    .on_select(move |_cx, index| grouped_selection.set(Some(index)))
                    .width(Pixels(150.0));
            })
            .gap(Pixels(2.0))
            .size(Auto);
        });

        DemoRegion::new(cx, Localized::new("select-disabled-demo"), move |cx| {
            VStack::new(cx, |cx| {
                Label::new(cx, Localized::new("select-enabled-label")).class("field-label");
                Select::new(cx, options, selected_option_1, true)
                    .on_select(|cx, index| cx.emit(SelectEvent::SetOption1(index)))
                    .width(Pixels(150.0));
                Label::new(cx, Localized::new("select-disabled-label")).class("field-label");
                Select::new(cx, options, disabled_selection, true)
                    .disabled(true)
                    .width(Pixels(150.0));
            })
            .gap(Pixels(4.0))
            .size(Auto);
        });

        DemoRegion::new(cx, Localized::new("select-dynamic-demo"), move |cx| {
            VStack::new(cx, |cx| {
                Select::new(cx, dynamic_options, dynamic_selection, true)
                    .placeholder(Localized::new("select-placeholder"))
                    .on_select(move |_cx, index| dynamic_selection.set(Some(index)))
                    .width(Pixels(150.0));
                HStack::new(cx, |cx| {
                    Button::new(cx, |cx| Label::new(cx, Localized::new("select-add-option")))
                        .on_press(|cx| cx.emit(SelectEvent::AddOption))
                        .disabled(dynamic_options.map(|items| items.len() >= 3));
                    Button::new(cx, |cx| Label::new(cx, Localized::new("select-remove-option")))
                        .on_press(|cx| cx.emit(SelectEvent::RemoveOption))
                        .disabled(dynamic_options.map(|items| items.len() <= 2));
                })
                .height(Auto)
                .width(Auto)
                .wrap(LayoutWrap::Wrap)
                .gap(Pixels(8.0));
            })
            .gap(Pixels(8.0))
            .size(Auto);
        });

        DemoRegion::new(cx, Localized::new("select-long-demo"), move |cx| {
            VStack::new(cx, |cx| {
                Label::new(cx, Localized::new("select-long-description"))
                    .text_wrap(true)
                    .width(Stretch(1.0));
                Select::new(cx, long_options, long_selection, true)
                    .on_select(move |_cx, index| long_selection.set(Some(index)))
                    .width(Pixels(150.0));
            })
            .gap(Pixels(8.0))
            .width(Stretch(1.0))
            .height(Auto);
        });

        DemoRegion::new(cx, Localized::new("select-required-demo"), move |cx| {
            VStack::new(cx, |cx| {
                Label::new(cx, Localized::new("select-required-description"))
                    .text_wrap(true)
                    .width(Stretch(1.0));
                Select::new(cx, options, required_selection, true)
                    .min_selected(1)
                    .on_select(move |_cx, index| required_selection.set(Some(index)))
                    .width(Pixels(150.0));
            })
            .gap(Pixels(8.0))
            .width(Stretch(1.0))
            .height(Auto);
        });

        DemoRegion::new(cx, Localized::new("select-keyboard-demo"), move |cx| {
            VStack::new(cx, |cx| {
                Label::new(cx, Localized::new("select-keyboard-help"))
                    .text_wrap(true)
                    .width(Stretch(1.0));
                Select::new(cx, options, selected_option_1, true)
                    .on_select(|cx, index| cx.emit(SelectEvent::SetOption1(index)))
                    .width(Pixels(150.0));
            })
            .gap(Pixels(8.0))
            .width(Stretch(1.0))
            .height(Auto);
        });
    })
    .class("panel");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_dynamic_option_only_clears_its_selection() {
        let _cx = Context::default();
        let data = SelectData {
            options: Signal::new(Vec::new()),
            selected_option_1: Signal::new(None),
            selected_option_2: Signal::new(None),
            dynamic_options: Signal::new(["red", "green"].map(Localized::new).to_vec()),
            dynamic_selection: Signal::new(Some(0)),
        };

        data.remove_option();
        assert_eq!(data.dynamic_options.get().len(), 2);
        assert_eq!(data.dynamic_selection.get(), Some(0));
        data.add_option();
        data.add_option();
        assert_eq!(data.dynamic_options.get().len(), 3);
        data.remove_option();
        assert_eq!(data.dynamic_selection.get(), Some(0));
        data.add_option();
        data.dynamic_selection.set(Some(2));
        data.remove_option();
        assert_eq!(data.dynamic_options.get().len(), 2);
        assert_eq!(data.dynamic_selection.get(), None);
    }

    #[test]
    fn select_labels_are_available_in_every_gallery_locale() {
        let keys = [
            "select",
            "demo-region-select",
            "demo-region-placeholder-select",
            "demo-region-placeholder-clear-select",
            "select-color-label",
            "select-placeholder",
            "select-current-label",
            "select-no-selection",
            "select-clear",
            "select-grouped-demo",
            "select-group-warm",
            "select-group-cool",
            "select-disabled-demo",
            "select-enabled-label",
            "select-disabled-label",
            "select-dynamic-demo",
            "select-add-option",
            "select-remove-option",
            "select-long-demo",
            "select-long-description",
            "select-long-option-1",
            "select-long-option-2",
            "select-required-demo",
            "select-required-description",
            "select-keyboard-demo",
            "select-keyboard-help",
            "red",
            "green",
            "blue",
            "yellow",
            "cyan",
            "magenta",
        ];
        for (locale, translations) in [
            ("en-US", include_str!("../../resources/translations/en-US/helper.ftl")),
            ("fr", include_str!("../../resources/translations/fr/helper.ftl")),
            ("ar", include_str!("../../resources/translations/ar/helper.ftl")),
        ] {
            let mut cx = Context::default();
            cx.environment().locale.set(locale.parse().unwrap());
            cx.load_translation(locale.parse().unwrap(), translations).unwrap();
            for key in keys {
                assert_ne!(Localized::new(key).to_string_local(&cx), key, "{locale}: {key}");
            }
        }
    }

    #[test]
    fn clear_button_accessible_name_is_localized() {
        for (locale, translations, expected) in [
            (
                "en-US",
                include_str!("../../resources/translations/en-US/helper.ftl"),
                "Clear selection",
            ),
            (
                "fr",
                include_str!("../../resources/translations/fr/helper.ftl"),
                "Effacer la sélection",
            ),
            ("ar", include_str!("../../resources/translations/ar/helper.ftl"), "مسح التحديد"),
        ] {
            let mut cx = Context::default();
            cx.add_built_in_translations();
            cx.environment().locale.set(locale.parse().unwrap());
            cx.load_translation(locale.parse().unwrap(), translations).unwrap();
            assert_eq!(Localized::new("select-clear-name").to_string_local(&cx), expected);
        }
    }
}
