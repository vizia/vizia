use vizia_storage::LayoutChildIterator;

use crate::systems::text_invalidation_system;
use crate::text::resolved_text_direction;
use crate::text::{build_pre_shaped_text, build_run_paint, shaped_text::ShapedText};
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

    let dirty_entities = std::mem::take(&mut cx.style.text_construction);
    for entity in dirty_entities {
        // `Textbox` mirrors its content into `cx.style.text` (see `push_editor_text_and_rebuild`
        // in views/textbox.rs) purely so `resolved_text_direction`/`resolve_text_align` can
        // auto-detect RTL content; it must still take the `PlainEditor` path below rather than
        // the generic label-shaping path, so check `plain_editors` first.
        if cx.text_context.plain_editors.contains(entity) {
            // Refresh paint immediately; the view also needs to reapply layout styles even when
            // its bounds have not changed.
            if let Some(shaped) = cx.text_context.text_shaped.get_mut(entity) {
                let paint = build_run_paint(&cx.style, entity);
                shaped.update_editor_paint(paint);
                cx.needs_redraw(entity);
            }
            cx.emit_to(entity, crate::views::TextboxStyleChanged);
        } else if cx.style.text.contains(entity) {
            if cx.style.has_own_box(entity) {
                let pre_shaped =
                    build_pre_shaped_text(entity, &mut cx.style, &cx.tree, &mut cx.text_context);
                let shaped = ShapedText::new(pre_shaped);
                cx.text_context.text_shaped.insert(entity, shaped);

                cx.style.needs_relayout(entity);
                cx.style.needs_text_layout(entity);
            }

        }
    }
}

pub(crate) fn text_layout_system(cx: &mut Context) {
    let _scope = crate::profiling::scope("text_layout_system");
    if cx.style.text_layout.is_empty() {
        return;
    }

    let dirty_entities = std::mem::take(&mut cx.style.text_layout);
    let mut redraw_entities = Vec::new();
    for entity in dirty_entities {
        if cx.text_context.plain_editors.contains(entity) {
            continue;
        }
        if let Some(shaped) = cx.text_context.text_shaped.get_mut(entity) {
            let bounds = cx.cache.get_bounds(entity);
            let mut padding_left = cx
                .style
                .padding_left
                .get(entity)
                .copied()
                .unwrap_or_default()
                .to_px(bounds.width(), 0.0)
                * cx.style.scale_factor();
            let mut padding_right = cx
                .style
                .padding_right
                .get(entity)
                .copied()
                .unwrap_or_default()
                .to_px(bounds.width(), 0.0)
                * cx.style.scale_factor();
            let padding_top = cx
                .style
                .padding_top
                .get(entity)
                .copied()
                .unwrap_or_default()
                .to_px(bounds.width(), 0.0)
                * cx.style.scale_factor();

            if resolved_text_direction(&cx.style, entity) == Direction::RightToLeft {
                std::mem::swap(&mut padding_left, &mut padding_right);
            }

            let avail_w = bounds.w - padding_left - padding_right;

            let width_is_auto = cx
                .style
                .width
                .get_resolved(entity, &cx.style.custom_units_props)
                .unwrap_or_default()
                .is_auto();
            let height_is_auto = cx
                .style
                .height
                .get_resolved(entity, &cx.style.custom_units_props)
                .unwrap_or_default()
                .is_auto();

            let text_width = if !width_is_auto && !height_is_auto {
                if cx.style.text_overflow.get(entity).copied().unwrap_or_default()
                    == TextOverflow::Clip
                {
                    let width = avail_w.max(shaped.min_intrinsic_width() + 1.0);
                    shaped.layout(width);
                    let mut text_bounds = BoundingBox { x: padding_left, y: 0.0, w: width, h: bounds.h };
                    text_bounds.w = shaped.max_intrinsic_width();
                    cx.text_context.text_bounds.insert(entity, text_bounds);
                    width
                } else {
                    shaped.layout(avail_w);
                    let mut text_bounds = bounds;
                    text_bounds.w = shaped.max_intrinsic_width();
                    cx.text_context.text_bounds.insert(entity, text_bounds);
                    avail_w
                }
            } else {
                shaped.layout(avail_w);
                if let Some(stored) = cx.text_context.text_bounds.get_mut(entity) {
                    stored.x = bounds.x + padding_left;
                    stored.y = bounds.y + padding_top;
                    stored.w = avail_w;
                    stored.h = shaped.height();
                }
                avail_w
            };

            let origin = text_origin(&cx.style, entity, bounds, shaped.height());
            layout_span(&mut cx.style, &mut cx.cache, &cx.tree, entity, shaped, origin);
            let _ = text_width;

            redraw_entities.push(entity);
        }
    }
    for entity in redraw_entities {
        cx.needs_redraw(entity);
    }
}

pub(crate) fn text_origin(
    style: &Style,
    entity: Entity,
    bounds: BoundingBox,
    text_height: f32,
) -> (f32, f32) {
    let to_physical = |padding: Option<&Units>| match padding {
        Some(Units::Pixels(value)) => style.logical_to_physical(*value),
        _ => 0.0,
    };
    let padding_top = to_physical(style.padding_top.get(entity));
    let padding_bottom = to_physical(style.padding_bottom.get(entity));
    let padding_left = if resolved_text_direction(style, entity) == Direction::RightToLeft {
        to_physical(style.padding_right.get(entity))
    } else {
        to_physical(style.padding_left.get(entity))
    };

    let vertical_alignment = match style.alignment.get(entity).copied().unwrap_or_default() {
        Alignment::TopLeft | Alignment::TopCenter | Alignment::TopRight => 0.0,
        Alignment::Left | Alignment::Center | Alignment::Right => 0.5,
        Alignment::BottomLeft | Alignment::BottomCenter | Alignment::BottomRight => 1.0,
    };
    let top =
        vertical_alignment * (bounds.height() - padding_top - padding_bottom - text_height);

    ((bounds.x + padding_left).round(), (bounds.y + padding_top + top).round())
}

pub fn layout_span(
    style: &mut Style,
    cache: &mut CachedData,
    tree: &Tree<Entity>,
    entity: Entity,
    shaped: &ShapedText,
    origin: (f32, f32),
) -> BoundingBox {
    let bounds = cache.get_bounds(entity);
    let padding = |value: Option<&Units>| match value {
        Some(Units::Pixels(value)) => style.logical_to_physical(*value),
        _ => 0.0,
    };
    let width = (bounds.width()
        - padding(style.padding_left.get(entity))
        - padding(style.padding_right.get(entity)))
        .max(0.0);
    layout_span_with_width(style, cache, tree, entity, shaped, origin, width)
}

fn layout_span_with_width(
    style: &mut Style,
    cache: &mut CachedData,
    tree: &Tree<Entity>,
    entity: Entity,
    shaped: &ShapedText,
    origin: (f32, f32),
    width: f32,
) -> BoundingBox {
    let mut bounds = BoundingBox::default();
    if style.text_span.get(entity).copied().unwrap_or_default() {
        if let Some(range) = style.text_range.get(entity) {
            let rects = shaped.get_rects_for_range_with_width(range.clone(), Some(width));

            if !rects.is_empty() {
                let min_x = rects.iter().fold(f32::INFINITY, |min, item| min.min(item.rect.x()));
                let min_y = rects.iter().fold(f32::INFINITY, |min, item| min.min(item.rect.y()));
                let max_x = rects.iter().fold(f32::NEG_INFINITY, |max, item| max.max(item.rect.right()));
                let max_y = rects.iter().fold(f32::NEG_INFINITY, |max, item| max.max(item.rect.bottom()));
                bounds = BoundingBox::from_min_max(min_x, min_y, max_x, max_y);
            }
        }
    }

    let iter = LayoutChildIterator::new(tree, entity);
    for child in iter {
        let child_bounds = layout_span_with_width(style, cache, tree, child, shaped, origin, width);
        if bounds.width() == 0.0 && bounds.height() == 0.0 {
            bounds = child_bounds;
        } else {
            bounds = bounds.union(&child_bounds);
        }
    }

    if style.text_span.get(entity).copied().unwrap_or_default() {
        cache.draw_bounds.remove(entity);
        let new_bounds = BoundingBox::from_min_max(
            origin.0 + bounds.x,
            origin.1 + bounds.y,
            origin.0 + bounds.right(),
            origin.1 + bounds.bottom(),
        );
        if cache.bounds.get(entity) != Some(&new_bounds) {
            style.needs_retransform(entity);
            style.needs_reclip(entity);
        }
        cache.bounds.insert(entity, new_bounds);
    }

    bounds
}
