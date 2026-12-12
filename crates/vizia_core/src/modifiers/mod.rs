//! Methods on views for changing their properties or for adding actions.
//!
//! # Examples
//! Modifiers can be used to apply inline [style](StyleModifiers) and [layout](LayoutModifiers) properties to a view:
//! ```no_run
//! # use vizia_core::prelude::*;
//! # let cx = &mut Context::default();
//! # use vizia_winit::application::Application;
//! # Application::new(|cx|{
//! // Sets the background color of the label to red.
//! Label::new(cx, "Hello World")
//!     .background_color(Color::red());
//! # }).run();
//! ```
//!
//! ```no_run
//! # use vizia_core::prelude::*;
//! # let cx = &mut Context::default();
//! # use vizia_winit::application::Application;
//! # Application::new(|cx|{
//! // Sets the width of the label to be 100 pixels.
//! Label::new(cx, "Hello World")
//!     .width(Pixels(100.0));
//! # }).run();
//! ```
//!
//! Modifiers can also be used to add [actions](ActionModifiers) to a view:
//! ```no_run
//! # use vizia_core::prelude::*;
//! # let cx = &mut Context::default();
//! # use vizia_winit::application::Application;
//! # Application::new(|cx|{
//! // Closes the window when the label is pressed.
//! Label::new(cx, "Hello World")
//!     .on_press(|cx| cx.emit(WindowEvent::WindowClose));
//! # }).run();
//! ```

// Macro used within modifier traits to set style properties.
macro_rules! modifier {
    (
        $(#[$meta:meta])*
        $name:ident, $t:ty, $flags:expr
    ) => {
        $(#[$meta])*
        #[allow(unused_variables)]
        fn $name<U: Into<$t>>(mut self, value: impl Res<U>) -> Self {
            let entity = self.entity();
            let current = self.current();
            value.set_or_bind(self.context(), move |cx, v| {
                cx.style.$name.insert(entity, v.get_value(cx).into());

                cx.style.system_flags |= $flags;
                cx.set_system_flags(entity, $flags);
            });

            self
        }
    };
}

// Inside private module to hide implementation details.
mod internal {
    use crate::prelude::{Context, Entity, Handle};

    // Allows a modifier trait to access to context and entity from `self`.
    pub trait Modifiable: Sized {
        fn context(&mut self) -> &mut Context;
        fn entity(&self) -> Entity;
        fn current(&self) -> Entity;
    }

    impl<V> Modifiable for Handle<'_, V> {
        fn context(&mut self) -> &mut Context {
            self.cx
        }

        fn entity(&self) -> Entity {
            self.entity
        }

        fn current(&self) -> Entity {
            self.current
        }
    }
}

mod accessibility;
pub use accessibility::*;

mod actions;
pub use actions::*;

mod drag;
pub use drag::*;

mod layout;
pub use layout::*;

mod style;
pub use style::*;

mod text;
pub use text::*;

mod abilities;
pub use abilities::*;

mod control;
pub use control::*;

#[cfg(test)]
mod tests {
    use crate::{context::WindowState, prelude::*, systems::binding_system};

    fn context() -> Context {
        let mut cx = Context::default();
        cx.windows.insert(Entity::root(), WindowState::default());
        cx
    }

    #[test]
    fn css_alias_modifiers_match_existing_modifiers() {
        let mut cx = context();
        let shadow = Shadow::new(1.0, 2.0, None, None, None, false);
        let canonical = Element::new(&mut cx)
            .layout_type(LayoutType::Row)
            .wrap(LayoutWrap::Wrap)
            .grid_columns(vec![Pixels(10.0), Stretch(1.0)])
            .grid_rows(vec![Pixels(20.0)])
            .vertical_gap(Pixels(3.0))
            .horizontal_gap(Pixels(4.0))
            .corner_top_left_radius(Pixels(1.0))
            .corner_top_right_radius(Pixels(2.0))
            .corner_bottom_right_radius(Pixels(3.0))
            .corner_bottom_left_radius(Pixels(4.0))
            .shadows(vec![shadow.clone()])
            .blend_mode(BlendMode::Multiply)
            .font_slant(FontSlant::Italic)
            .font_width(FontWidth::Condensed)
            .entity();
        let alias = Element::new(&mut cx)
            .flex_direction(LayoutType::Row)
            .flex_wrap(LayoutWrap::Wrap)
            .grid_template_columns(vec![Pixels(10.0), Stretch(1.0)])
            .grid_template_rows(vec![Pixels(20.0)])
            .row_gap(Pixels(3.0))
            .column_gap(Pixels(4.0))
            .border_top_left_radius(Pixels(1.0))
            .border_top_right_radius(Pixels(2.0))
            .border_bottom_right_radius(Pixels(3.0))
            .border_bottom_left_radius(Pixels(4.0))
            .box_shadow(vec![shadow])
            .mix_blend_mode(BlendMode::Multiply)
            .font_style(FontSlant::Italic)
            .font_stretch(FontWidth::Condensed)
            .entity();
        let shorthand = Element::new(&mut cx)
            .border_radius((Pixels(1.0), Pixels(2.0), Pixels(3.0), Pixels(4.0)))
            .entity();

        assert_eq!(cx.style.layout_type.get(alias), cx.style.layout_type.get(canonical));
        assert_eq!(cx.style.wrap.get(alias), cx.style.wrap.get(canonical));
        assert_eq!(cx.style.grid_columns.get(alias), cx.style.grid_columns.get(canonical));
        assert_eq!(cx.style.grid_rows.get(alias), cx.style.grid_rows.get(canonical));
        assert_eq!(cx.style.vertical_gap.get(alias), cx.style.vertical_gap.get(canonical));
        assert_eq!(cx.style.horizontal_gap.get(alias), cx.style.horizontal_gap.get(canonical));
        assert_eq!(cx.style.shadow.get(alias), cx.style.shadow.get(canonical));
        assert_eq!(cx.style.blend_mode.get(alias), cx.style.blend_mode.get(canonical));
        assert_eq!(cx.style.font_slant.get(alias), cx.style.font_slant.get(canonical));
        assert_eq!(cx.style.font_width.get(alias), cx.style.font_width.get(canonical));
        for entity in [alias, shorthand] {
            assert_eq!(
                cx.style.corner_top_left_radius.get(entity),
                cx.style.corner_top_left_radius.get(canonical)
            );
            assert_eq!(
                cx.style.corner_top_right_radius.get(entity),
                cx.style.corner_top_right_radius.get(canonical)
            );
            assert_eq!(
                cx.style.corner_bottom_right_radius.get(entity),
                cx.style.corner_bottom_right_radius.get(canonical)
            );
            assert_eq!(
                cx.style.corner_bottom_left_radius.get(entity),
                cx.style.corner_bottom_left_radius.get(canonical)
            );
        }
    }

    #[test]
    fn css_alias_modifiers_update_from_signals() {
        let mut cx = context();
        let gap = Signal::new(Pixels(3.0));
        let radius = Signal::new(Pixels(4.0));
        let mode = Signal::new(BlendMode::Multiply);
        let shadow = Shadow::new(1.0, 2.0, None, None, None, false);
        let shadows = Signal::new(vec![shadow.clone()]);
        let entity = Element::new(&mut cx)
            .row_gap(gap)
            .border_radius(radius)
            .mix_blend_mode(mode)
            .box_shadow(shadows)
            .entity();

        cx.windows.get_mut(&Entity::root()).unwrap().redraw_list.clear();
        gap.set(Pixels(9.0));
        radius.set(Pixels(10.0));
        mode.set(BlendMode::Screen);
        shadows.set(vec![shadow.clone(), shadow]);
        binding_system(&mut cx);

        assert_eq!(cx.style.vertical_gap.get(entity), Some(&Pixels(9.0)));
        assert_eq!(
            cx.style.corner_top_left_radius.get(entity),
            Some(&LengthOrPercentage::px(10.0))
        );
        assert_eq!(cx.style.blend_mode.get(entity), Some(&BlendMode::Screen));
        assert_eq!(cx.style.shadow.get(entity).map(Vec::len), Some(2));
        assert!(cx.windows[&Entity::root()].redraw_list.contains(&entity));
    }
}
