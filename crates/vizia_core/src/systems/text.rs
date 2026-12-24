use skia_safe::{
    BlendMode, FontArguments, FontStyle, Paint,
    font_arguments::VariationPosition,
    textlayout::{
        FontCollection, Paragraph, ParagraphBuilder, ParagraphStyle, RectHeightStyle,
        RectWidthStyle, TextDirection, TextStyle,
    },
};
use vizia_storage::{LayoutChildIterator, LayoutTreeIterator};

use crate::systems::text_invalidation_system;
use crate::text::resolved_text_direction;
use crate::{cache::CachedData, prelude::*};

pub(crate) fn text_system(cx: &mut Context) {
    let _scope = crate::profiling::scope("text_system");
    if cx.style.text.is_empty() {
        // With no text there is nothing to build, and text set later marks its own entity, so the
        // marks are dropped here rather than walked in the first frame that has text.
        cx.style.text_construction.clear();
        return;
    }
    if cx.style.text_construction.is_empty() {
        return;
    }

    text_invalidation_system(cx);

    let iterator = LayoutTreeIterator::full(&cx.tree);
    for entity in iterator {
        if !cx.style.text_construction.contains(&entity) {
            continue;
        }

        if cx.style.text.contains(entity)
            && cx.style.has_own_box(entity)
            && let Some(paragraph) =
                build_paragraph(entity, &mut cx.style, &cx.tree, cx.text_context.font_collection())
        {
            cx.text_context.text_paragraphs.insert(entity, paragraph);
            // Only this entity's text was (re)built; relayout incrementally from it.
            cx.style.needs_relayout(entity);
            cx.style.needs_text_layout(entity);
        }
    }

    cx.style.text_construction.clear();
}

pub(crate) fn text_layout_system(cx: &mut Context) {
    let _scope = crate::profiling::scope("text_layout_system");
    if cx.style.text_layout.is_empty() {
        return;
    }

    let iterator = LayoutTreeIterator::full(&cx.tree);
    let mut redraw_entities = Vec::new();
    for entity in iterator {
        if !cx.style.text_layout.contains(&entity) {
            continue;
        }

        if let Some(paragraph) = cx.text_context.text_paragraphs.get_mut(entity) {
            let bounds = cx.cache.get_bounds(entity);
            let mut padding_left = cx
                .style
                .padding_left
                .get(entity)
                .copied()
                .unwrap_or_default()
                .to_px(bounds.width(), 0.0)
                * cx.style.scale_factor(entity);
            let mut padding_right = cx
                .style
                .padding_right
                .get(entity)
                .copied()
                .unwrap_or_default()
                .to_px(bounds.width(), 0.0)
                * cx.style.scale_factor(entity);
            let padding_top = cx
                .style
                .padding_top
                .get(entity)
                .copied()
                .unwrap_or_default()
                .to_px(bounds.width(), 0.0)
                * cx.style.scale_factor(entity);

            if resolved_text_direction(&cx.style, entity) == Direction::RightToLeft {
                std::mem::swap(&mut padding_left, &mut padding_right);
            }

            let text_bounds = BoundingBox {
                x: padding_left,
                y: 0.0,
                w: bounds.w - padding_left - padding_right,
                h: bounds.h,
            };

            if !cx
                .style
                .width
                .get_resolved(entity, &cx.style.custom_units_props)
                .unwrap_or_default()
                .is_auto()
                && !cx
                    .style
                    .height
                    .get_resolved(entity, &cx.style.custom_units_props)
                    .unwrap_or_default()
                    .is_auto()
            {
                if cx.style.text_overflow.get(entity).copied().unwrap_or_default()
                    == TextOverflow::Clip
                {
                    paragraph.layout(f32::MAX);
                    paragraph
                        .layout(text_bounds.width().max(paragraph.min_intrinsic_width() + 1.0));
                    let mut text_bounds = text_bounds;
                    text_bounds.w = paragraph.max_intrinsic_width();
                    cx.text_context.text_bounds.insert(entity, text_bounds);
                } else {
                    paragraph.layout(text_bounds.width());
                    let mut text_bounds = bounds;
                    text_bounds.w = paragraph.max_intrinsic_width();
                    cx.text_context.text_bounds.insert(entity, text_bounds);
                }
            } else {
                // For auto-sized text views, re-layout at the final constrained width
                // so constraints like min-width affect line breaking and text bounds.
                let final_text_width = text_bounds.width();
                paragraph.layout(final_text_width);

                if let Some(stored_text_bounds) = cx.text_context.text_bounds.get_mut(entity) {
                    stored_text_bounds.x = bounds.x + padding_left;
                    stored_text_bounds.y = bounds.y + padding_top;
                    stored_text_bounds.w = final_text_width;
                    stored_text_bounds.h = paragraph.height();
                }
            }

            let origin = text_origin(&cx.style, entity, bounds, paragraph);
            layout_span(&mut cx.style, &mut cx.cache, &cx.tree, entity, paragraph, origin);

            redraw_entities.push(entity);
        }
    }
    for entity in redraw_entities {
        cx.needs_redraw(entity);
    }
    cx.style.text_layout.clear();
}

/// Where the paragraph of `entity` is painted, given the entity's `bounds`.
pub(crate) fn text_origin(
    style: &Style,
    entity: Entity,
    bounds: BoundingBox,
    paragraph: &Paragraph,
) -> (f32, f32) {
    let to_physical = |padding: Option<&Units>| match padding {
        Some(Units::Pixels(val)) => style.logical_to_physical(entity, *val),
        _ => 0.0,
    };
    let padding_top = to_physical(style.padding_top.get(entity));
    let padding_bottom = to_physical(style.padding_bottom.get(entity));
    // The horizontal paddings swap sides in right-to-left text.
    let padding_left = if resolved_text_direction(style, entity) == Direction::RightToLeft {
        to_physical(style.padding_right.get(entity))
    } else {
        to_physical(style.padding_left.get(entity))
    };

    // The paragraph's lines are already aligned horizontally.
    let align = match style.alignment.get(entity).copied().unwrap_or_default() {
        Alignment::TopLeft | Alignment::TopCenter | Alignment::TopRight => 0.0,
        Alignment::Left | Alignment::Center | Alignment::Right => 0.5,
        Alignment::BottomLeft | Alignment::BottomCenter | Alignment::BottomRight => 1.0,
    };
    let top = align * (bounds.height() - padding_top - padding_bottom - paragraph.height());

    ((bounds.x + padding_left).round(), (bounds.y + padding_top + top).round())
}

pub fn layout_span(
    style: &mut Style,
    cache: &mut CachedData,
    tree: &Tree<Entity>,
    entity: Entity,
    paragraph: &Paragraph,
    origin: (f32, f32),
) -> BoundingBox {
    let mut bounds = BoundingBox::default();
    if style.text_span.get(entity).copied().unwrap_or_default()
        && let Some(range) = style.text_range.get(entity)
    {
        let rects = paragraph.get_rects_for_range(
            range.clone(),
            RectHeightStyle::Tight,
            RectWidthStyle::Tight,
        );

        let min_x = rects.iter().fold(1000000.0f32, |min, item| min.min(item.rect.x()));
        let min_y = rects.iter().fold(1000000.0f32, |min, item| min.min(item.rect.y()));
        let max_x = rects.iter().fold(0.0f32, |max, item| max.max(item.rect.right()));
        let max_y = rects.iter().fold(0.0f32, |max, item| max.max(item.rect.bottom()));

        bounds = BoundingBox::from_min_max(min_x, min_y, max_x, max_y);
    }

    let iter = LayoutChildIterator::new(tree, entity);
    for child in iter {
        if bounds.width() == 0.0 && bounds.height() == 0.0 {
            bounds = layout_span(style, cache, tree, child, paragraph, origin);
        } else {
            bounds = bounds.union(&layout_span(style, cache, tree, child, paragraph, origin));
        }
    }

    if style.text_span.get(entity).copied().unwrap_or_default() {
        // Hover skips a view when the cursor is outside its cached draw bounds. The label is
        // redrawn after this, which updates its own cached draw bounds but not its spans'.
        cache.draw_bounds.remove(entity);
        let new_bounds = BoundingBox::from_min_max(
            origin.0 + bounds.x,
            origin.1 + bounds.y,
            origin.0 + bounds.right(),
            origin.1 + bounds.bottom(),
        );
        // Layout marks the views it moves for these, but it skips spans.
        if cache.bounds.get(entity) != Some(&new_bounds) {
            style.needs_retransform(entity);
            style.needs_reclip(entity);
        }
        cache.bounds.insert(entity, new_bounds);
    }

    bounds
}

pub fn build_paragraph(
    entity: Entity,
    style: &mut Style,
    tree: &Tree<Entity>,
    font_collection: &FontCollection,
) -> Option<Paragraph> {
    let mut paragraph_style = ParagraphStyle::default();
    // paragraph_style.turn_hinting_off();

    // For fixed line-height lengths, use paragraph struts to enforce absolute line height.
    if let Some(LineHeight::Length(length)) =
        style.line_height.get_resolved(entity, &style.custom_line_height_props)
        && let Some(line_height_px) = length.to_px()
        && line_height_px > 0.0
    {
        let mut strut_style = skia_safe::textlayout::StrutStyle::new();
        strut_style
            .set_strut_enabled(true)
            .set_force_strut_height(true)
            .set_height_override(true)
            .set_height(1.0)
            .set_font_size(line_height_px * style.scale_factor(entity));
        paragraph_style.set_strut_style(strut_style);
    }

    // Overflow
    match style.text_overflow.get(entity) {
        Some(&TextOverflow::Ellipsis) => {
            paragraph_style.set_ellipsis("…");
        }

        Some(&TextOverflow::Clip) => {
            paragraph_style.set_ellipsis("");
        }

        _ => {
            paragraph_style.set_ellipsis("");
        }
    }

    // Line Clamp
    if let Some(line_clamp) = style.line_clamp.get(entity) {
        paragraph_style.set_max_lines(line_clamp.0 as usize);
    }

    // Text Align
    paragraph_style.set_text_align(resolve_text_align(style, entity).into());

    // Text Direction
    paragraph_style.set_text_direction(
        if resolved_text_direction(style, entity) == Direction::RightToLeft {
            TextDirection::RTL
        } else {
            TextDirection::LTR
        },
    );

    let mut paragraph_builder = ParagraphBuilder::new(&paragraph_style, font_collection);

    add_block(style, tree, entity, &mut paragraph_builder, &mut 0);

    paragraph_builder.add_text("\u{200B}");
    paragraph_builder.build().into()
}

fn resolve_text_align(style: &Style, entity: Entity) -> TextAlign {
    let is_rtl = resolved_text_direction(style, entity) == Direction::RightToLeft;

    if let Some(text_align) = style.text_align.get(entity).copied() {
        return flip_text_align_for_rtl(text_align, is_rtl);
    }

    if let Some(alignment) = style.alignment.get(entity).copied() {
        let alignment = flip_alignment_for_rtl(alignment, is_rtl);
        return match alignment {
            Alignment::TopLeft | Alignment::Left | Alignment::BottomLeft => TextAlign::Left,
            Alignment::TopCenter | Alignment::Center | Alignment::BottomCenter => TextAlign::Center,
            Alignment::TopRight | Alignment::Right | Alignment::BottomRight => TextAlign::Right,
        };
    }

    flip_text_align_for_rtl(TextAlign::Left, is_rtl)
}

fn flip_text_align_for_rtl(text_align: TextAlign, is_rtl: bool) -> TextAlign {
    if !is_rtl {
        return text_align;
    }

    match text_align {
        TextAlign::Left => TextAlign::Right,
        TextAlign::Right => TextAlign::Left,
        _ => text_align,
    }
}

fn flip_alignment_for_rtl(alignment: Alignment, is_rtl: bool) -> Alignment {
    if !is_rtl {
        return alignment;
    }

    match alignment {
        Alignment::TopLeft => Alignment::TopRight,
        Alignment::Left => Alignment::Right,
        Alignment::BottomLeft => Alignment::BottomRight,
        Alignment::TopRight => Alignment::TopLeft,
        Alignment::Right => Alignment::Left,
        Alignment::BottomRight => Alignment::BottomLeft,
        _ => alignment,
    }
}

fn add_block(
    style: &mut Style,
    tree: &Tree<Entity>,
    entity: Entity,
    paragraph_builder: &mut ParagraphBuilder,
    current: &mut usize,
) {
    // let mut new_current = current;

    if let Some(text) = style.text.get(entity)
        && !text.is_empty()
    {
        // Text Style

        let mut text_style = TextStyle::new();

        let font_color =
            style.font_color.get_resolved(entity, &style.custom_color_props).unwrap_or_default();

        if let Some(text_decoration_line) = style.text_decoration_line.get(entity).copied() {
            text_style.set_decoration_type(text_decoration_line.into());

            if let Some(text_decoration_style) = style.text_decoration_style.get(entity).copied() {
                text_style.set_decoration_style(text_decoration_style.into());
            }

            let text_decoration_color =
                match style.text_decoration_color.get_resolved(entity, &style.custom_color_props) {
                    Some(Color::CurrentColor) | None => font_color,
                    Some(color) => color,
                };

            text_style.set_decoration_color(text_decoration_color);
        }

        // Font Families
        text_style.set_font_families(
            style
                .font_family
                .get(entity)
                .map(Vec::as_slice)
                .unwrap_or(&[FamilyOwned::Generic(GenericFontFamily::SansSerif)]),
        );

        let mut paint = Paint::default();
        // Font Color
        if let Some(font_color) = style.font_color.get_resolved(entity, &style.custom_color_props) {
            paint.set_color(font_color);
            paint.set_anti_alias(false);
            paint.set_blend_mode(BlendMode::SrcOver);
        }

        if let Some(text_stroke) = style.text_stroke_width.get(entity) {
            paint.set_stroke_width(text_stroke.to_px().unwrap_or(0.0));
            paint.set_style(
                (*style.text_stroke_style.get(entity).unwrap_or(&TextStrokeStyle::default()))
                    .into(),
            );
        }

        text_style.set_foreground_paint(&paint);

        if let Some(background_color) = style.background_color.get(entity)
            && style.text_span.get(entity).is_some()
        {
            let mut paint = Paint::default();
            paint.set_color(*background_color);
            paint.set_anti_alias(false);
            paint.set_blend_mode(BlendMode::SrcOver);
            text_style.set_background_paint(&paint);
        }

        // Font Size
        let font_size = style
            .font_size
            .get_resolved(entity, &style.custom_font_size_props)
            .and_then(|f| f.0.to_px())
            .unwrap_or(16.0);
        text_style.set_font_size(font_size * style.scale_factor(entity));

        if let Some(letter_spacing) =
            style.letter_spacing.get_resolved(entity, &style.custom_letter_spacing_props)
        {
            let spacing = match letter_spacing {
                LetterSpacing::Normal => 0.0,
                LetterSpacing::Length(length) => length.to_px().unwrap_or(0.0),
            };
            text_style.set_letter_spacing(spacing * style.scale_factor(entity));
        }

        if let Some(line_height) =
            style.line_height.get_resolved(entity, &style.custom_line_height_props)
        {
            let height = match line_height {
                LineHeight::Normal => None,
                LineHeight::Number(number) => Some(number),
                LineHeight::Percentage(percentage) => Some(percentage / 100.0),
                LineHeight::Length(length) => length
                    .to_px()
                    .and_then(|pixels| (font_size > 0.0).then_some(pixels / font_size)),
            };

            if let Some(height) = height {
                text_style.set_height_override(true);
                text_style.set_height(height);
            }
        }

        // Font Style
        match (
            style.resolved_font_weight(tree, entity),
            style.font_width.get(entity),
            style.font_slant.get(entity),
        ) {
            (None, None, None) => {}
            (weight, width, slant) => {
                text_style.set_font_style(FontStyle::new(
                    weight.unwrap_or_default().into(),
                    width.copied().unwrap_or_default().into(),
                    slant.copied().unwrap_or_default().into(),
                ));
            }
        }

        // Font Variations
        if let Some(coordinates) = style.font_variation_settings.get(entity) {
            let coordinates = coordinates.iter().map(|c| c.0).collect::<Vec<_>>();
            text_style
                .set_font_arguments(&FontArguments::new().set_variation_design_position(
                    VariationPosition { coordinates: &coordinates },
                ));
        }

        paragraph_builder.push_style(&text_style);
        style.text_range.insert(entity, *current..*current + text.len());
        paragraph_builder.add_text(text.as_str());
        *current += text.len();
    }

    let iter = LayoutChildIterator::new(tree, entity);
    for child in iter {
        if style.text_span.get(child).copied().unwrap_or_default() {
            add_block(style, tree, child, paragraph_builder, current);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::backend::BackendContext;
    use crate::context::{EventProxy, WindowState};
    use crate::events::{EventManager, ProxyEvent};
    use crate::systems::{animation_system, binding_system, style_system};
    use std::sync::{Arc, Mutex};
    use vizia_style::Property;

    fn paragraph_font_sizes(cx: &mut Context, entity: Entity) -> Vec<f32> {
        let paragraph =
            cx.text_context.text_paragraphs.get_mut(entity).expect("paragraph is built");
        paragraph.layout(400.0);
        let sizes =
            paragraph.get_fonts().into_iter().map(|info| info.font.size()).collect::<Vec<_>>();
        assert!(!sizes.is_empty(), "the paragraph must contain shaped font runs");
        sizes
    }

    /// A rich label whose lead text stays at 32 device pixels and whose changing span is at
    /// `logical_size` at a scale factor of 2.
    fn assert_span_runs(cx: &mut Context, name: &str, rich: Entity, logical_size: f32) {
        let sizes = paragraph_font_sizes(cx, rich);
        assert!(
            sizes.contains(&32.0) && sizes.contains(&(logical_size * 2.0)),
            "{name} spans at {logical_size}: {sizes:?}"
        );
        assert!(
            sizes.iter().all(|actual| *actual == 32.0 || *actual == logical_size * 2.0),
            "{name} runs at {logical_size}: {sizes:?}"
        );
    }

    #[test]
    fn parent_font_size_changes_reach_inherited_paragraph_fonts() {
        let mut cx = Context::default();
        let size = Signal::new(16.0f32);
        let mut inherited = Entity::null();
        let mut overridden = Entity::null();
        HStack::new(&mut cx, |cx| {
            HStack::new(cx, |cx| {
                inherited = Label::new(cx, "inherited").entity();
                overridden = Label::new(cx, "explicit").font_size(7.0).entity();
            });
        })
        .font_size(size);
        let sibling = Label::new(&mut cx, "sibling").font_size(9.0).entity();
        let mut backend = BackendContext::new(cx);
        backend.set_scale_factor(Entity::root(), 2.0);

        for logical_size in [16.0, 10.0, 16.0] {
            size.set(logical_size);
            binding_system(&mut backend.0);
            style_system(&mut backend.0);
            // `text_system` runs the walk itself; this one only exposes the set before it is consumed.
            text_invalidation_system(&mut backend.0);
            if logical_size == 10.0 {
                assert!(!backend.0.style.text_construction.contains(&sibling));
            }
            text_system(&mut backend.0);
            for actual in paragraph_font_sizes(&mut backend.0, inherited) {
                assert_eq!(actual, logical_size * 2.0, "inherited label at {logical_size}");
            }
            for actual in paragraph_font_sizes(&mut backend.0, overridden) {
                assert_eq!(actual, 14.0, "explicit font size at {logical_size}");
            }
            for actual in paragraph_font_sizes(&mut backend.0, sibling) {
                assert_eq!(actual, 18.0, "sibling font size at {logical_size}");
            }
            // An unchanged pass schedules no further text construction.
            style_system(&mut backend.0);
            assert!(backend.0.style.text_construction.is_empty());
        }
    }

    #[test]
    fn relative_font_weight_updates_after_inline_parent_changes() {
        let mut cx = Context::default();
        cx.add_stylesheet(".bolder { font-weight: bolder; }").unwrap();
        let weight = Signal::new(FontWeight(400));
        let mut relative = Entity::null();
        let mut inherited = Entity::null();
        VStack::new(&mut cx, |cx| {
            VStack::new(cx, |cx| {
                relative = Label::new(cx, "relative").class("bolder").entity();
                inherited = Label::new(cx, "inherited").entity();
            })
            .class("bolder");
        })
        .font_weight(weight);
        let mut backend = BackendContext::new(cx);

        for (parent, expected_relative, expected_inherited) in
            [(400, 900, 700), (700, 900, 900), (400, 900, 700)]
        {
            weight.set(FontWeight(parent));
            binding_system(&mut backend.0);
            style_system(&mut backend.0);
            assert_eq!(
                backend.0.style.resolved_font_weight(&backend.0.tree, relative),
                Some(FontWeight(expected_relative))
            );
            assert_eq!(
                backend.0.style.resolved_font_weight(&backend.0.tree, inherited),
                Some(FontWeight(expected_inherited))
            );
            text_invalidation_system(&mut backend.0);
            assert!(backend.0.style.text_construction.contains(&relative));
            assert!(backend.0.style.text_construction.contains(&inherited));
            text_system(&mut backend.0);
            assert!(backend.0.text_context.text_paragraphs.contains(relative));
            assert!(backend.0.text_context.text_paragraphs.contains(inherited));
        }
    }

    #[test]
    fn relative_font_weight_updates_after_shared_parent_changes() {
        let mut cx = Context::default();
        cx.add_stylesheet(
            ".base { font-weight: 400; } .base.heavy { font-weight: 700; }
             .bolder { font-weight: bolder; }",
        )
        .unwrap();
        let mut label = Entity::null();
        let parent = VStack::new(&mut cx, |cx| {
            label = Label::new(cx, "relative").class("bolder").entity();
        })
        .class("base")
        .entity();
        let mut backend = BackendContext::new(cx);

        for (heavy, expected) in [(false, 700), (true, 900), (false, 700)] {
            backend.0.style.set_class(&backend.0.tree, parent, "heavy", heavy);
            style_system(&mut backend.0);
            assert_eq!(
                backend.0.style.resolved_font_weight(&backend.0.tree, label),
                Some(FontWeight(expected))
            );
            text_invalidation_system(&mut backend.0);
            assert!(backend.0.style.text_construction.contains(&label));
            text_system(&mut backend.0);
            assert!(backend.0.text_context.text_paragraphs.contains(label));
        }
    }

    #[test]
    fn span_font_size_changes_reach_the_enclosing_rich_paragraph() {
        let mut cx = Context::default();
        let size = Signal::new(16.0f32);
        let quiet = std::cell::Cell::new(Entity::null());
        let flat = Label::rich(&mut cx, "lead", |cx| {
            TextSpan::new(cx, "span", |_| {}).font_size(size);
            quiet.set(TextSpan::new(cx, "quiet", |_| {}).entity());
        })
        .entity();
        let nested = Label::rich(&mut cx, "lead", |cx| {
            TextSpan::new(cx, "outer", |cx| {
                TextSpan::new(cx, "inner", |_| {});
            })
            .font_size(size);
        })
        .entity();
        let mut backend = BackendContext::new(cx);
        backend.set_scale_factor(Entity::root(), 2.0);
        // The first pass links the inline values of the whole tree.
        binding_system(&mut backend.0);
        style_system(&mut backend.0);
        text_system(&mut backend.0);

        for logical_size in [10.0, 16.0] {
            size.set(logical_size);
            binding_system(&mut backend.0);
            style_system(&mut backend.0);
            // `text_system` runs the walk itself; this one only exposes the set before it is consumed.
            text_invalidation_system(&mut backend.0);
            assert!(!backend.0.style.text_construction.contains(&quiet.get()));
            text_system(&mut backend.0);
            for (name, rich) in [("flat", flat), ("nested", nested)] {
                assert_span_runs(&mut backend.0, name, rich, logical_size);
            }
        }
    }

    #[test]
    fn displayed_spans_do_not_stop_the_paragraph_owner_lookup() {
        let mut cx = Context::default();
        let size = Signal::new(16.0f32);
        let own = std::cell::Cell::new(Entity::null());
        let intermediate = std::cell::Cell::new(Entity::null());
        let container = VStack::new(&mut cx, |cx| {
            own.set(
                Label::rich(cx, "lead", |cx| {
                    TextSpan::new(cx, "span", |_| {}).display(Display::Flex).font_size(size);
                })
                .entity(),
            );
            intermediate.set(
                Label::rich(cx, "lead", |cx| {
                    TextSpan::new(cx, "outer", |cx| {
                        TextSpan::new(cx, "inner", |_| {}).font_size(size);
                    })
                    .display(Display::Flex);
                })
                .entity(),
            );
        })
        .entity();
        let (own, intermediate) = (own.get(), intermediate.get());
        let mut backend = BackendContext::new(cx);
        backend.set_scale_factor(Entity::root(), 2.0);
        // The first pass links the inline values of the whole tree.
        binding_system(&mut backend.0);
        style_system(&mut backend.0);
        text_system(&mut backend.0);

        for logical_size in [10.0, 16.0] {
            size.set(logical_size);
            binding_system(&mut backend.0);
            style_system(&mut backend.0);
            // `text_system` runs the walk itself; this one only exposes the set before it is consumed.
            text_invalidation_system(&mut backend.0);
            // The walk ends at the rich label, whatever the spans below it display.
            assert!(!backend.0.style.text_construction.contains(&container));
            text_system(&mut backend.0);
            for (name, rich) in [("displayed span", own), ("displayed intermediate", intermediate)]
            {
                assert_span_runs(&mut backend.0, name, rich, logical_size);
            }
        }
    }

    #[test]
    fn a_stylesheet_change_on_a_displayed_span_reflows_the_rich_label() {
        let mut cx = Context::default();
        cx.add_stylesheet(".big { font-size: 30px; }").unwrap();
        let hidden = std::cell::Cell::new(Entity::null());
        let own = std::cell::Cell::new(Entity::null());
        let inner = std::cell::Cell::new(Entity::null());
        // Spans are `display: none` by default; this one is not.
        let control = Label::rich(&mut cx, "lead", |cx| {
            hidden.set(TextSpan::new(cx, "span", |_| {}).entity());
        })
        .entity();
        let displayed = Label::rich(&mut cx, "lead", |cx| {
            own.set(TextSpan::new(cx, "span", |_| {}).display(Display::Flex).entity());
        })
        .entity();
        // The outer span is displayed, so the inner one is nested below a displayed span.
        let nested = Label::rich(&mut cx, "lead", |cx| {
            TextSpan::new(cx, "outer", |cx| {
                inner.set(TextSpan::new(cx, "inner", |_| {}).entity());
            })
            .display(Display::Flex);
        })
        .entity();
        let mut backend = BackendContext::new(cx);
        style_system(&mut backend.0);
        text_system(&mut backend.0);

        // A class that a stylesheet rule matches, added to a span after the first frame.
        for span in [hidden.get(), own.get(), inner.get()] {
            backend.0.style.set_class(&backend.0.tree, span, "big", true);
        }
        style_system(&mut backend.0);
        text_system(&mut backend.0);

        let stale = [
            ("display: none span", control),
            ("displayed span", displayed),
            ("displayed outer span", nested),
        ]
        .into_iter()
        .filter_map(|(name, label)| {
            let sizes = paragraph_font_sizes(&mut backend.0, label);
            (!sizes.contains(&30.0)).then(|| format!("{name}: {sizes:?}"))
        })
        .collect::<Vec<_>>();
        assert!(stale.is_empty(), "labels whose runs are still at 16: {stale:?}");
    }

    #[test]
    fn a_direction_change_on_a_displayed_span_queues_the_rich_label() {
        let mut cx = Context::default();
        cx.add_stylesheet(".rtl { direction: rtl; }").unwrap();
        let hidden = std::cell::Cell::new(Entity::null());
        let own = std::cell::Cell::new(Entity::null());
        let inner = std::cell::Cell::new(Entity::null());
        let control = Label::rich(&mut cx, "lead", |cx| {
            hidden.set(TextSpan::new(cx, "span", |_| {}).entity());
        })
        .entity();
        let displayed = Label::rich(&mut cx, "lead", |cx| {
            own.set(TextSpan::new(cx, "span", |_| {}).display(Display::Flex).entity());
        })
        .entity();
        let nested = Label::rich(&mut cx, "lead", |cx| {
            TextSpan::new(cx, "outer", |cx| {
                inner.set(TextSpan::new(cx, "inner", |_| {}).entity());
            })
            .display(Display::Flex);
        })
        .entity();
        let mut backend = BackendContext::new(cx);
        style_system(&mut backend.0);
        text_system(&mut backend.0);

        for span in [hidden.get(), own.get(), inner.get()] {
            backend.0.style.set_class(&backend.0.tree, span, "rtl", true);
        }
        style_system(&mut backend.0);
        // `text_system` runs the walk itself; this one only exposes the set before it is consumed.
        text_invalidation_system(&mut backend.0);

        let missed = [
            ("display: none span", control),
            ("displayed span", displayed),
            ("displayed outer span", nested),
        ]
        .into_iter()
        .filter_map(|(name, label)| {
            (!backend.0.style.text_construction.contains(&label)).then_some(name)
        })
        .collect::<Vec<_>>();
        assert!(
            missed.is_empty(),
            "labels not queued after a span's direction changed: {missed:?}"
        );
    }

    #[test]
    fn a_stylesheet_change_on_a_hidden_view_only_queues_its_own_subtree() {
        let mut cx = Context::default();
        cx.add_stylesheet(".big { font-size: 30px; }").unwrap();
        let hidden = std::cell::Cell::new(Entity::null());
        let sibling = std::cell::Cell::new(Entity::null());
        let container = VStack::new(&mut cx, |cx| {
            hidden.set(Label::new(cx, "hidden").display(Display::None).entity());
            sibling.set(Label::new(cx, "sibling").entity());
        })
        .entity();
        let mut backend = BackendContext::new(cx);
        style_system(&mut backend.0);
        text_system(&mut backend.0);
        backend.0.style.set_class(&backend.0.tree, hidden.get(), "big", true);
        style_system(&mut backend.0);
        // `text_system` runs the walk itself; this one only exposes the set before it is consumed.
        text_invalidation_system(&mut backend.0);
        assert!(backend.0.style.text_construction.contains(&hidden.get()));
        // Only spans are shaped into another entity's paragraph.
        assert!(!backend.0.style.text_construction.contains(&container));
        assert!(!backend.0.style.text_construction.contains(&sibling.get()));
    }

    /// Whether the paragraph of `entity` paints any pixel in pure red.
    fn paragraph_paints_red(cx: &mut Context, entity: Entity) -> bool {
        let paragraph =
            cx.text_context.text_paragraphs.get_mut(entity).expect("paragraph is built");
        paragraph.layout(400.0);
        let mut surface =
            skia_safe::surfaces::raster_n32_premul((400, paragraph.height().ceil() as i32))
                .unwrap();
        paragraph.paint(surface.canvas(), (0.0, 0.0));
        let pixels = surface.peek_pixels().unwrap();
        let (width, height) = (pixels.width(), pixels.height());
        (0..height).any(|y| (0..width).any(|x| pixels.get_color((x, y)) == skia_safe::Color::RED))
    }

    #[test]
    fn a_stylesheet_background_change_on_a_span_rebuilds_the_rich_paragraph() {
        let mut cx = Context::default();
        cx.add_stylesheet(".marked { background-color: #ff0000; }").unwrap();
        let span = std::cell::Cell::new(Entity::null());
        let rich = Label::rich(&mut cx, "lead", |cx| {
            span.set(TextSpan::new(cx, "span", |_| {}).entity());
        })
        .entity();
        let mut backend = BackendContext::new(cx);
        style_system(&mut backend.0);
        text_system(&mut backend.0);
        assert!(!paragraph_paints_red(&mut backend.0, rich));

        for marked in [true, false] {
            backend.0.style.set_class(&backend.0.tree, span.get(), "marked", marked);
            style_system(&mut backend.0);
            text_system(&mut backend.0);
            assert_eq!(
                paragraph_paints_red(&mut backend.0, rich),
                marked,
                "span background with the class {}",
                if marked { "added" } else { "removed" }
            );
        }
    }

    #[test]
    fn a_stylesheet_background_change_outside_a_span_queues_no_paragraph() {
        let mut cx = Context::default();
        cx.add_stylesheet(".marked { background-color: #ff0000; }").unwrap();
        let label = std::cell::Cell::new(Entity::null());
        let container = VStack::new(&mut cx, |cx| {
            label.set(Label::new(cx, "label").entity());
        })
        .entity();
        let mut backend = BackendContext::new(cx);
        style_system(&mut backend.0);
        text_system(&mut backend.0);

        // A label draws its own background, so only a span's background is in a paragraph.
        for entity in [container, label.get()] {
            backend.0.style.set_class(&backend.0.tree, entity, "marked", true);
        }
        style_system(&mut backend.0);
        // `text_system` runs the walk itself; this one only exposes the set before it is consumed.
        text_invalidation_system(&mut backend.0);
        assert!(backend.0.style.text_construction.is_empty());
    }

    #[test]
    fn a_hover_background_change_on_a_large_tree_queues_no_paragraphs() {
        let mut cx = Context::default();
        cx.add_stylesheet(".row:hover { background-color: #ff0000; }").unwrap();
        let mut rows = Vec::new();
        VStack::new(&mut cx, |cx| {
            for _ in 0..100 {
                let row = HStack::new(cx, |cx| {
                    for _ in 0..3 {
                        Label::new(cx, "cell");
                    }
                })
                .class("row")
                .entity();
                rows.push(row);
            }
        });
        let mut backend = BackendContext::new(cx);
        style_system(&mut backend.0);
        text_system(&mut backend.0);

        for row in rows {
            backend.0.set_pseudo_class(row, PseudoClassFlags::HOVER, true);
        }
        style_system(&mut backend.0);
        // `text_system` runs the walk itself; this one only exposes the set before it is consumed.
        text_invalidation_system(&mut backend.0);
        assert_eq!(backend.0.style.text_construction.len(), 0, "entities queued by a hover");
    }

    #[test]
    fn a_bound_background_change_on_a_span_rebuilds_the_rich_paragraph() {
        let mut cx = Context::default();
        let color = Signal::new(Color::transparent());
        let rich = Label::rich(&mut cx, "lead", |cx| {
            TextSpan::new(cx, "span", |_| {}).background_color(color);
        })
        .entity();
        let mut backend = BackendContext::new(cx);
        // The first pass links the inline values of the whole tree.
        binding_system(&mut backend.0);
        style_system(&mut backend.0);
        text_system(&mut backend.0);
        assert!(!paragraph_paints_red(&mut backend.0, rich));

        for (value, red) in [(Color::rgb(255, 0, 0), true), (Color::transparent(), false)] {
            color.set(value);
            binding_system(&mut backend.0);
            style_system(&mut backend.0);
            text_system(&mut backend.0);
            assert_eq!(
                paragraph_paints_red(&mut backend.0, rich),
                red,
                "span background {value:?}"
            );
        }
    }

    #[test]
    fn a_bound_background_change_outside_a_span_queues_no_paragraph() {
        let mut cx = Context::default();
        let color = Signal::new(Color::transparent());
        VStack::new(&mut cx, |cx| {
            Label::new(cx, "label").background_color(color);
        })
        .background_color(color);
        let mut backend = BackendContext::new(cx);
        // The first pass links the inline values of the whole tree.
        binding_system(&mut backend.0);
        style_system(&mut backend.0);
        text_system(&mut backend.0);

        // A label draws its own background, so only a span's background is in a paragraph.
        color.set(Color::rgb(255, 0, 0));
        binding_system(&mut backend.0);
        style_system(&mut backend.0);
        // `text_system` runs the walk itself; this one only exposes the set before it is consumed.
        text_invalidation_system(&mut backend.0);
        assert!(backend.0.style.text_construction.is_empty());
    }

    fn red_background() -> AnimationBuilder<'static> {
        AnimationBuilder::new()
            .keyframe(0.0, |keyframe| keyframe.background_color(Color::rgb(255, 0, 0)))
            .keyframe(1.0, |keyframe| keyframe.background_color(Color::rgb(255, 0, 0)))
    }

    #[test]
    fn an_animated_background_on_a_span_rebuilds_the_rich_paragraph() {
        let mut cx = Context::default();
        let span = std::cell::Cell::new(Entity::null());
        let rich = Label::rich(&mut cx, "lead", |cx| {
            span.set(TextSpan::new(cx, "span", |_| {}).entity());
        })
        .entity();
        let red = cx.add_animation(red_background());
        let mut backend = BackendContext::new(cx);
        style_system(&mut backend.0);
        animation_system(&mut backend.0);
        text_system(&mut backend.0);
        assert!(!paragraph_paints_red(&mut backend.0, rich));

        backend.0.style.enqueue_animation(span.get(), red, Duration::from_secs(60), Duration::ZERO);
        // The frame order of the application loop: style, animations, then layout, which builds text.
        style_system(&mut backend.0);
        animation_system(&mut backend.0);
        text_system(&mut backend.0);
        assert!(paragraph_paints_red(&mut backend.0, rich));
    }

    #[test]
    fn an_animated_background_outside_a_span_queues_no_paragraph() {
        let mut cx = Context::default();
        let label = std::cell::Cell::new(Entity::null());
        let container = VStack::new(&mut cx, |cx| {
            label.set(Label::new(cx, "label").entity());
        })
        .entity();
        let red = cx.add_animation(red_background());
        let mut backend = BackendContext::new(cx);
        style_system(&mut backend.0);
        animation_system(&mut backend.0);
        text_system(&mut backend.0);

        for entity in [container, label.get()] {
            backend.0.style.enqueue_animation(entity, red, Duration::from_secs(60), Duration::ZERO);
        }
        style_system(&mut backend.0);
        animation_system(&mut backend.0);
        // `text_system` runs the walk itself; this one only exposes the set before it is consumed.
        text_invalidation_system(&mut backend.0);
        assert!(backend.0.style.text_construction.is_empty());
    }

    /// Where the first line of the paragraph of `entity` starts, laid out 400 pixels wide.
    fn first_line_left(cx: &mut Context, entity: Entity) -> f64 {
        let paragraph =
            cx.text_context.text_paragraphs.get_mut(entity).expect("paragraph is built");
        paragraph.layout(400.0);
        paragraph.get_line_metrics()[0].left
    }

    #[test]
    fn a_stylesheet_alignment_change_reflows_the_label() {
        let mut cx = Context::default();
        cx.add_stylesheet(".end { alignment: right; }").unwrap();
        let label = Label::new(&mut cx, "label").entity();
        let mut backend = BackendContext::new(cx);
        style_system(&mut backend.0);
        text_system(&mut backend.0);

        for end in [true, false] {
            backend.0.style.set_class(&backend.0.tree, label, "end", end);
            style_system(&mut backend.0);
            text_system(&mut backend.0);
            let left = first_line_left(&mut backend.0, label);
            assert_eq!(left > 0.0, end, "line starts at {left} with right alignment set to {end}");
        }
    }

    #[test]
    fn a_bound_alignment_change_reflows_the_label() {
        let mut cx = Context::default();
        let alignment = Signal::new(Alignment::Left);
        let label = Label::new(&mut cx, "label").alignment(alignment).entity();
        let mut backend = BackendContext::new(cx);
        // The first pass links the inline values of the whole tree.
        binding_system(&mut backend.0);
        style_system(&mut backend.0);
        text_system(&mut backend.0);

        for (value, end) in [(Alignment::Right, true), (Alignment::Left, false)] {
            alignment.set(value);
            binding_system(&mut backend.0);
            style_system(&mut backend.0);
            text_system(&mut backend.0);
            let left = first_line_left(&mut backend.0, label);
            assert_eq!(left > 0.0, end, "line starts at {left} with {value:?} alignment");
        }
    }

    #[test]
    fn a_stylesheet_alignment_change_on_a_view_without_text_queues_no_paragraph() {
        let mut cx = Context::default();
        cx.add_stylesheet(".end { alignment: right; }").unwrap();
        let container = VStack::new(&mut cx, |cx| {
            Label::new(cx, "label");
        })
        .entity();
        let mut backend = BackendContext::new(cx);
        style_system(&mut backend.0);
        text_system(&mut backend.0);

        // Alignment isn't inherited, so only the paragraph of the view itself reads it.
        backend.0.style.set_class(&backend.0.tree, container, "end", true);
        style_system(&mut backend.0);
        // `text_system` runs the walk itself; this one only exposes the set before it is consumed.
        text_invalidation_system(&mut backend.0);
        assert!(backend.0.style.text_construction.is_empty());
    }

    #[test]
    fn a_bound_alignment_change_on_a_view_without_text_queues_no_paragraph() {
        let mut cx = Context::default();
        let alignment = Signal::new(Alignment::Left);
        VStack::new(&mut cx, |cx| {
            Label::new(cx, "label");
        })
        .alignment(alignment);
        let mut backend = BackendContext::new(cx);
        // The first pass links the inline values of the whole tree.
        binding_system(&mut backend.0);
        style_system(&mut backend.0);
        text_system(&mut backend.0);

        // Alignment isn't inherited, so only the paragraph of the view itself reads it.
        alignment.set(Alignment::Right);
        binding_system(&mut backend.0);
        style_system(&mut backend.0);
        // `text_system` runs the walk itself; this one only exposes the set before it is consumed.
        text_invalidation_system(&mut backend.0);
        assert!(backend.0.style.text_construction.is_empty());
    }

    #[test]
    fn a_bound_direction_change_reflows_the_label_and_the_labels_below_it() {
        let mut cx = Context::default();
        let direction = Signal::new(Direction::LeftToRight);
        let own = Label::new(&mut cx, "label").direction(direction).entity();
        let child = std::cell::Cell::new(Entity::null());
        VStack::new(&mut cx, |cx| {
            child.set(Label::new(cx, "label").entity());
        })
        .direction(direction);
        let mut backend = BackendContext::new(cx);
        // The first pass links the inline values of the whole tree.
        binding_system(&mut backend.0);
        style_system(&mut backend.0);
        text_system(&mut backend.0);

        for (value, rtl) in [(Direction::RightToLeft, true), (Direction::LeftToRight, false)] {
            direction.set(value);
            binding_system(&mut backend.0);
            style_system(&mut backend.0);
            text_system(&mut backend.0);
            for (name, label) in [("own", own), ("child", child.get())] {
                let left = first_line_left(&mut backend.0, label);
                assert_eq!(left > 0.0, rtl, "{name} line starts at {left} with {value:?}");
            }
        }
    }

    #[test]
    fn animated_span_font_size_reaches_the_enclosing_rich_paragraph() {
        let mut cx = Context::default();
        let hidden = std::cell::Cell::new(Entity::null());
        let rich = Label::rich(&mut cx, "lead", |cx| {
            hidden.set(TextSpan::new(cx, "span", |_| {}).entity());
        })
        .entity();
        let shrink = cx.add_animation(
            AnimationBuilder::new()
                .keyframe(0.0, |keyframe| keyframe.font_size(10.0))
                .keyframe(1.0, |keyframe| keyframe.font_size(10.0)),
        );
        let mut backend = BackendContext::new(cx);
        backend.set_scale_factor(Entity::root(), 2.0);
        // The first frame builds the paragraph before the animation starts.
        binding_system(&mut backend.0);
        style_system(&mut backend.0);
        animation_system(&mut backend.0);
        text_system(&mut backend.0);
        assert!(paragraph_font_sizes(&mut backend.0, rich).iter().all(|actual| *actual == 32.0));

        backend.0.style.enqueue_animation(
            hidden.get(),
            shrink,
            Duration::from_secs(60),
            Duration::ZERO,
        );
        // The frame order of the application loop: style, animations, then layout, which builds text.
        style_system(&mut backend.0);
        animation_system(&mut backend.0);
        text_system(&mut backend.0);
        assert_span_runs(&mut backend.0, "animated span", rich, 10.0);
    }

    // A frame in the order of the application loops: binding, style, animation, then text.
    fn frame(cx: &mut Context) {
        binding_system(cx);
        style_system(cx);
        animation_system(cx);
        text_system(cx);
    }

    #[test]
    fn an_animated_font_size_reaches_inherited_labels() {
        let mut cx = Context::default();
        let label = std::cell::Cell::new(Entity::null());
        let container = VStack::new(&mut cx, |cx| {
            label.set(Label::new(cx, "inherited").entity());
        })
        .entity();
        let shrink = cx.add_animation(
            AnimationBuilder::new()
                .keyframe(0.0, |keyframe| keyframe.font_size(10.0))
                .keyframe(1.0, |keyframe| keyframe.font_size(10.0)),
        );
        let mut backend = BackendContext::new(cx);
        backend.set_scale_factor(Entity::root(), 2.0);
        frame(&mut backend.0);
        assert_eq!(paragraph_font_sizes(&mut backend.0, label.get()), [32.0]);

        backend.0.style.enqueue_animation(
            container,
            shrink,
            Duration::from_secs(60),
            Duration::ZERO,
        );
        frame(&mut backend.0);
        // The container is now at 10 logical pixels, so the label that inherits it is at 20.
        assert_eq!(paragraph_font_sizes(&mut backend.0, label.get()), [20.0]);
    }

    #[test]
    fn a_signal_font_size_reaches_inherited_labels() {
        let mut cx = Context::default();
        let size = Signal::new(16.0f32);
        let label = std::cell::Cell::new(Entity::null());
        VStack::new(&mut cx, |cx| {
            label.set(Label::new(cx, "inherited").entity());
        })
        .font_size(size);
        let mut backend = BackendContext::new(cx);
        backend.set_scale_factor(Entity::root(), 2.0);
        frame(&mut backend.0);
        assert_eq!(paragraph_font_sizes(&mut backend.0, label.get()), [32.0]);

        size.set(10.0);
        frame(&mut backend.0);
        assert_eq!(paragraph_font_sizes(&mut backend.0, label.get()), [20.0]);
    }

    #[test]
    fn an_animated_font_size_reaches_nested_labels_but_not_explicit_ones() {
        let mut cx = Context::default();
        let nested = std::cell::Cell::new(Entity::null());
        let explicit = std::cell::Cell::new(Entity::null());
        let container = VStack::new(&mut cx, |cx| {
            HStack::new(cx, |cx| {
                nested.set(Label::new(cx, "nested").entity());
            });
            explicit.set(Label::new(cx, "explicit").font_size(7.0).entity());
        })
        .entity();
        let shrink = cx.add_animation(
            AnimationBuilder::new()
                .keyframe(0.0, |keyframe| keyframe.font_size(10.0))
                .keyframe(1.0, |keyframe| keyframe.font_size(10.0)),
        );
        let mut backend = BackendContext::new(cx);
        backend.set_scale_factor(Entity::root(), 2.0);
        frame(&mut backend.0);

        backend.0.style.enqueue_animation(
            container,
            shrink,
            Duration::from_secs(60),
            Duration::ZERO,
        );
        frame(&mut backend.0);
        assert_eq!(paragraph_font_sizes(&mut backend.0, nested.get()), [20.0]);
        assert_eq!(paragraph_font_sizes(&mut backend.0, explicit.get()), [14.0]);
    }

    #[test]
    fn inherited_labels_return_to_the_stored_font_size_when_an_animation_ends() {
        let mut cx = Context::default();
        let label = std::cell::Cell::new(Entity::null());
        let sibling = std::cell::Cell::new(Entity::null());
        let container = VStack::new(&mut cx, |cx| {
            label.set(Label::new(cx, "inherited").entity());
        })
        .font_size(16.0)
        .entity();
        sibling.set(Label::new(&mut cx, "sibling").entity());
        let to_size = |cx: &mut Context, size: f32| {
            cx.add_animation(
                AnimationBuilder::new()
                    .keyframe(0.0, |keyframe| keyframe.font_size(size))
                    .keyframe(1.0, |keyframe| keyframe.font_size(size)),
            )
        };
        let shrink = to_size(&mut cx, 10.0);
        let grow = to_size(&mut cx, 12.0);
        let mut backend = BackendContext::new(cx);
        frame(&mut backend.0);
        let resolved = |cx: &Context| {
            cx.style
                .font_size
                .get_resolved(label.get(), &cx.style.custom_font_size_props)
                .and_then(|size| size.0.to_px())
        };

        // The container's animation ends at once, while another one keeps running beside it.
        backend.0.style.enqueue_animation(
            container,
            shrink,
            Duration::from_nanos(1),
            Duration::ZERO,
        );
        backend.0.style.enqueue_animation(
            sibling.get(),
            grow,
            Duration::from_secs(60),
            Duration::ZERO,
        );
        frame(&mut backend.0);
        assert_eq!(resolved(&backend.0), Some(10.0));

        frame(&mut backend.0);
        assert_eq!(resolved(&backend.0), Some(16.0));
    }

    /// A container and a label beside it, both at 16 logical pixels, with an animation to 10 that
    /// ends as soon as it starts, and the label inheriting the container's size.
    fn ending_animation() -> (BackendContext, Entity, Entity, Entity) {
        let mut cx = Context::default();
        let inherited = std::cell::Cell::new(Entity::null());
        let container = VStack::new(&mut cx, |cx| {
            inherited.set(Label::new(cx, "inherited").entity());
        })
        .font_size(16.0)
        .entity();
        let animated = Label::new(&mut cx, "animated").font_size(16.0).entity();
        let shrink = cx.add_animation(
            AnimationBuilder::new()
                .keyframe(0.0, |keyframe| keyframe.font_size(10.0))
                .keyframe(1.0, |keyframe| keyframe.font_size(10.0)),
        );
        let mut backend = BackendContext::new(cx);
        backend.set_scale_factor(Entity::root(), 2.0);
        frame(&mut backend.0);
        for entity in [container, animated] {
            backend.0.style.enqueue_animation(
                entity,
                shrink,
                Duration::from_nanos(1),
                Duration::ZERO,
            );
        }
        (backend, container, inherited.get(), animated)
    }

    #[test]
    fn paragraphs_are_rebuilt_when_an_animation_ends() {
        let (mut backend, _, inherited, animated) = ending_animation();
        frame(&mut backend.0);
        assert_eq!(paragraph_font_sizes(&mut backend.0, inherited), [20.0]);
        assert_eq!(paragraph_font_sizes(&mut backend.0, animated), [20.0]);

        frame(&mut backend.0);
        assert_eq!(paragraph_font_sizes(&mut backend.0, inherited), [32.0]);
        assert_eq!(paragraph_font_sizes(&mut backend.0, animated), [32.0]);
    }

    #[test]
    fn an_ended_animation_leaves_nothing_for_later_inheritance_passes() {
        let (mut backend, _, inherited, _) = ending_animation();
        frame(&mut backend.0);
        frame(&mut backend.0);

        // Adding a view reruns inheritance over the whole tree.
        Label::new(&mut backend.0, "unrelated");
        binding_system(&mut backend.0);
        style_system(&mut backend.0);
        assert!(!backend.0.style.text_construction.contains(&inherited));
    }

    fn paragraph_extent(cx: &mut Context, entity: Entity) -> (f32, f32) {
        let paragraph =
            cx.text_context.text_paragraphs.get_mut(entity).expect("paragraph is built");
        paragraph.layout(400.0);
        (paragraph.max_intrinsic_width(), paragraph.height())
    }

    /// Plays an animation holding `property` on a container, and checks that a label inheriting it
    /// lays out like a label that sets the same value itself.
    fn assert_animated_property_reaches_inherited_labels(
        property: Property<'static>,
        set: impl FnOnce(&mut Context, Entity),
    ) {
        let mut cx = Context::default();
        let label = std::cell::Cell::new(Entity::null());
        let container = VStack::new(&mut cx, |cx| {
            label.set(Label::new(cx, "inherited").entity());
        })
        .entity();
        let reference = Label::new(&mut cx, "inherited").entity();
        set(&mut cx, reference);
        let animation = cx.add_animation(AnimationBuilder::new());
        for time in [0.0, 1.0] {
            cx.style.add_keyframe(animation, time, std::slice::from_ref(&property));
        }
        let mut backend = BackendContext::new(cx);
        backend.set_scale_factor(Entity::root(), 2.0);
        frame(&mut backend.0);
        assert_ne!(
            paragraph_extent(&mut backend.0, label.get()),
            paragraph_extent(&mut backend.0, reference),
            "{property:?} must change the label's extent"
        );

        backend.0.style.enqueue_animation(
            container,
            animation,
            Duration::from_secs(60),
            Duration::ZERO,
        );
        frame(&mut backend.0);
        assert_eq!(
            paragraph_extent(&mut backend.0, label.get()),
            paragraph_extent(&mut backend.0, reference),
            "{property:?}"
        );
    }

    #[test]
    fn an_animated_letter_spacing_reaches_inherited_labels() {
        let spacing = LetterSpacing::Length(Length::px(4.0));
        assert_animated_property_reaches_inherited_labels(
            Property::LetterSpacing(spacing.clone()),
            |cx, reference| cx.style.letter_spacing.insert(reference, spacing),
        );
    }

    #[test]
    fn an_animated_line_height_reaches_inherited_labels() {
        let height = LineHeight::Number(3.0);
        assert_animated_property_reaches_inherited_labels(
            Property::LineHeight(height.clone()),
            |cx, reference| cx.style.line_height.insert(reference, height),
        );
    }

    #[test]
    fn text_free_trees_skip_the_inherited_text_walk() {
        let mut cx = Context::default();
        let size = Signal::new(16.0f32);
        let mut leaf = Entity::null();
        let container = HStack::new(&mut cx, |cx| {
            VStack::new(cx, |cx| {
                leaf = Element::new(cx).entity();
            });
        })
        .font_size(size)
        .entity();
        let mut backend = BackendContext::new(cx);
        // The first pass links the inline values of the whole tree.
        binding_system(&mut backend.0);
        style_system(&mut backend.0);
        text_system(&mut backend.0);

        for logical_size in [10.0, 16.0, 12.0] {
            // The layout pass clears this set each frame. The walk marks it too, so it shows whether
            // the walk ran.
            backend.0.style.text_layout.clear();
            size.set(logical_size);
            binding_system(&mut backend.0);
            style_system(&mut backend.0);
            text_system(&mut backend.0);
            assert!(backend.0.style.text_layout.contains(&container));
            assert!(
                !backend.0.style.text_layout.contains(&leaf),
                "a text-free tree has no paragraph to rebuild below the container"
            );
            assert!(
                backend.0.style.text_construction.is_empty(),
                "marks left after a text-free frame: {:?}",
                backend.0.style.text_construction
            );
        }
    }

    #[test]
    fn text_free_frames_do_not_pile_up_text_construction_marks() {
        let mut cx = Context::default();
        let rebuild = Signal::new(0u32);
        Binding::new(&mut cx, rebuild, |cx| {
            Element::new(cx).font_size(12.0);
        });
        let mut backend = BackendContext::new(cx);
        let frames = 8;
        for frame in 1..=frames {
            rebuild.set(frame);
            binding_system(&mut backend.0);
            style_system(&mut backend.0);
            text_system(&mut backend.0);
        }

        let marks = &backend.0.style.text_construction;
        let removed =
            marks.iter().filter(|entity| !backend.0.entity_manager.is_alive(**entity)).count();
        assert!(
            marks.is_empty(),
            "{} marks left after {frames} text-free frames, {removed} of them on removed views",
            marks.len()
        );
    }

    #[test]
    fn the_first_frame_with_text_only_walks_its_own_marks() {
        let mut cx = Context::default();
        let size = Signal::new(16.0f32);
        let mut leaf = Entity::null();
        let container = HStack::new(&mut cx, |cx| {
            leaf = Element::new(cx).entity();
        })
        .font_size(size)
        .entity();
        let mut backend = BackendContext::new(cx);
        backend.set_scale_factor(Entity::root(), 2.0);
        binding_system(&mut backend.0);
        style_system(&mut backend.0);
        text_system(&mut backend.0);

        // Text-free frames that change the container's font size.
        for logical_size in [10.0, 12.0] {
            size.set(logical_size);
            binding_system(&mut backend.0);
            style_system(&mut backend.0);
            text_system(&mut backend.0);
        }

        // The first text arrives below the container, which does not change in this frame.
        let mut label = Entity::null();
        backend.0.with_current(container, |cx| label = Label::new(cx, "late").entity());
        binding_system(&mut backend.0);
        style_system(&mut backend.0);
        // `text_system` runs the walk itself; this one only exposes the set before it is consumed.
        text_invalidation_system(&mut backend.0);
        let marks = &backend.0.style.text_construction;
        assert!(marks.contains(&label), "the late label marks itself: {marks:?}");
        assert!(
            !marks.contains(&container) && !marks.contains(&leaf),
            "a text-free frame's marks reached the first frame with text: {marks:?}"
        );
        text_system(&mut backend.0);
        for actual in paragraph_font_sizes(&mut backend.0, label) {
            assert_eq!(actual, 24.0, "the late label at the container's current font size");
        }
    }

    /// Runs a frame up to layout.
    fn layout_frame(backend: &mut BackendContext) {
        binding_system(&mut backend.0);
        backend.process_style_updates();
        backend.process_visual_updates();
    }

    /// `cx` in a 400x200 window.
    fn windowed(cx: Context) -> BackendContext {
        let mut backend = BackendContext::new(cx);
        backend.0.windows.insert(Entity::root(), WindowState::default());
        backend.set_window_size(Entity::root(), 400.0, 200.0);
        backend
    }

    /// Where the paragraph of `label` puts the text at `range`, in window coordinates.
    fn text_bounds(cx: &Context, label: Entity, range: std::ops::Range<usize>) -> BoundingBox {
        let paragraph = cx.text_context.text_paragraphs.get(label).expect("paragraph is built");
        let rect =
            paragraph.get_rects_for_range(range, RectHeightStyle::Tight, RectWidthStyle::Tight)[0]
                .rect;
        let label = cx.cache.get_bounds(label);
        BoundingBox::from_min_max(
            label.x + rect.left,
            label.y + rect.top,
            label.x + rect.right,
            label.y + rect.bottom,
        )
    }

    #[test]
    fn a_span_is_hovered_where_its_text_is_after_its_label_moves() {
        let mut cx = Context::default();
        let space = Signal::new(Pixels(20.0));
        let span = std::cell::Cell::new(Entity::null());
        Element::new(&mut cx).height(space);
        let label = Label::rich(&mut cx, "lead", |cx| {
            span.set(
                TextSpan::new(cx, "span", |_| {}).pointer_events(PointerEvents::Auto).entity(),
            );
        })
        .entity();
        let mut backend = windowed(cx);
        let mut surface = skia_safe::surfaces::raster_n32_premul((400, 200)).unwrap();
        let mut dirty = skia_safe::surfaces::raster_n32_premul((400, 200)).unwrap();

        for height in [20.0, 100.0, 60.0] {
            space.set(Pixels(height));
            layout_frame(&mut backend);
            assert!(backend.draw(Entity::root(), &mut surface, &mut dirty));

            let cx = &mut backend.0;
            let text = text_bounds(cx, label, 4..8);
            assert_eq!(cx.cache.get_bounds(label).y, height);
            (cx.mouse.cursor_x, cx.mouse.cursor_y) = text.center();
            crate::systems::hover_system(cx, Entity::root());
            assert_eq!(cx.hovered, span.get(), "below {height}px, the span is at {text:?}");
        }
    }

    /// Keeps the events sent to it for the test to pass on.
    struct ProxyLog(Arc<Mutex<Vec<ProxyEvent>>>);

    impl EventProxy for ProxyLog {
        fn send(&self, event: ProxyEvent) -> Result<(), ()> {
            self.0.lock().unwrap().push(event);
            Ok(())
        }

        fn make_clone(&self) -> Box<dyn EventProxy> {
            Box::new(ProxyLog(self.0.clone()))
        }
    }

    #[test]
    fn hover_leaves_a_span_that_moves_away_from_a_still_cursor() {
        for change in ["the label moves", "the label gains padding"] {
            let mut cx = Context::default();
            let space = Signal::new(Pixels(20.0));
            let padding = Signal::new(Pixels(0.0));
            let span = std::cell::Cell::new(Entity::null());
            Element::new(&mut cx).height(space);
            // The fixed size keeps the label's bounds the same when its padding changes.
            let label = Label::rich(&mut cx, "lead", |cx| {
                span.set(
                    TextSpan::new(cx, "span", |_| {}).pointer_events(PointerEvents::Auto).entity(),
                );
            })
            .size(Pixels(90.0))
            .padding_top(padding)
            .entity();
            let mut backend = windowed(cx);
            let sent = Arc::new(Mutex::new(Vec::new()));
            backend.set_event_proxy(Box::new(ProxyLog(sent.clone())));

            layout_frame(&mut backend);
            let cx = &mut backend.0;
            (cx.mouse.cursor_x, cx.mouse.cursor_y) = cx.cache.get_bounds(span.get()).center();
            crate::systems::hover_system(cx, Entity::root());
            assert_eq!(cx.hovered, span.get());

            // Laying the text out again in the same place asks for nothing.
            sent.lock().unwrap().clear();
            cx.style.needs_text_layout(label);
            layout_frame(&mut backend);
            assert_eq!(sent.lock().unwrap().len(), 0, "events sent before {change}");

            match change {
                "the label moves" => space.set(Pixels(60.0)),
                _ => padding.set(Pixels(40.0)),
            }
            layout_frame(&mut backend);
            for event in std::mem::take(&mut *sent.lock().unwrap()) {
                backend.send_event(event.into_event());
            }
            EventManager::new().flush_events(&mut backend.0, |_| {});
            assert_ne!(backend.0.hovered, span.get(), "{change}");
        }
    }

    #[test]
    fn a_span_with_its_own_clip_is_clipped_where_its_text_is() {
        let mut cx = Context::default();
        let space = Signal::new(Pixels(20.0));
        let span = std::cell::Cell::new(Entity::null());
        Element::new(&mut cx).height(space);
        Label::rich(&mut cx, "lead", |cx| {
            span.set(TextSpan::new(cx, "span", |_| {}).overflow(Overflow::Hidden).entity());
        });
        let mut backend = windowed(cx);

        for height in [20.0, 100.0, 60.0] {
            space.set(Pixels(height));
            layout_frame(&mut backend);

            let cache = &backend.0.cache;
            let clip = cache.clip_path.get(span.get()).cloned().flatten().expect("the span clips");
            let bounds = cache.get_bounds(span.get());
            assert_eq!(*clip.bounds(), skia_safe::Rect::from(bounds), "below {height}px");
        }
    }

    #[test]
    fn a_span_with_its_own_transform_is_transformed_around_its_text() {
        let mut wrong = Vec::new();
        // How far each moves the middle of the span down, in heights of the span.
        for (transform, down) in
            [("scale: 2", 0.0), ("rotate: 45deg", 0.0), ("translate: 0px 100%", 1.0)]
        {
            let mut cx = Context::default();
            cx.add_stylesheet(crate::util::CSS::from_string(&format!(
                "text-span {{ overflow: hidden; {transform}; }}"
            )))
            .unwrap();
            let space = Signal::new(Pixels(40.0));
            let size = Signal::new(16.0f32);
            let span = std::cell::Cell::new(Entity::null());
            Element::new(&mut cx).height(space);
            Label::rich(&mut cx, "lead", |cx| {
                span.set(TextSpan::new(cx, "span", |_| {}).entity());
            })
            .font_size(size);
            let mut backend = windowed(cx);

            for frame in ["first frame", "label moves", "text grows"] {
                match frame {
                    "label moves" => space.set(Pixels(100.0)),
                    "text grows" => size.set(24.0),
                    _ => {}
                }
                layout_frame(&mut backend);

                let cx = &backend.0;
                let span = span.get();
                let bounds = cx.cache.get_bounds(span);
                let (x, y) = bounds.center();
                let middle = cx.cache.absolute_transform(&cx.tree, span).map_point((x, y));
                let clip = cx.cache.clip_path.get(span).cloned().flatten().expect("the span clips");
                for (name, at) in [("transform", middle), ("clip", clip.bounds().center())] {
                    let off = (at.x - x).hypot(at.y - y - down * bounds.h);
                    if off > 0.01 {
                        wrong.push(format!("{transform}, {frame}: the {name} is off by {off}"));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn text_starts_inside_the_padding_and_follows_the_alignment() {
        let mut cx = Context::default();
        let label = Label::new(&mut cx, "text")
            .padding_left(Pixels(30.0))
            .padding_top(Pixels(16.0))
            .padding_right(Pixels(12.0))
            .padding_bottom(Pixels(20.0))
            .entity();
        text_system(&mut cx);
        let paragraph = cx.text_context.text_paragraphs.get_mut(label).expect("paragraph is built");
        paragraph.layout(100.0);
        let height = paragraph.height();
        let bounds = BoundingBox { x: 10.25, y: 20.25, w: 200.0, h: 190.0 };

        // The paddings leave 36 to 190 at a scale factor of 1, and 52 to 170 at 2. The bounds start
        // a quarter of a pixel off, and the text starts on a whole one.
        for (scale, direction, alignment, x, y) in [
            (1.0, Direction::LeftToRight, Alignment::TopRight, 40.0, 36.0),
            (1.0, Direction::LeftToRight, Alignment::Center, 40.0, 113.0 - height / 2.0),
            (1.0, Direction::LeftToRight, Alignment::BottomLeft, 40.0, 190.0 - height),
            (1.0, Direction::RightToLeft, Alignment::TopLeft, 22.0, 36.0),
            (2.0, Direction::LeftToRight, Alignment::TopLeft, 70.0, 52.0),
            (2.0, Direction::RightToLeft, Alignment::BottomRight, 34.0, 170.0 - height),
        ] {
            cx.style.set_scale_factor(Entity::root(), scale);
            cx.style.direction.insert(label, direction);
            cx.style.alignment.insert(label, alignment);
            assert_eq!(
                text_origin(&cx.style, label, bounds, paragraph),
                (x, (y + 0.25).round()),
                "{direction:?}, {alignment:?} at {scale}x"
            );
        }
    }

    #[test]
    fn a_span_is_bounded_and_hovered_where_its_text_is_painted() {
        const CSS: &str = "label { width: 200px; height: 90px; }
            text-span { background-color: #0000ff; }
            .left { padding-left: 30px; }
            .top { padding-top: 16px; }
            .right { padding-right: 30px; alignment: top-right; }
            .bottom { padding-bottom: 20px; alignment: bottom-left; }
            .center { alignment: center; }
            .end { alignment: bottom-right; }
            .rtl { direction: rtl; }
            .rtl-left { direction: rtl; padding-left: 30px; }
            .rtl-right { direction: rtl; padding-right: 30px; }
            .auto { width: auto; height: auto; padding: 16px 10px 4px 30px; }";
        // The fixed size makes most of these change where the text is and not the label's bounds.
        const CLASSES: [&str; 11] = [
            "plain",
            "left",
            "top",
            "right",
            "bottom",
            "center",
            "end",
            "rtl",
            "rtl-left",
            "rtl-right",
            "auto",
        ];

        let mut wrong = Vec::new();
        for scale in [1.0, 1.5] {
            let mut cx = Context::default();
            cx.add_stylesheet(CSS).unwrap();
            cx.style.set_scale_factor(Entity::root(), scale);
            let current = Signal::new("");
            let span = std::cell::Cell::new(Entity::null());
            let mut label = Label::rich(&mut cx, "lead ", |cx| {
                span.set(
                    TextSpan::new(cx, "span", |_| {}).pointer_events(PointerEvents::Auto).entity(),
                );
            });
            for class in CLASSES {
                label = label.toggle_class(class, current.map(move |current| *current == class));
            }
            let mut backend = windowed(cx);
            let mut surface = skia_safe::surfaces::raster_n32_premul((400, 200)).unwrap();
            let mut dirty = skia_safe::surfaces::raster_n32_premul((400, 200)).unwrap();

            for class in CLASSES {
                current.set(class);
                layout_frame(&mut backend);
                assert!(backend.draw(Entity::root(), &mut surface, &mut dirty));

                // The span's background is painted behind its text.
                let pixels = surface.peek_pixels().unwrap();
                let painted = (0..200)
                    .flat_map(|y| (0..400).map(move |x| (x, y)))
                    .filter(|&at| pixels.get_color(at) == skia_safe::Color::BLUE)
                    .map(|(x, y)| BoundingBox { x: x as f32, y: y as f32, w: 1.0, h: 1.0 })
                    .reduce(|a, b| a.union(&b))
                    .expect("the span is painted");

                let cx = &mut backend.0;
                let bounds = cx.cache.get_bounds(span.get());
                (cx.mouse.cursor_x, cx.mouse.cursor_y) = painted.center();
                crate::systems::hover_system(cx, Entity::root());
                let hit = cx.hovered == span.get();
                let off = [
                    bounds.x - painted.x,
                    bounds.y - painted.y,
                    bounds.right() - painted.right(),
                    bounds.bottom() - painted.bottom(),
                ];
                if !hit || off.iter().any(|off| off.abs() > 1.0) {
                    wrong.push(format!(
                        "{class} at {scale}x: painted {painted:?}, bounds {bounds:?}, hit: {hit}"
                    ));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_displayed_span_behaves_like_a_hidden_one() {
        let mut cx = Context::default();
        let size = Signal::new(16.0f32);
        let width = Signal::new(Units::Auto);
        let mut label = |display| {
            let span = std::cell::Cell::new(Entity::null());
            let label = Label::rich(&mut cx, "lead", |cx| {
                let handle = TextSpan::new(cx, "span", |_| {})
                    .background_color(Color::rgb(255, 220, 0))
                    .pointer_events(PointerEvents::Auto)
                    .width(width)
                    .display(display);
                span.set(handle.entity());
            })
            .font_size(size)
            .width(Auto)
            .entity();
            (label, span.get())
        };
        let control = label(Display::None);
        let displayed = label(Display::Flex);
        let mut backend = windowed(cx);
        let mut surface = skia_safe::surfaces::raster_n32_premul((400, 200)).unwrap();
        let mut dirty = skia_safe::surfaces::raster_n32_premul((400, 200)).unwrap();

        // The first build, a change that rebuilds the paragraphs, and one that only lays out again.
        for frame in ["first frame", "font size change", "width change"] {
            match frame {
                "font size change" => size.set(10.0),
                "width change" => width.set(Pixels(80.0)),
                _ => {}
            }
            layout_frame(&mut backend);
            assert!(backend.draw(Entity::root(), &mut surface, &mut dirty));

            let cx = &mut backend.0;
            let mut wrong = Vec::new();
            for (name, (label, span)) in [("hidden", control), ("displayed", displayed)] {
                let range = cx.style.text_range.get(span).cloned();
                let bounds = cx.cache.get_bounds(span);
                let text = text_bounds(cx, label, 4..8);
                (cx.mouse.cursor_x, cx.mouse.cursor_y) = text.center();
                crate::systems::hover_system(cx, Entity::root());
                let hit = if cx.hovered == span { "the span" } else { "not the span" };
                if range != Some(4..8) || bounds != text || cx.hovered != span {
                    wrong.push(format!(
                        "{name} span: range {range:?}, bounds {bounds:?}, text {text:?}, hits {hit}"
                    ));
                }
            }

            let [control, displayed] = [control, displayed].map(|(label, _)| label);
            let (above, below) = (cx.cache.get_bounds(control), cx.cache.get_bounds(displayed));
            if (above.w, above.h) != (below.w, below.h) {
                wrong.push(format!("label bounds {above:?} and {below:?}"));
            }
            let pixels = surface.peek_pixels().unwrap();
            let rows = text_bounds(cx, control, 0..8).h.ceil() as i32;
            let differing = (0..rows)
                .flat_map(|y| (0..400).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    pixels.get_color((x, y + above.y as i32))
                        != pixels.get_color((x, y + below.y as i32))
                })
                .count();
            if differing > 0 {
                wrong.push(format!("{differing} pixels differ between the labels"));
            }
            assert!(wrong.is_empty(), "{frame}: {wrong:#?}");
        }
    }

    #[test]
    fn rtl_flips_explicit_left_right_text_align() {
        assert_eq!(flip_text_align_for_rtl(TextAlign::Left, true), TextAlign::Right);
        assert_eq!(flip_text_align_for_rtl(TextAlign::Right, true), TextAlign::Left);
        assert_eq!(flip_text_align_for_rtl(TextAlign::Center, true), TextAlign::Center);
    }

    #[test]
    fn rtl_flips_horizontal_alignment_variants() {
        assert_eq!(flip_alignment_for_rtl(Alignment::TopLeft, true), Alignment::TopRight);
        assert_eq!(flip_alignment_for_rtl(Alignment::Left, true), Alignment::Right);
        assert_eq!(flip_alignment_for_rtl(Alignment::BottomLeft, true), Alignment::BottomRight);
        assert_eq!(flip_alignment_for_rtl(Alignment::TopRight, true), Alignment::TopLeft);
        assert_eq!(flip_alignment_for_rtl(Alignment::Right, true), Alignment::Left);
        assert_eq!(flip_alignment_for_rtl(Alignment::BottomRight, true), Alignment::BottomLeft);
        assert_eq!(flip_alignment_for_rtl(Alignment::Center, true), Alignment::Center);
    }
}
