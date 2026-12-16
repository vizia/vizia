use crate::{
    cache::{CachedData, DrawBounds, is_identity, is_scale_translate},
    prelude::*,
    systems::clipping::own_clip_bounds,
};
use hashbrown::HashSet;
use morphorm::Node;
use skia_safe::{
    ClipOp, ImageFilter, Matrix, Paint, Rect, SamplingOptions, Surface, canvas::SaveLayerRec,
};
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use vizia_storage::{DrawChildIterator, LayoutParentIterator};
use vizia_style::BlendMode;

fn should_apply_entity_clip(style: &Style, entity: Entity) -> bool {
    !style.ignore_clipping.get(entity).copied().unwrap_or(false)
}

pub(crate) fn draw_system(
    cx: &mut Context,
    window_entity: Entity,
    surface: &mut Surface,
    dirty_surface: &mut Surface,
) -> bool {
    let _scope = crate::profiling::scope("draw_system");
    if cx.windows.is_empty() {
        return false;
    }

    if !cx.entity_manager.is_alive(window_entity) {
        return false;
    }

    let window = cx.windows.get_mut(&window_entity).unwrap();

    let mut dirty_rect = std::mem::take(&mut window.dirty_rect);
    let redraw_list = std::mem::take(&mut window.redraw_list);

    // Note: dirty_rect can be populated by entity removal independently of
    // redraw_list, and backdrop filter processing generates dirty areas outside
    // the redraw_list. Un-commenting would cause rendering artifacts. Maybe we
    // can revisit this in the future.
    // if redraw_list.is_empty() {
    //     return false;
    // }

    let redraw_entities: Vec<Entity> = redraw_list
        .iter()
        .copied()
        .filter(|&entity| {
            !cx.tree.is_ignored(entity) && (!cx.tree.is_window(entity) || entity == window_entity)
        })
        .collect();

    // The cached draw bounds of an entity cover all of its descendants, so a redrawn entity with a
    // visible redrawn ancestor which has cached bounds does not need to dirty its own areas. The
    // previous areas are computed before any cached bounds are invalidated.
    let redraw_set: HashSet<Entity> = redraw_entities.iter().copied().collect();
    let previous_bounds: Vec<(Entity, Option<BoundingBox>)> = redraw_entities
        .iter()
        .copied()
        .filter(|&entity| {
            !LayoutParentIterator::new(&cx.tree, entity).skip(1).any(|ancestor| {
                redraw_set.contains(&ancestor)
                    && cx.cache.draw_bounds.contains(ancestor)
                    && ancestor.visible(&cx.style)
            })
        })
        .map(|entity| (entity, cached_screen_bounds(&cx.cache, &cx.tree, entity)))
        .collect();

    for &entity in &redraw_entities {
        cx.cache.invalidate_draw_bounds(&cx.tree, entity);
    }

    for (entity, previous) in previous_bounds {
        // If the entity was previously visible but is no longer, its previous area must still be
        // dirtied so that it is correctly cleared from the screen.
        if let Some(previous) = previous {
            union_dirty_rect(&mut dirty_rect, previous);
        }

        if !cx.style.is_hidden(entity) {
            let bounds = screen_bounds(&cx.style, &mut cx.cache, &cx.tree, entity);
            union_dirty_rect(&mut dirty_rect, bounds);
        }
    }

    for entity in cx.style.filter_entities(&cx.tree) {
        if cx.tree.is_ignored(entity) {
            continue;
        }

        if cx.tree.is_window(entity) && entity != window_entity {
            continue;
        }

        if entity.visible(&cx.style) {
            // Entity is VISIBLE and has a filter.
            // Skip recomputation if already processed in redraw_list.
            if !redraw_list.contains(&entity) {
                let filter_current_bounds =
                    screen_bounds(&cx.style, &mut cx.cache, &cx.tree, entity);

                if is_non_empty(&filter_current_bounds) {
                    // Condition to update dirty_rect:
                    // 1. dirty_rect is None (then set it to filter_current_bounds).
                    // 2. dirty_rect is Some, and filter_current_bounds intersects with it (then union).
                    if dirty_rect.is_none_or(|current_dr_val| {
                        filter_current_bounds.intersects(&current_dr_val)
                    }) {
                        dirty_rect =
                            Some(dirty_rect.map_or(filter_current_bounds, |current_dr_val| {
                                current_dr_val.union(&filter_current_bounds)
                            }));
                    }
                }
            }
        } else {
            // Entity is INVISIBLE but has (or had) a filter style.
            // Its *previous* bounds need to be added to dirty_rect.
            if let Some(previous_draw_bounds) = cached_screen_bounds(&cx.cache, &cx.tree, entity) {
                union_dirty_rect(&mut dirty_rect, previous_draw_bounds);
                // Remove from cache as it's no longer visible with these bounds.
                cx.cache.invalidate_draw_bounds(&cx.tree, entity);
            }
        }
    }

    // if dirty_rect.is_none() {
    //     return true;
    // }

    let canvas = dirty_surface.canvas();

    canvas.save();

    if let Some(rect) = dirty_rect.map(Rect::from) {
        canvas.clip_rect(rect, ClipOp::Intersect, false);
        canvas.clear(Color::transparent());
    }

    cx.resource_manager.mark_images_unused();

    let mut heaps = ZHeaps::default();
    let mut order = ZOrder::default();
    let mut queue = ZQueue::new(&mut heaps, &mut order);
    // With no dirty area nothing visible has changed, so the retained dirty surface is still
    // valid and only needs compositing. Surface recreation (e.g. on resize) always dirties the
    // whole window via `needs_refresh` or `needs_resize_redraw`.
    if dirty_rect.is_some() {
        queue.defer_raised(
            0,
            window_entity,
            DeferredDraw {
                visible: true,
                ancestor_opacity: 1.0,
                parent: ParentSpace::new(Matrix::new_identity(), None, &dirty_rect),
            },
        );
    }

    while let Some(zentity) = queue.pop(true) {
        let count = save_ancestor_opacity(canvas, zentity.state.ancestor_opacity);
        draw_entity(
            &mut DrawContext {
                current: zentity.entity,
                style: &cx.style,
                cache: &mut cx.cache,
                tree: &cx.tree,
                models: &cx.models,
                views: &mut cx.views,
                resource_manager: &cx.resource_manager,
                text_context: &mut cx.text_context,
                modifiers: &cx.modifiers,
                mouse: &cx.mouse,
                windows: &mut cx.windows,
            },
            &dirty_rect,
            canvas,
            zentity.index,
            &mut queue,
            zentity.state.visible,
            false,
            zentity.state.ancestor_opacity,
            1.0,
            &zentity.state.parent,
        );
        canvas.restore_to_count(count);
    }

    canvas.restore();

    // Composite dirty surface with Src blend so transparent pixels in dirty
    // regions replace destination pixels instead of preserving stale content.
    let mut composite_paint = Paint::default();
    composite_paint.set_blend_mode(skia_safe::BlendMode::Src);
    dirty_surface.draw(
        surface.canvas(),
        (0, 0),
        SamplingOptions::default(),
        Some(&composite_paint),
    );

    // Debug overlay: outline the views which underwent layout in the most recent layout pass by
    // stroking their transformed bounds with an orange rectangle. The overlay persists across
    // frames (it is redrawn in full on every draw) until the layout system runs again, at which
    // point the layout system repopulates `laid_out` and schedules the previous outlines to be
    // erased.
    if cx.style.debug_layout && !cx.style.laid_out.is_empty() {
        let canvas = surface.canvas();
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        paint.set_style(skia_safe::PaintStyle::Stroke);
        paint.set_stroke_width(1.0);
        // Orange (RGB 255, 165, 0).
        paint.set_color(skia_safe::Color::from_argb(255, 255, 165, 0));

        for entity in cx.style.laid_out.iter().copied() {
            let Some(bounds) = cx.cache.bounds.get(entity).copied() else {
                continue;
            };
            if bounds.w <= 0.0 || bounds.h <= 0.0 {
                continue;
            }
            let matrix = cx.cache.absolute_transform(&cx.tree, entity);
            let (rect, _) = matrix.map_rect(Rect::from(bounds));
            canvas.draw_rect(rect, &paint);
        }
    }

    // Debug draw dirty rect
    // if let Some(rect) = dirty_rect.map(Rect::from) {
    //     let mut paint = Paint::default();
    //     paint.set_style(skia_safe::PaintStyle::Stroke);
    //     paint.set_color(Color::red());
    //     paint.set_stroke_width(1.0);
    //     surface.canvas().draw_rect(rect, &paint);
    // }

    true
}

/// Saves the canvas and, for a queued view drawn outside some of its ancestors' opacity layers,
/// re-enters the product of their opacities, as CSS applies an ancestor's opacity to every
/// descendant. Returns the count to restore to once the view is drawn.
fn save_ancestor_opacity(canvas: &Canvas, ancestor_opacity: f32) -> usize {
    let count = canvas.save();
    if ancestor_opacity != 1.0 {
        let mut paint = Paint::default();
        paint.set_alpha_f(ancestor_opacity);
        canvas.save_layer(&SaveLayerRec::default().paint(&paint));
    }
    count
}

fn union_dirty_rect(dirty_rect: &mut Option<BoundingBox>, bounds: BoundingBox) {
    if bounds.w <= 0.0 || bounds.h <= 0.0 {
        return;
    }

    if let Some(current) = dirty_rect.as_mut() {
        *current = current.union(&bounds);
    } else {
        *dirty_rect = Some(bounds);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_entity(
    cx: &mut DrawContext,
    dirty_rect: &Option<BoundingBox>,
    canvas: &Canvas,
    current_z: i32,
    queue: &mut ZQueue<'_, DeferredDraw>,
    visible: bool,
    ancestor_backdrop_clip: bool,
    ancestor_opacity: f32,
    escape_opacity: f32,
    parent: &ParentSpace,
) {
    let current = cx.current;

    // Skip views with display: none.
    if cx.style.is_hidden(current) {
        return;
    }

    // Skip the whole subtree if nothing within it can intersect the dirty rect. Subtree bounds
    // include z-indexed and clip-escaping descendants, so it is safe to cull before they would be
    // deferred to the z-order queue.
    let draw_bounds = dirty_rect.map(|_| cached_bounds(cx.style, cx.cache, cx.tree, current));
    if let (Some(dirty_rect), Some(bounds)) = (dirty_rect, &draw_bounds)
        && !parent.intersects_dirty(bounds, dirty_rect)
    {
        return;
    }

    match Stacking::of(cx.style, current, current_z, ancestor_backdrop_clip) {
        Stacking::Inline => {}
        Stacking::Raised(index) => {
            queue.defer_raised(
                index,
                current,
                DeferredDraw { visible, ancestor_opacity, parent: *parent },
            );
            return;
        }
        Stacking::ClippingEscape(index) => {
            // Clip escapes drain with their owner, outside the layers opened below it.
            let ancestor_opacity = escape_opacity * ancestor_opacity;
            queue.defer_clipping_escape(
                index,
                current,
                DeferredDraw { visible, ancestor_opacity, parent: *parent },
            );
            return;
        }
    }

    let transform = match cx.cache.local_transform.get(current) {
        Some(local) if !is_identity(local) => parent.transform * *local,
        _ => parent.transform,
    };

    let filter = cx.filter();
    // What's behind a span is its own label, text included.
    let backdrop_filter = cx.backdrop_filter().filter(|_| cx.style.has_own_box(current));
    let blend_mode = cx.style.blend_mode.get(current).copied().unwrap_or_default();

    // Backdrop layers must be created inside the entity clip. Creating the
    // layer first allows image-filter output to bleed past rounded clips.
    let backdrop_clip_count = backdrop_filter.map(|_| {
        let count = canvas.save();
        if let Some(Some(clip_path)) = cx.cache.clip_path.get(current) {
            canvas.clip_path(clip_path, ClipOp::Intersect, true);
        }
        count
    });

    let layer_count = if cx.opacity() != 1.0
        || filter.is_some()
        || backdrop_filter.is_some()
        || blend_mode != BlendMode::Normal
    {
        let mut paint = Paint::default();
        paint.set_alpha_f(cx.opacity());
        paint.set_blend_mode(blend_mode.into());

        let rect: Rect = cx.bounds().into();
        let transformed_rect = transform.map_rect(rect).0;
        let mut backdrop_image_filter = ImageFilter::crop(transformed_rect, None, None).unwrap();

        if let Some(filter) = filter {
            match filter {
                Filter::Blur(radius) => {
                    let sigma = radius.to_px().unwrap() * cx.scale_factor() / 2.0;
                    let image_filter = ImageFilter::crop(rect, None, None)
                        .unwrap()
                        .blur(None, (sigma, sigma), None)
                        .unwrap();
                    paint.set_image_filter(image_filter);
                }
            }
        }

        let slr = if let Some(backdrop_filter) = backdrop_filter {
            match backdrop_filter {
                Filter::Blur(radius) => {
                    let sigma = radius.to_px().unwrap() * cx.scale_factor() / 2.0;
                    backdrop_image_filter =
                        backdrop_image_filter.blur(None, (sigma, sigma), None).unwrap();
                    SaveLayerRec::default()
                        .bounds(&transformed_rect)
                        .paint(&paint)
                        .backdrop(&backdrop_image_filter)
                }
            }
        } else {
            SaveLayerRec::default().paint(&paint)
        };

        Some(canvas.save_layer(&slr))
    } else {
        None
    };

    let is_visible = match (visible, cx.visibility()) {
        (v, None) => v,
        (_, Some(Visibility::Hidden)) => false,
        (_, Some(Visibility::Visible)) => true,
    };

    let should_draw = if is_visible {
        if let (Some(dirty_rect), Some(bounds)) = (dirty_rect, &draw_bounds) {
            intersects_non_empty(&own_to_screen(bounds, &parent.transform, parent.clip), dirty_rect)
        } else {
            true
        }
    } else {
        false
    };

    // Draw the view. Children set up their own clip and absolute transform, so the canvas state
    // only needs to be configured when this view actually paints.
    if should_draw {
        canvas.save();
        if backdrop_clip_count.is_none()
            && let Some(Some(clip_path)) = cx.cache.clip_path.get(current)
        {
            canvas.clip_path(clip_path, ClipOp::Intersect, true);
        }
        canvas.set_matrix(&(transform.into()));

        // A span is painted by its label, so only its outline is drawn here.
        if cx.style.has_own_box(current)
            && let Some(view) = cx.views.remove(&current)
        {
            view.draw(cx, canvas);
            cx.views.insert(current, view);
        }
        canvas.restore();
    }
    let child_iter = DrawChildIterator::new(cx.tree, cx.current);
    let child_space = ParentSpace::new(transform, clip_bounds(cx.cache, current), dirty_rect);
    let opacity = ancestor_opacity * cx.opacity();

    // An opacity group composites its complete image once, including raised descendants and the
    // clip escapes it owns, so they inherit its opacity from its open layer.
    let group = StackingGroup::of(cx.style, current, ancestor_backdrop_clip);
    let (descendants_ancestor_opacity, descendants_escape_opacity) = if group.owns_raised {
        (1.0, if group.owns_escapes { 1.0 } else { escape_opacity * opacity })
    } else {
        (opacity, escape_opacity)
    };
    let mut group_heaps = queue.group_heaps(group);
    let mut child_queue = queue.descend(group, &mut group_heaps);

    for child in child_iter {
        cx.current = child;
        // TODO: Skip views with zero-sized bounding boxes here? Or let user decide if they want to skip?
        draw_entity(
            cx,
            dirty_rect,
            canvas,
            current_z,
            &mut child_queue,
            is_visible,
            group.backdrop_clipped,
            descendants_ancestor_opacity,
            descendants_escape_opacity,
            &child_space,
        );
    }

    if group.owns_raised {
        while let Some(zentity) = child_queue.pop(group.owns_escapes) {
            cx.current = zentity.entity;
            // This group's layer is still open, but layers between it and the view have closed.
            let count = save_ancestor_opacity(canvas, zentity.state.ancestor_opacity);
            draw_entity(
                cx,
                dirty_rect,
                canvas,
                zentity.index,
                &mut child_queue,
                zentity.state.visible,
                group.backdrop_clipped,
                zentity.state.ancestor_opacity,
                descendants_escape_opacity,
                &zentity.state.parent,
            );
            canvas.restore_to_count(count);
        }
    }
    queue.recycle(group_heaps);

    cx.current = current;

    // Draw outline after children so it appears above descendant content.
    if should_draw {
        canvas.save();
        if let Some(Some(clip_path)) = cx.cache.clip_path.get(current) {
            canvas.clip_path(clip_path, ClipOp::Intersect, true);
        }

        canvas.set_matrix(&(transform.into()));

        cx.draw_outline(canvas);
        canvas.restore();
    }

    if let Some(count) = layer_count {
        canvas.restore_to_count(count);
    }
    if let Some(count) = backdrop_clip_count {
        canvas.restore_to_count(count);
    }
}

fn is_non_empty(bounds: &BoundingBox) -> bool {
    bounds.w > 0.0 && bounds.h > 0.0
}

fn intersects_non_empty(a: &BoundingBox, b: &BoundingBox) -> bool {
    is_non_empty(a) && is_non_empty(b) && a.intersects(b)
}

fn union_non_empty(a: BoundingBox, b: BoundingBox) -> BoundingBox {
    match (is_non_empty(&a), is_non_empty(&b)) {
        (true, true) => a.union(&b),
        (true, false) => a,
        _ => b,
    }
}

fn snap(rect: Rect) -> BoundingBox {
    BoundingBox::from_min_max(
        rect.left().floor(),
        rect.top().floor(),
        rect.right().ceil(),
        rect.bottom().ceil(),
    )
}

/// Maps bounds through a transform, expanding the result to whole pixels.
fn map_bounds(transform: &Matrix, bounds: BoundingBox) -> BoundingBox {
    if !is_non_empty(&bounds) {
        return BoundingBox::default();
    }

    // Fast path for scale and translation, which avoids a call into Skia for every culled entity.
    if is_scale_translate(transform) {
        let (sx, sy) = (transform.scale_x(), transform.scale_y());
        let (tx, ty) = (transform.translate_x(), transform.translate_y());
        let (x0, x1) = (bounds.left() * sx + tx, bounds.right() * sx + tx);
        let (y0, y1) = (bounds.top() * sy + ty, bounds.bottom() * sy + ty);
        return snap(Rect::new(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)));
    }

    snap(transform.map_rect(Rect::from(bounds)).0)
}

/// Returns the bounds of the clip path of an entity in window coordinates.
pub(crate) fn clip_bounds(cache: &CachedData, entity: Entity) -> Option<BoundingBox> {
    cache.clip_bounds.get(entity).copied()
}

/// Converts the cached draw bounds of an entity and its descendants into window coordinates, given
/// the transform and clip bounds of the parent of the entity in window coordinates.
pub(crate) fn subtree_to_screen(
    bounds: &DrawBounds,
    parent_transform: &Matrix,
    parent_clip: Option<BoundingBox>,
) -> BoundingBox {
    let clipped = map_bounds(parent_transform, bounds.clipped);
    let clipped = match parent_clip {
        Some(clip) if is_non_empty(&clipped) => clipped.intersection(&clip),
        _ => clipped,
    };
    if !is_non_empty(&bounds.escaped) {
        return clipped;
    }
    union_non_empty(clipped, map_bounds(parent_transform, bounds.escaped))
}

/// Converts the cached bounds drawn by an entity itself into window coordinates.
fn own_to_screen(
    bounds: &DrawBounds,
    parent_transform: &Matrix,
    parent_clip: Option<BoundingBox>,
) -> BoundingBox {
    let own = map_bounds(parent_transform, bounds.own);
    match parent_clip {
        Some(clip) if !bounds.escapes_clip && is_non_empty(&own) => own.intersection(&clip),
        _ => own,
    }
}

/// Returns the transform and clip bounds, in window coordinates, which apply to the cached draw
/// bounds of an entity.
fn parent_space(
    cache: &CachedData,
    tree: &Tree<Entity>,
    entity: Entity,
) -> (Matrix, Option<BoundingBox>) {
    if tree.is_window(entity) {
        return (Matrix::new_identity(), None);
    }

    let parent = tree
        .get_layout_parent(entity)
        .unwrap_or_else(|| tree.get_parent_window(entity).unwrap_or(Entity::root()));

    (cache.absolute_transform(tree, parent), clip_bounds(cache, parent))
}

/// Returns the previously computed draw bounds of an entity and its descendants in window
/// coordinates, or `None` if they are not cached.
pub(crate) fn cached_screen_bounds(
    cache: &CachedData,
    tree: &Tree<Entity>,
    entity: Entity,
) -> Option<BoundingBox> {
    let bounds = cache.draw_bounds.get(entity)?;
    let (parent_transform, parent_clip) = parent_space(cache, tree, entity);
    Some(subtree_to_screen(bounds, &parent_transform, parent_clip))
}

pub(crate) fn cached_own_screen_bounds(
    cache: &CachedData,
    tree: &Tree<Entity>,
    entity: Entity,
) -> Option<BoundingBox> {
    let bounds = cache.draw_bounds.get(entity)?;
    let (parent_transform, parent_clip) = parent_space(cache, tree, entity);
    Some(own_to_screen(bounds, &parent_transform, parent_clip))
}

/// Returns the draw bounds of an entity and its descendants in window coordinates, computing and
/// caching them if necessary.
fn screen_bounds(
    style: &Style,
    cache: &mut CachedData,
    tree: &Tree<Entity>,
    entity: Entity,
) -> BoundingBox {
    let bounds = cached_bounds(style, cache, tree, entity);
    let (parent_transform, parent_clip) = parent_space(cache, tree, entity);
    subtree_to_screen(&bounds, &parent_transform, parent_clip)
}

/// Returns the cached draw bounds of an entity, computing and caching them (and those of its
/// descendants) if necessary.
fn cached_bounds(
    style: &Style,
    cache: &mut CachedData,
    tree: &Tree<Entity>,
    entity: Entity,
) -> DrawBounds {
    if let Some(bounds) = cache.draw_bounds.get(entity).copied() {
        return bounds;
    }

    let bounds = draw_bounds(style, cache, tree, entity);
    cache.draw_bounds.insert(entity, bounds);
    bounds
}

/// How far a blur reaches past an edge, as a multiple of its radius. A blur radius is twice the
/// Gaussian's sigma, and the Gaussian is negligible beyond three sigma.
const BLUR_SUPPORT: f32 = 1.5;

/// Computes the draw bounds of an entity in the coordinate space of its parent.
// Must be called after the layout and transform systems to be valid.
fn draw_bounds(
    style: &Style,
    cache: &mut CachedData,
    tree: &Tree<Entity>,
    entity: Entity,
) -> DrawBounds {
    let mut own = decorated_bounds(style, cache, tree, entity);

    let mut clipped = BoundingBox::default();
    let mut escaped = BoundingBox::default();
    for child in DrawChildIterator::new(tree, entity) {
        let child_bounds = cached_bounds(style, cache, tree, child);
        clipped = union_non_empty(clipped, child_bounds.clipped);
        escaped = union_non_empty(escaped, child_bounds.escaped);
    }

    if is_non_empty(&clipped)
        && let Some(clip) = own_clip_bounds(style, cache, tree, entity)
    {
        clipped = clipped.intersection(&clip);
    }
    let mut clipped = union_non_empty(own, clipped);

    if let Some(Filter::Blur(radius)) = style.filter.get(entity) {
        let radius = radius.to_px().unwrap() * style.scale_factor() * BLUR_SUPPORT;
        own = own.expand(radius);
        clipped = clipped.expand(radius);
        if is_non_empty(&escaped) {
            escaped = escaped.expand(radius);
        }
    }

    let transform = cache.local_transform.get(entity).copied().unwrap_or_default();
    let own = map_bounds(&transform, own);
    let mut clipped = map_bounds(&transform, clipped);
    let mut escaped = map_bounds(&transform, escaped);

    // If z-index is not zero we can't be sure of the stacking context so we have to assume so and
    // not clip.
    let escapes_clip = tree.is_window(entity)
        || !should_apply_entity_clip(style, entity)
        || matches!(style.z_index.get(entity), Some(z_index) if *z_index != 0);

    if escapes_clip {
        escaped = union_non_empty(escaped, clipped);
        clipped = BoundingBox::default();
    }

    DrawBounds { own, clipped, escaped, escapes_clip }
}

/// Returns the blur radius of a shadow in logical pixels, if it has a blur.
fn shadow_blur(shadow: &Shadow) -> Option<f32> {
    shadow.blur_radius.as_ref().and_then(Length::to_px).filter(|radius| *radius > 0.0)
}

/// Returns true if an entity has an outer shadow with a blur. Its draw bounds depend on the
/// transforms of its ancestors as well as its own, see [`shadow_blur_stretch`].
pub(crate) fn has_blurred_shadow(style: &Style, entity: Entity) -> bool {
    style.shadow.get_resolved(entity, &style.custom_shadow_props).is_some_and(|shadows| {
        shadows.iter().any(|shadow| !shadow.inset && shadow_blur(shadow).is_some())
    })
}

/// How much further a shadow blur reaches along the x and y axes of its view than it would without
/// a transform, given the transform of the view in window coordinates.
///
/// With `respect_ctm`, Skia blurs a shadow in window coordinates with its sigma scaled by
/// `map_radius`, the geometric mean of how far the transform stretches each axis, so the blur
/// reaches equally far in every direction. A margin in view coordinates only grows by how far the
/// transform stretches it, which falls short of the blur on an axis the transform squashes more
/// than the other.
///
/// Mapped back into view coordinates, the circle the blur reaches in the window becomes an
/// ellipse, which reaches along each view axis by the length of that axis's row of the inverse
/// transform. Margins that wide hold everything the blur paints in view coordinates, so they also
/// hold it after any clip an ancestor applies before its own transform, such as a single hidden
/// axis under a skew. Under a scale and translation this is `sqrt(|sy / sx|)` on x and
/// `sqrt(|sx / sy|)` on y. Neither factor is below one, so no bounds shrink, and those under no
/// transform, a uniform scale or a rotation are unchanged.
fn shadow_blur_stretch(transform: &Matrix) -> (f32, f32) {
    let at_least_one = |stretch: f32| if stretch.is_finite() { stretch.max(1.0) } else { 1.0 };
    let (Some(reach), Some(inverse)) = (transform.map_radius(1.0), transform.invert()) else {
        return (1.0, 1.0);
    };
    let x = inverse.scale_x().hypot(inverse.skew_x());
    let y = inverse.skew_y().hypot(inverse.scale_y());
    (at_least_one(reach * x), at_least_one(reach * y))
}

/// Returns the layout bounds of an entity expanded by its shadows and outline.
fn decorated_bounds(
    style: &Style,
    cache: &CachedData,
    tree: &Tree<Entity>,
    entity: Entity,
) -> BoundingBox {
    let mut layout_bounds = cache.bounds.get(entity).copied().unwrap_or_default();
    if !is_non_empty(&layout_bounds) {
        return BoundingBox::default();
    }

    if let Some(shadows) = style.shadow.get_resolved(entity, &style.custom_shadow_props) {
        let original_bounds = layout_bounds;
        let mut blur_stretch = None;

        for shadow in shadows.iter().filter(|shadow| !shadow.inset) {
            let mut shadow_bounds = original_bounds;

            let scale_factor = style.scale_factor();

            let x = shadow.x_offset.to_px().unwrap() * scale_factor;
            let y = shadow.y_offset.to_px().unwrap() * scale_factor;

            shadow_bounds = shadow_bounds.offset(x, y);

            if let Some(blur_radius) = shadow_blur(shadow) {
                let (x, y) = *blur_stretch.get_or_insert_with(|| {
                    shadow_blur_stretch(&cache.absolute_transform(tree, entity))
                });
                let reach = blur_radius * scale_factor * BLUR_SUPPORT;
                shadow_bounds =
                    shadow_bounds.expand_sides(reach * x, reach * y, reach * x, reach * y);
            }

            if let Some(spread_radius) = shadow.spread_radius.as_ref().and_then(Length::to_px) {
                shadow_bounds = shadow_bounds.expand(spread_radius * scale_factor);
            }

            layout_bounds = layout_bounds.union(&shadow_bounds);
        }
    }

    let mut outline_bounds = layout_bounds;

    if let Some(outline_width) =
        style.outline_width.get_resolved(entity, &style.custom_length_props)
    {
        outline_bounds = outline_bounds
            .expand(outline_width.to_pixels(layout_bounds.diagonal(), style.scale_factor()));
    }

    if let Some(outline_offset) =
        style.outline_offset.get_resolved(entity, &style.custom_length_props)
    {
        outline_bounds = outline_bounds
            .expand(outline_offset.to_pixels(layout_bounds.diagonal(), style.scale_factor()));
    }

    layout_bounds.union(&outline_bounds)
}

/// The coordinate space of the parent of an entity being drawn.
#[derive(Clone, Copy)]
struct ParentSpace {
    /// The transform of the parent in window coordinates.
    transform: Matrix,
    /// The clip bounds of the parent in window coordinates.
    clip: Option<BoundingBox>,
    /// The dirty rect in the coordinate space of the parent, if the parent transform only scales
    /// and translates. Allows children to be culled using their cached draw bounds directly.
    local_dirty: Option<LocalDirty>,
}

#[derive(Clone, Copy)]
struct LocalDirty {
    /// The dirty rect intersected with the parent clip, for comparison with clipped bounds.
    clipped: BoundingBox,
    /// The dirty rect, for comparison with bounds which escape the parent clip.
    escaped: BoundingBox,
}

impl ParentSpace {
    fn new(transform: Matrix, clip: Option<BoundingBox>, dirty_rect: &Option<BoundingBox>) -> Self {
        let local_dirty = dirty_rect.and_then(|dirty| {
            let (sx, sy) = (transform.scale_x(), transform.scale_y());
            if !is_scale_translate(&transform) || sx == 0.0 || sy == 0.0 {
                return None;
            }
            let (tx, ty) = (transform.translate_x(), transform.translate_y());
            let to_local = |bounds: BoundingBox| {
                if !is_non_empty(&bounds) {
                    return BoundingBox::default();
                }
                // Window space bounds are expanded to whole pixels, so expand the dirty rect to
                // keep culling conservative.
                let bounds = bounds.expand(1.0);
                let (x0, x1) = ((bounds.left() - tx) / sx, (bounds.right() - tx) / sx);
                let (y0, y1) = ((bounds.top() - ty) / sy, (bounds.bottom() - ty) / sy);
                BoundingBox::from_min_max(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1))
            };
            let clipped = clip.map_or(dirty, |clip| dirty.intersection(&clip));
            Some(LocalDirty { clipped: to_local(clipped), escaped: to_local(dirty) })
        });
        Self { transform, clip, local_dirty }
    }

    /// Returns true if the drawn bounds of an entity and its descendants may intersect the dirty
    /// rect.
    fn intersects_dirty(&self, bounds: &DrawBounds, dirty_rect: &BoundingBox) -> bool {
        match &self.local_dirty {
            Some(local) => {
                intersects_non_empty(&bounds.clipped, &local.clipped)
                    || intersects_non_empty(&bounds.escaped, &local.escaped)
            }
            None => intersects_non_empty(
                &subtree_to_screen(bounds, &self.transform, self.clip),
                dirty_rect,
            ),
        }
    }
}

/// The state the draw of a deferred view resumes from.
struct DeferredDraw {
    visible: bool,
    /// Ancestor alpha not supplied by the layers still open when the queue drains this view.
    ancestor_opacity: f32,
    parent: ParentSpace,
}

/// Where the stacking order places a view reached at `current_z`. Drawing and hit testing both
/// follow it, so the topmost view hit is the topmost view painted.
pub(crate) enum Stacking {
    /// The view is visited with its parent, in tree order.
    Inline,
    /// The view is deferred to the raised queue at its z-index.
    Raised(i32),
    /// The view is deferred to the clip escape queue, which its owner drains outside the backdrop
    /// clips between them.
    ClippingEscape(i32),
}

impl Stacking {
    pub(crate) fn of(
        style: &Style,
        entity: Entity,
        current_z: i32,
        ancestor_backdrop_clip: bool,
    ) -> Self {
        let z_index = style.z_index.get(entity).copied().unwrap_or_default();

        // A Skia clip cannot be expanded until its saved canvas state is restored. Defer views
        // which explicitly escape ancestor clipping so a backdrop clip higher in the recursive draw
        // cannot accidentally constrain popovers and other overlays.
        if ancestor_backdrop_clip && !should_apply_entity_clip(style, entity) {
            Stacking::ClippingEscape(current_z.max(z_index))
        } else if z_index > current_z {
            Stacking::Raised(z_index)
        } else {
            Stacking::Inline
        }
    }
}

/// The queues the descendants of a view visited inline are deferred to.
#[derive(Clone, Copy)]
pub(crate) struct StackingGroup {
    /// The view is an opacity group, which composites its raised descendants itself.
    pub owns_raised: bool,
    /// The view also owns the clip escapes below it. A Skia clip cannot be widened while it is
    /// active, so only a group outside every backdrop clip owns them; a group inside one leaves
    /// them to an outer owner.
    pub owns_escapes: bool,
    /// The descendants are drawn inside a backdrop clip.
    pub backdrop_clipped: bool,
}

impl StackingGroup {
    pub(crate) fn of(style: &Style, entity: Entity, ancestor_backdrop_clip: bool) -> Self {
        let opacity = style
            .opacity
            .get_resolved(entity, &style.custom_opacity_props)
            .unwrap_or(Opacity(1.0))
            .0;
        let backdrop_filter = style.backdrop_filter.get(entity).is_some();
        let owns_raised = opacity != 1.0
            && style.filter.get(entity).is_none()
            && !backdrop_filter
            && style.blend_mode.get(entity).copied().unwrap_or_default() == BlendMode::Normal;

        StackingGroup {
            owns_raised,
            owns_escapes: owns_raised && !ancestor_backdrop_clip,
            backdrop_clipped: ancestor_backdrop_clip || backdrop_filter,
        }
    }
}

/// A view deferred to a z-order queue, with the state its traversal resumes from.
pub(crate) struct ZEntity<T> {
    pub index: i32,
    pub entity: Entity,
    order: usize,
    pub state: T,
}

/// The heaps of the z-order queues owned by a window or an opacity group.
pub(crate) struct ZHeaps<T> {
    raised: BinaryHeap<ZEntity<T>>,
    clipping_escapes: BinaryHeap<ZEntity<T>>,
}

impl<T> Default for ZHeaps<T> {
    fn default() -> Self {
        Self { raised: BinaryHeap::new(), clipping_escapes: BinaryHeap::new() }
    }
}

/// The state shared by every z-order queue of one traversal.
pub(crate) struct ZOrder<T> {
    /// The tree order of the next deferred view, which orders views with equal z-indices.
    next_order: usize,
    /// Drained group heaps, which later groups reuse instead of allocating their own.
    spare: Vec<ZHeaps<T>>,
}

impl<T> Default for ZOrder<T> {
    fn default() -> Self {
        Self { next_order: 0, spare: Vec::new() }
    }
}

/// The z-order queues a view defers its raised descendants and clip escapes to.
pub(crate) struct ZQueue<'a, T> {
    raised: &'a mut BinaryHeap<ZEntity<T>>,
    clipping_escapes: &'a mut BinaryHeap<ZEntity<T>>,
    order: &'a mut ZOrder<T>,
}

impl<'a, T> ZQueue<'a, T> {
    pub(crate) fn new(heaps: &'a mut ZHeaps<T>, order: &'a mut ZOrder<T>) -> Self {
        Self { raised: &mut heaps.raised, clipping_escapes: &mut heaps.clipping_escapes, order }
    }

    fn entry(&mut self, index: i32, entity: Entity, state: T) -> ZEntity<T> {
        let order = self.order.next_order;
        self.order.next_order += 1;
        ZEntity { index, entity, order, state }
    }

    /// Returns the heaps for the queues a view in `group` owns, reusing those of a drained group.
    pub(crate) fn group_heaps(&mut self, group: StackingGroup) -> ZHeaps<T> {
        if group.owns_raised {
            self.order.spare.pop().unwrap_or_default()
        } else {
            ZHeaps::default()
        }
    }

    /// Keeps the heaps of a drained group for reuse.
    pub(crate) fn recycle(&mut self, heaps: ZHeaps<T>) {
        debug_assert!(heaps.raised.is_empty() && heaps.clipping_escapes.is_empty());
        if heaps.raised.capacity() > 0 || heaps.clipping_escapes.capacity() > 0 {
            self.order.spare.push(heaps);
        }
    }

    pub(crate) fn defer_raised(&mut self, index: i32, entity: Entity, state: T) {
        let entry = self.entry(index, entity, state);
        self.raised.push(entry);
    }

    pub(crate) fn defer_clipping_escape(&mut self, index: i32, entity: Entity, state: T) {
        let entry = self.entry(index, entity, state);
        self.clipping_escapes.push(entry);
    }

    /// Returns the queues the descendants of a view in `group` are deferred to, taking those the
    /// view owns from `heaps`.
    pub(crate) fn descend<'b>(
        &'b mut self,
        group: StackingGroup,
        heaps: &'b mut ZHeaps<T>,
    ) -> ZQueue<'b, T> {
        ZQueue {
            raised: if group.owns_raised { &mut heaps.raised } else { &mut *self.raised },
            clipping_escapes: if group.owns_escapes {
                &mut heaps.clipping_escapes
            } else {
                &mut *self.clipping_escapes
            },
            order: &mut *self.order,
        }
    }

    /// Pops the next view for the owner of the raised queue to visit, including the clip escapes
    /// if it owns them too.
    pub(crate) fn pop(&mut self, owns_escapes: bool) -> Option<ZEntity<T>> {
        if owns_escapes {
            self.raised.append(self.clipping_escapes);
        }
        self.raised.pop()
    }
}

impl<T> Ord for ZEntity<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        other.index.cmp(&self.index).then_with(|| other.order.cmp(&self.order))
    }
}
impl<T> PartialOrd for ZEntity<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl<T> PartialEq for ZEntity<T> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && self.order == other.order
    }
}

impl<T> Eq for ZEntity<T> {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{is_identity, is_scale_translate};

    #[test]
    fn matrix_predicates_match_skia() {
        let matrices = [
            Matrix::new_identity(),
            Matrix::translate((3.0, -4.5)),
            Matrix::scale((-2.0, 0.5)),
            Matrix::rotate_deg(30.0),
        ];
        for matrix in matrices {
            assert_eq!(is_identity(&matrix), matrix.is_identity());
            assert_eq!(is_scale_translate(&matrix), matrix.is_scale_translate());
        }
    }

    #[test]
    fn shadow_blur_stretch_only_grows_a_squashed_axis() {
        let cases = [
            (Matrix::new_identity(), (1.0, 1.0)),
            (Matrix::scale((2.0, 2.0)), (1.0, 1.0)),
            (Matrix::rotate_deg(30.0), (1.0, 1.0)),
            // sqrt(0.25 / 0.5) on x, sqrt(0.5 / 0.25) on y
            (Matrix::scale((0.5, 0.25)), (1.0, std::f32::consts::SQRT_2)),
            // sqrt(0.5 / 2) on x, sqrt(2 / 0.5) on y
            (Matrix::scale((2.0, 0.5)), (1.0, 2.0)),
            (Matrix::scale((0.25, 1.0)), (2.0, 1.0)),
            // Scaling after rotating: map_radius sqrt(0.875 * 0.5449) = 0.6905 times the lengths
            // of the inverse's rows, sqrt(0.75 + 4) and sqrt(0.25 + 12).
            (Matrix::scale((1.0, 0.25)) * Matrix::rotate_deg(30.0), (1.504854, 2.41666)),
            // Rotating after scaling blurs like the scale alone.
            (Matrix::rotate_deg(30.0) * Matrix::scale((1.0, 0.25)), (1.0, 2.0)),
            // A skew along x: map_radius 2^0.25 times the lengths of the inverse's rows, sqrt(2)
            // and 1.
            (Matrix::skew((1.0, 0.0)), (1.681793, 1.189207)),
            (Matrix::skew((0.0, 1.0)), (1.189207, 1.681793)),
            // matrix(1, 0, 5, 1, 0, 0): map_radius 26^0.25 times sqrt(26) and 1.
            (Matrix::skew((5.0, 0.0)), (11.5141, 2.258101)),
            // These flatten everything onto a line, so nothing is painted.
            (Matrix::scale((0.0, 1.0)), (1.0, 1.0)),
            (Matrix::new_all(0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 1.0), (1.0, 1.0)),
            // map_radius overflows to infinity.
            (Matrix::scale((2e19, 2e19)), (1.0, 1.0)),
        ];
        for (matrix, (x, y)) in cases {
            let stretch = shadow_blur_stretch(&matrix);
            assert!(
                (stretch.0 / x - 1.0).abs() < 1e-5 && (stretch.1 / y - 1.0).abs() < 1e-5,
                "{matrix:?}: {stretch:?}, expected {:?}",
                (x, y)
            );
        }
    }

    #[test]
    fn scale_translate_fast_path_matches_skia() {
        let bounds = BoundingBox { x: 10.25, y: -3.5, w: 40.0, h: 20.75 };
        let mut matrix = Matrix::scale((-1.5, 2.0));
        matrix.post_translate((7.3, -2.1));
        assert_eq!(map_bounds(&matrix, bounds), snap(matrix.map_rect(Rect::from(bounds)).0));
    }

    #[test]
    fn parent_space_culling_is_conservative() {
        let mut transform = Matrix::scale((1.5, -0.75));
        transform.post_translate((13.3, 200.6));
        let clip = Some(BoundingBox { x: 20.0, y: 30.0, w: 120.0, h: 90.0 });

        for i in 0..400 {
            let f = i as f32;
            let dirty = BoundingBox {
                x: (f * 7.3) % 180.0,
                y: (f * 3.1) % 220.0,
                w: 1.0 + (f % 9.0),
                h: 1.0 + (f % 5.0),
            };
            let child = BoundingBox {
                x: (f * 5.7) % 140.0,
                y: (f * 11.9) % 260.0,
                w: 0.5 + (f % 13.0),
                h: 0.5 + (f % 7.0),
            };
            for escapes in [false, true] {
                let bounds = DrawBounds {
                    own: child,
                    clipped: if escapes { BoundingBox::default() } else { child },
                    escaped: if escapes { child } else { BoundingBox::default() },
                    escapes_clip: escapes,
                };
                let space = ParentSpace::new(transform, clip, &Some(dirty));
                assert!(space.local_dirty.is_some());
                let screen =
                    intersects_non_empty(&subtree_to_screen(&bounds, &transform, clip), &dirty);
                if screen {
                    assert!(space.intersects_dirty(&bounds, &dirty), "{i} {escapes}");
                }
            }
        }
    }

    #[test]
    fn removing_a_subtree_dirties_the_area_of_its_root() {
        let mut cx = Context::default();
        cx.windows.entry(Entity::root()).or_default();
        let parent = cx.with_current(Entity::root(), |cx| Element::new(cx).entity());
        let child = cx.with_current(parent, |cx| Element::new(cx).entity());
        cx.cache.set_bounds(parent, BoundingBox { x: 10.0, y: 10.0, w: 100.0, h: 100.0 });
        cx.cache.set_bounds(child, BoundingBox { x: 20.0, y: 20.0, w: 10.0, h: 10.0 });
        screen_bounds(&cx.style, &mut cx.cache, &cx.tree, Entity::root());
        cx.windows.get_mut(&Entity::root()).unwrap().dirty_rect = None;

        cx.remove(parent);

        let dirty = cx.windows[&Entity::root()].dirty_rect.unwrap();
        assert!(dirty.contains(&BoundingBox { x: 10.5, y: 10.5, w: 99.0, h: 99.0 }), "{dirty:?}");
    }

    #[test]
    fn removing_a_child_preserves_the_painted_area_of_its_ancestors() {
        let mut cx = Context::default();
        cx.windows.entry(Entity::root()).or_default();
        let parent = cx.with_current(Entity::root(), |cx| Element::new(cx).entity());
        let child = cx.with_current(parent, |cx| Element::new(cx).entity());
        cx.cache.set_bounds(parent, BoundingBox { x: 0.0, y: 0.0, w: 100.0, h: 140.0 });
        cx.cache.set_bounds(child, BoundingBox { x: 0.0, y: 20.0, w: 100.0, h: 100.0 });
        screen_bounds(&cx.style, &mut cx.cache, &cx.tree, Entity::root());
        cx.windows.get_mut(&Entity::root()).unwrap().dirty_rect = None;

        cx.remove(child);
        cx.cache.set_bounds(parent, BoundingBox { x: 0.0, y: 0.0, w: 100.0, h: 40.0 });

        let dirty = cx.windows[&Entity::root()].dirty_rect.unwrap();
        assert!(dirty.contains_point(50.0, 139.0), "{dirty:?}");
    }

    #[test]
    fn resizing_a_window_invalidates_window_dependent_draw_bounds() {
        use crate::backend::BackendContext;

        let mut backend = BackendContext::new(Context::default());
        backend.add_main_window(Entity::root(), &Default::default(), 1.0);
        let cx = &mut backend.0;
        cx.windows.entry(Entity::root()).or_default();
        cx.cache.set_bounds(Entity::root(), BoundingBox { x: 0.0, y: 0.0, w: 100.0, h: 100.0 });
        let clipper = Element::new(cx).overflowx(Overflow::Hidden).entity();
        let child = cx.with_current(clipper, |cx| Element::new(cx).entity());
        cx.cache.set_bounds(clipper, BoundingBox { x: 0.0, y: 0.0, w: 50.0, h: 50.0 });
        cx.cache.set_bounds(child, BoundingBox { x: 0.0, y: 120.0, w: 20.0, h: 20.0 });
        let before = screen_bounds(&cx.style, &mut cx.cache, &cx.tree, clipper);
        assert!(!before.contains_point(10.0, 130.0));

        backend.set_window_size(Entity::root(), 100.0, 200.0);

        let cx = &mut backend.0;
        let after = screen_bounds(&cx.style, &mut cx.cache, &cx.tree, clipper);
        assert!(after.contains_point(10.0, 130.0), "{after:?}");
    }

    #[test]
    fn a_focused_span_shows_its_outline_and_paints_nothing_else() {
        use crate::backend::BackendContext;

        const CSS: &str = "text-span { background-color: #0000ff; }
            text-span:focus-visible { outline-width: 2px; outline-color: #ff0000; }";
        for display in [Display::None, Display::Flex] {
            let mut cx = Context::default();
            cx.windows.insert(Entity::root(), Default::default());
            cx.add_stylesheet(CSS).unwrap();
            let span = std::cell::Cell::new(Entity::null());
            Element::new(&mut cx).height(Pixels(10.0));
            Label::rich(&mut cx, "lead ", |cx| {
                span.set(
                    TextSpan::new(cx, "span", |_| {}).display(display).navigable(true).entity(),
                );
            });
            let span = span.get();
            let mut backend = BackendContext::new(cx);
            backend.set_window_size(Entity::root(), 120.0, 60.0);
            let mut surface = skia_safe::surfaces::raster_n32_premul((120, 60)).unwrap();
            let mut dirty = skia_safe::surfaces::raster_n32_premul((120, 60)).unwrap();
            let mut paint = |backend: &mut BackendContext| {
                backend.process_style_updates();
                backend.process_visual_updates();
                assert!(backend.draw(Entity::root(), &mut surface, &mut dirty));
                let pixels = surface.peek_pixels().unwrap();
                (0..60 * 120).map(|i| pixels.get_color((i % 120, i / 120))).collect::<Vec<_>>()
            };

            let unfocused = paint(&mut backend);
            backend.with_current(span, |cx| cx.focus_with_visibility(true));
            let focused = paint(&mut backend);

            // The label paints the span's background behind its text, so the text shows.
            let bounds = backend.0.cache.get_bounds(span);
            let row = bounds.center().1 as usize * 120;
            let row = &unfocused[row + bounds.x.ceil() as usize..row + bounds.right() as usize];
            assert!(
                row.iter().any(|color| *color != skia_safe::Color::BLUE),
                "{display:?}: the text is covered"
            );

            // The outline is the 2px ring around the span's bounds.
            for (i, (before, after)) in unfocused.iter().zip(&focused).enumerate() {
                let (x, y) = ((i % 120) as f32 + 0.5, (i / 120) as f32 + 0.5);
                let inside = bounds.shrink(1.0).contains_point(x, y);
                if inside || !bounds.expand(3.0).contains_point(x, y) {
                    assert_eq!(before, after, "{display:?}, at {x},{y} of {bounds:?}");
                }
            }
            let (x, y) = bounds.center_top();
            let above = (y as usize - 1) * 120 + x as usize;
            assert_eq!(focused[above], skia_safe::Color::RED, "{display:?}, {bounds:?}");

            // Losing focus clears the outline again.
            backend.with_current(Entity::root(), |cx| cx.focus_with_visibility(true));
            assert_eq!(paint(&mut backend), unfocused, "{display:?}");
        }
    }

    #[test]
    fn rich_span_background_is_drawn_under_aligned_text() {
        let mut cx = Context::default();
        cx.windows.insert(Entity::root(), Default::default());
        cx.add_stylesheet("text-span { background-color: #0000ff; }").unwrap();
        let span = std::cell::Cell::new(Entity::null());
        Label::rich(&mut cx, "lead ", |cx| {
            span.set(TextSpan::new(cx, "span", |_| {}).entity());
        })
        .width(Pixels(200.0))
        .text_align(TextAlign::Center);
        let mut backend = crate::backend::BackendContext::new(cx);
        backend.set_window_size(Entity::root(), 220.0, 60.0);
        backend.process_style_updates();
        backend.process_visual_updates();
        let mut surface = skia_safe::surfaces::raster_n32_premul((220, 60)).unwrap();
        let mut dirty = skia_safe::surfaces::raster_n32_premul((220, 60)).unwrap();
        assert!(backend.draw(Entity::root(), &mut surface, &mut dirty));

        let bounds = backend.0.cache.get_bounds(span.get());
        let pixels = surface.peek_pixels().unwrap();
        let mut blue = 0;
        let mut non_blue = 0;
        for y in bounds.y.ceil() as i32..bounds.bottom().floor() as i32 {
            for x in bounds.x.ceil() as i32..bounds.right().floor() as i32 {
                if pixels.get_color((x, y)) == skia_safe::Color::BLUE {
                    blue += 1;
                } else {
                    non_blue += 1;
                }
            }
        }
        assert!(blue > 0, "span background is missing");
        assert!(non_blue > 0, "span text is obscured by its background");
    }

    #[test]
    fn ellipsis_marker_is_painted_within_label_width() {
        let render = |hide_marker| {
            let mut cx = Context::default();
            cx.windows.insert(Entity::root(), Default::default());
            let label = Label::new(&mut cx, "a long nonwrapping label")
                .width(Pixels(60.0))
                .height(Pixels(40.0))
                .text_wrap(false)
                .text_overflow(TextOverflow::Ellipsis)
                .entity();
            let mut backend = crate::backend::BackendContext::new(cx);
            backend.set_window_size(Entity::root(), 150.0, 60.0);
            backend.process_style_updates();
            backend.process_visual_updates();
            let bounds = backend.0.cache.get_bounds(label);
            let shaped = backend.0.text_context.text_shaped.get_mut(label).unwrap();
            assert!(shaped.line_ellipsis[0].is_some());
            if hide_marker {
                shaped.ellipsis_runs.clear();
            }
            let mut surface = skia_safe::surfaces::raster_n32_premul((150, 60)).unwrap();
            let mut dirty = skia_safe::surfaces::raster_n32_premul((150, 60)).unwrap();
            assert!(backend.draw(Entity::root(), &mut surface, &mut dirty));
            let pixels = surface.peek_pixels().unwrap();
            let pixels = (0..60 * 150)
                .map(|i| pixels.get_color((i % 150, i / 150)))
                .collect::<Vec<_>>();
            (pixels, bounds)
        };
        let (with_marker, bounds) = render(false);
        let (without_marker, _) = render(true);
        let mut changed = 0;
        for (index, (a, b)) in with_marker.iter().zip(&without_marker).enumerate() {
            if a != b {
                let x = (index % 150) as f32;
                assert!(x >= bounds.x && x < bounds.right());
                changed += 1;
            }
        }
        assert!(changed > 0, "ellipsis marker was not painted");
    }

    #[test]
    fn ellipsized_rich_runs_match_plain_text() {
        let render = |rich| {
            let mut cx = Context::default();
            cx.windows.insert(Entity::root(), Default::default());
            let label = if rich {
                Label::rich(&mut cx, "a long ", |cx| {
                    TextSpan::new(cx, "nonwrapping label", |_| {});
                })
            } else {
                Label::new(&mut cx, "a long nonwrapping label")
            };
            let label = label
                .width(Pixels(60.0))
                .height(Pixels(40.0))
                .text_wrap(false)
                .text_overflow(TextOverflow::Ellipsis)
                .entity();
            let mut backend = crate::backend::BackendContext::new(cx);
            backend.set_window_size(Entity::root(), 150.0, 60.0);
            backend.process_style_updates();
            backend.process_visual_updates();
            let shaped = backend.0.text_context.text_shaped.get(label).unwrap();
            assert!(shaped.line_ellipsis[0].is_some());
            if rich {
                assert!(shaped.line_runs[0].len() > 1);
            }
            let mut surface = skia_safe::surfaces::raster_n32_premul((150, 60)).unwrap();
            let mut dirty = skia_safe::surfaces::raster_n32_premul((150, 60)).unwrap();
            assert!(backend.draw(Entity::root(), &mut surface, &mut dirty));
            let pixels = surface.peek_pixels().unwrap();
            (0..60 * 150).map(|i| pixels.get_color((i % 150, i / 150))).collect::<Vec<_>>()
        };
        assert_eq!(render(true), render(false));
    }

    #[test]
    fn a_backdrop_filter_on_a_span_leaves_its_label_alone() {
        let paint = |css: &'static str| {
            let mut cx = Context::default();
            cx.windows.insert(Entity::root(), Default::default());
            cx.add_stylesheet(css).unwrap();
            Label::rich(&mut cx, "lead ", |cx| {
                TextSpan::new(cx, "span", |_| {});
            });
            let mut backend = crate::backend::BackendContext::new(cx);
            backend.set_window_size(Entity::root(), 120.0, 60.0);
            let mut surface = skia_safe::surfaces::raster_n32_premul((120, 60)).unwrap();
            let mut dirty = skia_safe::surfaces::raster_n32_premul((120, 60)).unwrap();
            backend.process_style_updates();
            backend.process_visual_updates();
            assert!(backend.draw(Entity::root(), &mut surface, &mut dirty));
            let pixels = surface.peek_pixels().unwrap();
            (0..60 * 120).map(|i| pixels.get_color((i % 120, i / 120))).collect::<Vec<_>>()
        };

        let plain = paint("");
        assert!(plain.iter().any(|color| *color != plain[plain.len() - 1]), "the text is painted");
        let filtered = paint("text-span { backdrop-filter: blur(6px); }");
        let changed = plain.iter().zip(&filtered).filter(|(a, b)| a != b).count();
        assert_eq!(changed, 0, "pixels changed by the filter");
    }

    const RED: [u8; 4] = [255, 0, 0, 255];

    /// Styles a `.probe` view, a child of a `.parent` view, with `css`, paints the probe's shadows
    /// and background with its bounds at (10, 10, 20, 20) on a 60x40 surface, and returns a lookup
    /// of the painted pixel at (x, y).
    fn paint_probe(css: &str) -> impl Fn(usize, usize) -> [u8; 4] {
        paint_probe_with_image(css, None)
    }

    fn paint_probe_with_image(
        css: &str,
        image_size: Option<(i32, i32)>,
    ) -> impl Fn(usize, usize) -> [u8; 4] {
        paint_probe_with_assets(css, image_size, None, 1.0)
    }

    fn paint_probe_with_assets(
        css: &str,
        image_size: Option<(i32, i32)>,
        svg: Option<&str>,
        scale: f64,
    ) -> impl Fn(usize, usize) -> [u8; 4] {
        use skia_safe::wrapper::PointerWrapper;
        fn svg_state(cx: &Context) -> (skia_safe::svg::Length, skia_safe::svg::Length, (f32, f32)) {
            let id = cx.resource_manager.image_ids.get("image.svg").unwrap();
            let crate::resource::ImageOrSvg::Svg(svg) = &cx.resource_manager.images[id].image
            else {
                panic!("expected an SVG");
            };
            let root = svg.root();
            let size = svg.inner().fContainerSize;
            (*root.width(), *root.height(), (size.fWidth, size.fHeight))
        }

        let mut cx = Context::default();
        cx.style.dpi_factor = scale;
        if let Some(size) = image_size {
            for (name, color) in
                [("image.png", skia_safe::Color::RED), ("blue.png", skia_safe::Color::BLUE)]
            {
                let mut image = skia_safe::surfaces::raster_n32_premul(size).unwrap();
                image.canvas().clear(color);
                crate::context::ResourceContext::new(&mut cx).load_image(
                    name.into(),
                    image.image_snapshot(),
                    crate::resource::ImageRetentionPolicy::Forever,
                );
            }
        }
        if let Some(svg) = svg {
            assert!(
                crate::context::ResourceContext::new(&mut cx)
                    .load_svg(
                        "image.svg".into(),
                        svg.as_bytes(),
                        crate::resource::ImageRetentionPolicy::Forever,
                    )
                    .is_some()
            );
        }
        let original_svg_state = svg.map(|_| svg_state(&cx));
        cx.add_stylesheet(crate::util::CSS::from_string(css)).unwrap();
        let parent = Element::new(&mut cx).class("parent").entity();
        let probe = cx.with_current(parent, |cx| Element::new(cx).class("probe").entity());
        crate::systems::style_system(&mut cx);
        cx.cache.set_bounds(probe, BoundingBox { x: 10.0, y: 10.0, w: 20.0, h: 20.0 });

        let pixels = paint_entity(&mut cx, probe);
        if let Some(original) = original_svg_state {
            assert_eq!(svg_state(&cx), original);
        }
        pixels
    }

    fn paint_entity(cx: &mut Context, probe: Entity) -> impl Fn(usize, usize) -> [u8; 4] + use<> {
        use skia_safe::{AlphaType, ColorType, ImageInfo};

        let info = ImageInfo::new((60, 40), ColorType::RGBA8888, AlphaType::Premul, None);
        let mut surface = skia_safe::surfaces::raster(&info, None, None).unwrap();
        let mut draw_cx = DrawContext {
            current: probe,
            style: &cx.style,
            cache: &mut cx.cache,
            tree: &cx.tree,
            models: &cx.models,
            views: &mut cx.views,
            resource_manager: &cx.resource_manager,
            text_context: &mut cx.text_context,
            modifiers: &cx.modifiers,
            mouse: &cx.mouse,
            windows: &mut cx.windows,
        };
        draw_cx.draw_shadows(surface.canvas());
        draw_cx.draw_background(surface.canvas());

        let mut pixels = vec![0u8; 60 * 40 * 4];
        assert!(surface.read_pixels(&info, &mut pixels, 60 * 4, (0, 0)));
        move |x, y| {
            let i = (y * 60 + x) * 4;
            [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
        }
    }

    const TEST_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2" viewBox="0 0 4 2" preserveAspectRatio="none"><rect width="4" height="2" fill="#ff0000"/></svg>"##;
    const VIEWBOX_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 2"><rect width="4" height="2" fill="#ff0000"/></svg>"##;

    fn paint_svg_view(
        svg: &'static str,
        css: &str,
        scale: f64,
    ) -> impl Fn(usize, usize) -> [u8; 4] {
        let mut cx = Context::default();
        cx.style.dpi_factor = scale;
        cx.add_stylesheet(include_str!("../../resources/themes/default_layout.css")).unwrap();
        cx.add_stylesheet(crate::util::CSS::from_string(css)).unwrap();
        let probe = Svg::new(&mut cx, svg).class("probe").entity();
        crate::systems::style_system(&mut cx);
        cx.cache.set_bounds(probe, BoundingBox { x: 10.0, y: 10.0, w: 20.0, h: 20.0 });
        paint_entity(&mut cx, probe)
    }

    #[test]
    fn svg_views_fit_their_bounds_and_allow_background_overrides() {
        const ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><rect x="20" width="4" height="24" fill="#ff0000"/></svg>"##;
        const WIDE_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2" viewBox="0 0 4 2"><rect width="4" height="2" fill="#ff0000"/></svg>"##;

        for scale in [1.0, 2.0] {
            let pixel = paint_svg_view(ICON, "", scale);
            assert_eq!(pixel(28, 20), RED, "scale {scale}");
            assert_eq!(pixel(25, 20), [0, 0, 0, 0], "scale {scale}");
        }

        let pixel = paint_svg_view(TEST_SVG, "", 1.0);
        assert_eq!(pixel(11, 11), RED);
        assert_eq!(pixel(28, 28), RED);

        for svg in [WIDE_SVG, VIEWBOX_SVG] {
            let pixel = paint_svg_view(svg, "", 1.0);
            assert_eq!(pixel(11, 11), [0, 0, 0, 0]);
            assert_eq!(pixel(11, 16), RED);
            assert_eq!(pixel(28, 23), RED);
            assert_eq!(pixel(28, 28), [0, 0, 0, 0]);
        }

        let pixel = paint_svg_view(TEST_SVG, ".probe { background-size: 4px 4px; }", 1.0);
        assert_eq!(pixel(11, 11), RED);
        assert_eq!(pixel(15, 11), [0, 0, 0, 0]);

        let pixel = paint_svg_view(
            TEST_SVG,
            ".probe { background-size: 4px 4px; background-repeat: repeat; }",
            1.0,
        );
        assert_eq!(pixel(15, 11), RED);
    }

    #[test]
    fn unresolved_background_calculations_do_not_panic() {
        for image in [
            "url(image.png)",
            "url(image.svg)",
            "linear-gradient(red, red)",
            "radial-gradient(red, red)",
        ] {
            for declaration in [
                "background-size: calc(10px + 1em) 20px",
                "background-size: 20px calc(10px + 1em)",
                "background-position: calc(10px + 1em) 0",
                "background-position: 0 calc(10px + 1em)",
            ] {
                let css = format!(
                    ".probe {{ background-color: lime; background-image: {image};
                     background-position: left top; background-size: 4px 4px;
                     background-repeat: no-repeat; {declaration}; }}"
                );
                let pixel = paint_probe_with_assets(&css, Some((4, 2)), Some(TEST_SVG), 1.0);
                assert_eq!(pixel(11, 11), RED, "{css}");
                assert_eq!(pixel(15, 15), [0, 255, 0, 255], "{css}");
            }
        }
        for gradient in [
            "linear-gradient(red calc(10px + 1em), red)",
            "radial-gradient(red calc(10px + 1em), red)",
        ] {
            let css = format!(".probe {{ background-color: lime; background-image: {gradient}; }}");
            let pixel = paint_probe(&css);
            assert_eq!(pixel(15, 15), [0, 255, 0, 255], "{css}");
        }
    }

    #[test]
    fn svg_background_size_and_position() {
        for (size, position, inside, outside) in [
            ("auto auto", "left top", (13, 11), (14, 11)),
            ("8px auto", "left top", (17, 13), (18, 13)),
            ("auto 8px", "right bottom", (14, 22), (13, 22)),
            ("contain", "left top", (29, 19), (29, 20)),
            ("cover", "center", (10, 29), (30, 29)),
            ("0 5px", "left top", (10, 10), (29, 29)),
        ] {
            let css =
                format!(".probe {{ background: url(image.svg) {position} / {size} no-repeat; }}");
            let pixel = paint_probe_with_assets(&css, None, Some(TEST_SVG), 1.0);
            assert_eq!(
                pixel(inside.0, inside.1),
                if size == "0 5px" { [0, 0, 0, 0] } else { RED },
                "{css}"
            );
            assert_eq!(pixel(outside.0, outside.1), [0, 0, 0, 0], "{css}");
        }
        let pixel = paint_probe_with_assets(
            ".probe { background: url(image.svg) left top / auto auto no-repeat; }",
            None,
            Some(TEST_SVG),
            2.0,
        );
        assert_eq!(pixel(17, 13), RED);
        assert_eq!(pixel(18, 13), [0, 0, 0, 0]);

        let pixel = paint_probe_with_assets(
            ".probe { background: url(image.svg) left top / auto auto no-repeat; }",
            None,
            Some(VIEWBOX_SVG),
            1.0,
        );
        assert_eq!(pixel(29, 19), RED);
        assert_eq!(pixel(29, 20), [0, 0, 0, 0]);

        let pixel = paint_probe_with_assets(
            ".probe { background: url(image.svg) left top / 8px 8px no-repeat; }",
            None,
            Some(VIEWBOX_SVG),
            1.0,
        );
        assert_eq!(pixel(11, 11), [0, 0, 0, 0]);
        assert_eq!(pixel(11, 12), RED);
        assert_eq!(pixel(11, 15), RED);
        assert_eq!(pixel(11, 16), [0, 0, 0, 0]);

        let fixed_no_viewbox = r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2"><rect width="4" height="2" fill="#ff0000"/></svg>"##;
        let pixel = paint_probe_with_assets(
            ".probe { background: url(image.svg) left top / 8px 8px no-repeat; }",
            None,
            Some(fixed_no_viewbox),
            1.0,
        );
        assert_eq!(pixel(11, 11), RED);
        assert_eq!(pixel(17, 17), RED);
        assert_eq!(pixel(18, 17), [0, 0, 0, 0]);

        let width_only = r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" viewBox="0 0 4 2"><rect width="4" height="2" fill="#ff0000"/></svg>"##;
        let pixel = paint_probe_with_assets(
            ".probe { background: url(image.svg) left top / auto auto no-repeat; }",
            None,
            Some(width_only),
            1.0,
        );
        assert_eq!(pixel(13, 11), RED);
        assert_eq!(pixel(14, 11), [0, 0, 0, 0]);

        let no_size = r##"<svg xmlns="http://www.w3.org/2000/svg"><rect width="100%" height="100%" fill="#ff0000"/></svg>"##;
        let pixel = paint_probe_with_assets(
            ".probe { background: url(image.svg) left top / auto auto no-repeat; }",
            None,
            Some(no_size),
            1.0,
        );
        assert_eq!(pixel(29, 29), RED);

        let percent_size = r##"<svg xmlns="http://www.w3.org/2000/svg" width="50%" height="50%"><rect width="100%" height="100%" fill="#ff0000"/></svg>"##;
        let pixel = paint_probe_with_assets(
            ".probe { background: url(image.svg) left top / 8px 8px no-repeat; }",
            None,
            Some(percent_size),
            1.0,
        );
        assert_eq!(pixel(17, 17), RED);

        let width_only_no_ratio = r##"<svg xmlns="http://www.w3.org/2000/svg" width="4"><rect width="100%" height="100%" fill="#ff0000"/></svg>"##;
        let pixel = paint_probe_with_assets(
            ".probe { background: url(image.svg) left top / auto auto no-repeat; }",
            None,
            Some(width_only_no_ratio),
            1.0,
        );
        assert_eq!(pixel(13, 29), RED);
        assert_eq!(pixel(14, 29), [0, 0, 0, 0]);

        let absolute_units = r##"<svg xmlns="http://www.w3.org/2000/svg" width="3pt" height="1.5pt"><rect width="100%" height="100%" fill="#ff0000"/></svg>"##;
        let pixel = paint_probe_with_assets(
            ".probe { background: url(image.svg) left top / auto auto no-repeat; }",
            None,
            Some(absolute_units),
            1.0,
        );
        assert_eq!(pixel(13, 11), RED);
        assert_eq!(pixel(14, 11), [0, 0, 0, 0]);
    }

    #[test]
    fn svg_background_repeat_layers_and_tint() {
        for (repeat, inside, outside) in [
            ("no-repeat", (14, 14), (11, 14)),
            ("repeat-x", (11, 14), (11, 11)),
            ("repeat-y", (14, 11), (11, 11)),
            ("repeat", (11, 11), (30, 11)),
        ] {
            let css = format!(
                ".probe {{ background-image: none, none, url(image.svg);
                 background-position: 4px 4px, right bottom; background-size: 4px 4px, 0 0;
                 background-repeat: {repeat}, no-repeat; }}"
            );
            let pixel = paint_probe_with_assets(&css, None, Some(TEST_SVG), 1.0);
            assert_eq!(pixel(inside.0, inside.1), RED, "{css}");
            assert_eq!(pixel(outside.0, outside.1), [0, 0, 0, 0], "{css}");
        }
    }

    #[test]
    fn background_repeat_space_and_round_render_each_image_type() {
        for image in [
            "url(image.png)",
            "url(image.svg)",
            "linear-gradient(red, red)",
            "radial-gradient(red, red)",
        ] {
            let css = format!(".probe {{ background: none, {image} center / 6px 6px space; }}");
            let pixel = paint_probe_with_assets(&css, Some((4, 2)), Some(TEST_SVG), 1.0);
            for (x, y) in [(10, 10), (17, 17), (29, 29)] {
                assert_eq!(pixel(x, y), RED, "{css} at ({x}, {y})");
            }
            for (x, y) in [(16, 10), (10, 16), (23, 17)] {
                assert_eq!(pixel(x, y), [0, 0, 0, 0], "{css} at ({x}, {y})");
            }

            let css = format!(
                ".probe {{ background: {image} right bottom / 12px 4px space no-repeat; }}"
            );
            let pixel = paint_probe_with_assets(&css, Some((4, 2)), Some(TEST_SVG), 1.0);
            assert_eq!(pixel(18, 26), RED, "{css}");
            assert_eq!(pixel(17, 26), [0, 0, 0, 0], "{css}");
            assert_eq!(pixel(18, 25), [0, 0, 0, 0], "{css}");

            let css =
                format!(".probe {{ background: {image} left top / 8px 4px round no-repeat; }}");
            let pixel = paint_probe_with_assets(&css, Some((4, 2)), Some(TEST_SVG), 1.0);
            assert_eq!(pixel(10, 10), RED, "{css}");
            assert_eq!(pixel(29, 13), RED, "{css}");
            assert_eq!(pixel(10, 14), [0, 0, 0, 0], "{css}");
        }

        for image in ["url(image.png)", "url(image.svg)"] {
            let css =
                format!(".probe {{ background: {image} left top / 8px auto round no-repeat; }}");
            let pixel = paint_probe_with_assets(&css, Some((4, 2)), Some(TEST_SVG), 1.0);
            assert_eq!(pixel(11, 12), RED, "{css}");
            assert_ne!(pixel(11, 13), RED, "{css}");
            assert_eq!(pixel(11, 14), [0, 0, 0, 0], "{css}");
        }

        let pixel = paint_probe(
            ".probe { background: linear-gradient(to right, red, blue) left top / 8px 4px round no-repeat; }",
        );
        assert!(pixel(16, 11)[2] > pixel(16, 11)[0]);
        assert!(pixel(17, 11)[0] > pixel(17, 11)[2]);

        let pixel = paint_probe(
            ".probe { background: linear-gradient(to right, red, blue) left top / 40px 4px round no-repeat; }",
        );
        assert!(pixel(28, 11)[2] > pixel(28, 11)[0]);

        let pixel = paint_probe(
            ".probe { background: linear-gradient(to right, red, blue) right top / 6px 4px space no-repeat; }",
        );
        assert!(pixel(10, 11)[0] > pixel(10, 11)[2]);
        assert!(pixel(15, 11)[2] > pixel(15, 11)[0]);
        assert_eq!(pixel(16, 11), [0, 0, 0, 0]);
        assert_eq!(pixel(10, 11), pixel(17, 11));

        let pixel = paint_probe_with_image(
                ".probe { background-image: linear-gradient(rgba(255, 0, 0, 0.5), rgba(255, 0, 0, 0.5)), url(blue.png);
                 background-size: 6px 6px, 20px 20px; background-repeat: space, no-repeat; }",
                Some((4, 2)),
            );
        assert_eq!(pixel(10, 10), [128, 0, 127, 255]);
        assert_eq!(pixel(16, 10), [0, 0, 255, 255]);
    }

    #[test]
    fn background_repeat_space_round_axes_and_scaling() {
        for image in ["url(image.png)", "url(image.svg)", "linear-gradient(red, red)"] {
            let css = format!(".probe {{ background: {image} center / 4px 6px no-repeat space; }}");
            let pixel = paint_probe_with_assets(&css, Some((4, 2)), Some(TEST_SVG), 1.0);
            assert_eq!(pixel(18, 10), RED, "{css}");
            assert_eq!(pixel(18, 16), [0, 0, 0, 0], "{css}");
            assert_eq!(pixel(18, 17), RED, "{css}");
            assert_eq!(pixel(17, 17), [0, 0, 0, 0], "{css}");

            let css =
                format!(".probe {{ background: {image} right bottom / 6px 8px space round; }}");
            let pixel = paint_probe_with_assets(&css, Some((4, 2)), Some(TEST_SVG), 1.0);
            assert_eq!(pixel(10, 29), RED, "{css}");
            assert_eq!(pixel(16, 20), [0, 0, 0, 0], "{css}");
            assert_eq!(pixel(17, 20), RED, "{css}");
        }

        for image in ["url(image.png)", "url(image.svg)"] {
            let css =
                format!(".probe {{ background: {image} left top / auto 8px no-repeat round; }}");
            let pixel = paint_probe_with_assets(&css, Some((4, 2)), Some(TEST_SVG), 1.0);
            assert_eq!(pixel(22, 11), RED, "{css}");
            assert_eq!(pixel(24, 11), [0, 0, 0, 0], "{css}");
        }

        let pixel = paint_probe_with_assets(
            ".probe { background-image: none, none, url(image.png);
             background-size: 3px 2px; background-repeat: space no-repeat, no-repeat; }",
            Some((4, 2)),
            None,
            2.0,
        );
        assert_eq!(pixel(15, 10), RED);
        assert_eq!(pixel(16, 10), [0, 0, 0, 0]);
        assert_eq!(pixel(17, 10), RED);
        assert_eq!(pixel(17, 14), [0, 0, 0, 0]);
    }

    #[test]
    fn background_round_preserves_auto_size_without_intrinsic_ratio() {
        let no_ratio_svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><rect width="100%" height="100%" fill="#ff0000"/></svg>"##;
        for image in ["url(image.svg)", "linear-gradient(red, red)", "radial-gradient(red, red)"] {
            for (size, repeat) in [("8px auto", "round no-repeat"), ("auto 8px", "no-repeat round")]
            {
                let css = format!(".probe {{ background: {image} left top / {size} {repeat}; }}");
                let pixel = paint_probe_with_assets(&css, None, Some(no_ratio_svg), 1.0);
                assert_eq!(pixel(10, 10), RED, "{css}");
                assert_eq!(pixel(29, 29), RED, "{css}");
            }
        }
    }

    #[test]
    fn svg_background_repeat_tint_and_fractional_tiles() {
        for (fill, expected) in [("blue", [0, 0, 255, 255]), ("transparent", RED)] {
            let css = format!(
                ".probe {{ fill: {fill}; background-color: lime; background-image: url(image.svg);
                 background-size: 4px 4px; background-repeat: repeat-x; }}"
            );
            let pixel = paint_probe_with_assets(&css, None, Some(TEST_SVG), 1.0);
            assert_eq!(pixel(11, 11), expected, "{css}");
            assert_eq!(pixel(19, 11), expected, "{css}");
            assert_eq!(pixel(11, 20), [0, 255, 0, 255], "{css}");
        }

        let pixel = paint_probe_with_assets(
            ".probe { background-image: url(image.svg);
             background-position: 0.25px 0.25px; background-size: 2.5px 3.5px; background-repeat: repeat; }",
            None,
            Some(TEST_SVG),
            1.0,
        );
        for y in 10..30 {
            for x in 10..30 {
                assert_eq!(pixel(x, y), RED, "at ({x}, {y})");
            }
        }

        let pixel = paint_probe_with_assets(
            ".probe { background-image: url(image.svg), url(image.svg);
             background-position: left top, right bottom; background-size: auto auto, 8px 4px;
             background-repeat: no-repeat; }",
            None,
            Some(TEST_SVG),
            1.0,
        );
        assert_eq!(pixel(13, 11), RED);
        assert_eq!(pixel(14, 11), [0, 0, 0, 0]);
        assert_eq!(pixel(29, 29), RED);
        assert_eq!(pixel(20, 20), [0, 0, 0, 0]);

        let pixel = paint_probe_with_assets(
            ".probe { fill: blue; background-color: lime; background-image: url(image.svg);
             background-size: 8px 8px; background-repeat: repeat; }",
            None,
            Some(VIEWBOX_SVG),
            1.0,
        );
        assert_eq!(pixel(11, 11), [0, 255, 0, 255]);
        assert_eq!(pixel(11, 12), [0, 0, 255, 255]);
        assert_eq!(pixel(19, 20), [0, 0, 255, 255]);
        assert_eq!(pixel(19, 24), [0, 255, 0, 255]);

        let pixel = paint_probe_with_assets(
            ".probe { corner-radius: 6px; background: url(image.svg) left top / 4px 2px repeat; }",
            None,
            Some(TEST_SVG),
            1.0,
        );
        assert_eq!(pixel(10, 10), [0, 0, 0, 0]);
        assert_eq!(pixel(15, 15), RED);
    }

    #[test]
    fn unitless_zero_background_size_does_not_draw_raster_images() {
        let visible = paint_probe_with_image(
            ".probe { background: url(image.png) left top / 5px 5px no-repeat; }",
            Some((2, 2)),
        );
        assert_eq!(visible(11, 11), RED);
        for css in [
            ".probe { background-image: url(image.png); background-size: 0 0; }",
            ".probe { background-image: url(image.png); background-size: 0; }",
            ".probe { background-image: url(image.png); background-size: auto 0; }",
            ".probe { background: url(image.png) center / 0 0 no-repeat; }",
        ] {
            let pixel = paint_probe_with_image(css, Some((2, 2)));
            assert_eq!(pixel(11, 11), [0, 0, 0, 0], "{css}");
        }
    }

    #[test]
    fn background_size_auto_preserves_raster_image_aspect_ratio() {
        for (css, width, height) in [
            (".probe { background: url(image.png) left top / 8px auto no-repeat; }", 8, 4),
            (".probe { background: url(image.png) left top / 8px no-repeat; }", 8, 4),
            (".probe { background: url(image.png) left top / auto 8px no-repeat; }", 16, 8),
            (
                ".probe { background-image: url(image.png); background-size: auto 8px; background-repeat: no-repeat; }",
                16,
                8,
            ),
            (".probe { background: url(image.png) left top / 50% auto no-repeat; }", 10, 5),
            (".probe { background: url(image.png) left top / auto auto no-repeat; }", 4, 2),
            (".probe { background: url(image.png) left top / 8px 8px no-repeat; }", 8, 8),
        ] {
            let pixel = paint_probe_with_image(css, Some((4, 2)));
            assert_eq!(pixel(10 + width - 1, 10 + height - 1), RED, "{css}");
            assert_eq!(pixel(10 + width, 10 + height - 1), [0, 0, 0, 0], "{css}");
            assert_eq!(pixel(10 + width - 1, 10 + height), [0, 0, 0, 0], "{css}");
        }

        let positioned = paint_probe_with_image(
            ".probe { background: url(image.png) right bottom / 8px auto no-repeat; }",
            Some((4, 2)),
        );
        assert_eq!(positioned(22, 26), RED);
        assert_eq!(positioned(21, 26), [0, 0, 0, 0]);
        assert_eq!(positioned(22, 25), [0, 0, 0, 0]);
    }

    #[test]
    fn background_size_cycles_across_image_layers_including_none() {
        let cases = [
            (
                ".probe { background-image: url(image.png), url(image.png);
                 background-position: left top, right top;
                 background-size: 8px 8px; background-repeat: no-repeat; }",
                (28, 17),
                (21, 17),
            ),
            (
                ".probe { background-image: url(image.png), url(image.png), url(image.png);
                 background-position: 0 0, 7px 0, 14px 0;
                 background-size: 2px 2px, 4px 4px; background-repeat: no-repeat; }",
                (25, 11),
                (26, 11),
            ),
            (
                ".probe { background-image: none, url(image.png);
                 background-size: 2px 2px, 8px 8px; background-repeat: no-repeat; }",
                (17, 17),
                (18, 17),
            ),
            (
                ".probe { background-image: url(image.png), none, url(image.png);
                 background-position: 0 0, 6px 0, 12px 0;
                 background-size: 2px 2px, 4px 4px, 6px 6px; background-repeat: no-repeat; }",
                (27, 15),
                (28, 15),
            ),
        ];
        for (css, inside, outside) in cases {
            let pixel = paint_probe_with_image(css, Some((4, 2)));
            assert_eq!(pixel(inside.0, inside.1), RED, "{css}");
            assert_eq!(pixel(outside.0, outside.1), [0, 0, 0, 0], "{css}");
        }
    }

    #[test]
    fn background_position_and_repeat_cycle_across_layers() {
        for (css, inside, outside) in [
            (
                ".probe { background-image: none, none, url(image.png);
                 background-position: left top, right bottom;
                 background-size: 2px 2px; background-repeat: no-repeat; }",
                (10, 10),
                (28, 28),
            ),
            (
                ".probe { background-image: url(image.png), url(image.png), url(image.png);
                 background-position: left top, right bottom;
                 background-size: 0 0, 0 0, 2px 2px; background-repeat: no-repeat; }",
                (10, 10),
                (28, 28),
            ),
            (
                ".probe { background-image: none, none, none, none, url(image.png);
                 background-position: left top, right bottom;
                 background-size: 2px 2px; background-repeat: no-repeat; }",
                (10, 10),
                (28, 28),
            ),
            (
                ".probe { background-image: none, none, url(image.png);
                 background-size: 2px 2px; background-repeat: repeat-x, no-repeat; }",
                (25, 10),
                (25, 13),
            ),
            (
                ".probe { background-image: none, none, url(image.png);
                 background-size: 2px 2px; background-repeat: no-repeat, repeat-y; }",
                (10, 10),
                (10, 20),
            ),
            (
                ".probe { background-image: none, none, none, none, url(image.png);
                 background-size: 2px 2px; background-repeat: repeat-y, no-repeat; }",
                (10, 20),
                (15, 20),
            ),
            (
                ".probe { background-image: none, none, url(image.png); background-size: 2px 2px; }",
                (29, 29),
                (30, 29),
            ),
        ] {
            let pixel = paint_probe_with_image(css, Some((4, 2)));
            assert_eq!(pixel(inside.0, inside.1), RED, "{css}");
            assert_eq!(pixel(outside.0, outside.1), [0, 0, 0, 0], "{css}");
        }
    }

    #[test]
    fn absolute_lengths_size_and_position_background_layers() {
        for image in ["url(image.png)", "url(image.svg)", "linear-gradient(red, red)"] {
            let css = format!(".probe {{ background: {image} 3pt 1.5pt / 6pt 3pt no-repeat; }}");
            let pixel = paint_probe_with_assets(&css, Some((4, 2)), Some(TEST_SVG), 1.0);
            assert_eq!(pixel(14, 12), RED, "{css}");
            assert_eq!(pixel(21, 15), RED, "{css}");
            assert_eq!(pixel(13, 12), [0, 0, 0, 0], "{css}");
            assert_eq!(pixel(22, 15), [0, 0, 0, 0], "{css}");
            assert_eq!(pixel(14, 16), [0, 0, 0, 0], "{css}");

            let css = format!(".probe {{ background: {image} left top / 6pt 3pt no-repeat; }}");
            let pixel = paint_probe_with_assets(&css, Some((4, 2)), Some(TEST_SVG), 2.0);
            assert_eq!(pixel(25, 17), RED, "{css}");
            assert_eq!(pixel(26, 17), [0, 0, 0, 0], "{css}");
            assert_eq!(pixel(25, 18), [0, 0, 0, 0], "{css}");
        }
    }

    #[test]
    fn absolute_lengths_match_pixels_for_rounded_corners() {
        let points = paint_probe(".probe { background-color: red; border-radius: 6pt; }");
        let pixels = paint_probe(".probe { background-color: red; border-radius: 8px; }");
        assert_eq!(points(10, 10), [0, 0, 0, 0]);
        assert_eq!(points(15, 15), RED);
        for y in 10..30 {
            for x in 10..30 {
                assert_eq!(points(x, y), pixels(x, y), "at ({x}, {y})");
            }
        }
    }

    #[test]
    fn absolute_lengths_position_gradient_stops() {
        let pixel = paint_probe(
            ".probe { background: linear-gradient(to right, red 3pt, blue 6pt) left top / 12px 4px no-repeat; }",
        );
        assert_eq!(pixel(11, 11), RED);
        assert_eq!(pixel(19, 11), [0, 0, 255, 255]);
        let middle = pixel(16, 11);
        assert!(middle[0] > 0 && middle[2] > 0, "{middle:?}");
    }

    #[test]
    fn background_edge_offsets_position_each_layer_type() {
        for image in ["url(image.png)", "url(image.svg)", "linear-gradient(red, red)"] {
            for (position, inside, outside) in [
                ("right 3px bottom 2px", (23, 24), (22, 24)),
                ("bottom 50% right 25%", (22, 18), (21, 18)),
                ("left 3px bottom", (13, 26), (12, 26)),
                ("center right 3px", (23, 18), (22, 18)),
                ("bottom 2px center", (18, 24), (17, 24)),
            ] {
                let css = format!(
                    ".probe {{ background: none, {image} {position} / 4px 4px no-repeat; }}"
                );
                let pixel = paint_probe_with_assets(&css, Some((4, 2)), Some(TEST_SVG), 1.0);
                assert_eq!(pixel(inside.0, inside.1), RED, "{css}");
                assert_eq!(pixel(outside.0, outside.1), [0, 0, 0, 0], "{css}");
            }
        }

        let pixel = paint_probe_with_image(
            ".probe { background-image: none, none, url(image.png);
             background-position: right 3px bottom 2px, left top;
             background-size: 4px 4px; background-repeat: no-repeat; }",
            Some((4, 2)),
        );
        assert_eq!(pixel(23, 24), RED);
        assert_eq!(pixel(22, 24), [0, 0, 0, 0]);

        let pixel = paint_probe_with_image(
            ".probe { background: url(image.png) right 2px bottom 2px / 30px 4px no-repeat; }",
            Some((4, 2)),
        );
        assert_eq!(pixel(27, 24), RED);
        assert_eq!(pixel(28, 24), [0, 0, 0, 0]);

        let pixel = paint_probe_with_image(
            ".probe { background: url(image.png) right 150% bottom 2px / 30px 4px no-repeat; }",
            Some((4, 2)),
        );
        assert_eq!(pixel(15, 24), RED);
        assert_eq!(pixel(14, 24), [0, 0, 0, 0]);

        let pixel = paint_probe_with_assets(
            ".probe { background: url(image.png) right 2px bottom 2px / 4px 4px no-repeat; }",
            Some((4, 2)),
            None,
            2.0,
        );
        assert_eq!(pixel(18, 18), RED);
        assert_eq!(pixel(17, 18), [0, 0, 0, 0]);
    }

    #[test]
    fn gradient_background_size_and_position() {
        for gradient in ["linear-gradient(red, red)", "radial-gradient(red, red)"] {
            for (size, position, inside, outside, expected) in [
                ("8px 6px", "right bottom", (27, 27), (21, 27), RED),
                ("50% auto", "center", (15, 11), (14, 11), RED),
                ("auto 25%", "left top", (29, 14), (29, 15), RED),
                ("40px 6px", "right bottom", (10, 27), (10, 23), RED),
                ("contain", "left top", (29, 29), (30, 29), RED),
                ("cover", "left top", (29, 29), (30, 29), RED),
                ("0 5px", "left top", (10, 10), (29, 29), [0, 0, 0, 0]),
                ("5px 0", "left top", (10, 10), (29, 29), [0, 0, 0, 0]),
            ] {
                let css = format!(
                    ".probe {{ background-image: {gradient}; background-size: {size}; \
                     background-position: {position}; background-repeat: no-repeat; }}"
                );
                let pixel = paint_probe(&css);
                assert_eq!(pixel(inside.0, inside.1), expected, "{css}");
                assert_eq!(pixel(outside.0, outside.1), [0, 0, 0, 0], "{css}");
            }
        }

        let pixel = paint_probe(
            ".probe { background: linear-gradient(red, red) right bottom / 8px 6px no-repeat; }",
        );
        assert_eq!(pixel(27, 27), RED);
        assert_eq!(pixel(21, 27), [0, 0, 0, 0]);

        let gradient = paint_probe(
            ".probe { background: linear-gradient(red, red) 0.25px 0.25px / 4.5px 4.5px no-repeat; }",
        );
        let image = paint_probe_with_image(
            ".probe { background: url(image.png) 0.25px 0.25px / 4.5px 4.5px no-repeat; }",
            Some((4, 4)),
        );
        for y in 10..16 {
            for x in 10..16 {
                for (gradient, image) in gradient(x, y).into_iter().zip(image(x, y)) {
                    assert!(gradient.abs_diff(image) <= 1, "at ({x}, {y})");
                }
            }
        }
    }

    #[test]
    fn gradient_background_repeat_and_layer_lists() {
        for (repeat, inside, outside) in [
            ("no-repeat", (14, 14), (11, 14)),
            ("repeat-x", (11, 14), (11, 11)),
            ("repeat-y", (14, 11), (11, 11)),
            ("repeat", (11, 11), (30, 11)),
        ] {
            let css = format!(
                ".probe {{ background-image: none, none, linear-gradient(to right, red, blue);
                 background-position: 4px 4px, right bottom; background-size: 4px 4px, 0 0;
                 background-repeat: {repeat}, no-repeat; }}"
            );
            let pixel = paint_probe(&css);
            assert_ne!(pixel(inside.0, inside.1), [0, 0, 0, 0], "{css}");
            assert_eq!(pixel(outside.0, outside.1), [0, 0, 0, 0], "{css}");
            if repeat == "repeat" || repeat == "repeat-x" {
                assert_eq!(pixel(10, 14), pixel(14, 14), "{css}");
                assert_ne!(pixel(10, 14), pixel(12, 14), "{css}");
            }
        }

        let pixel = paint_probe(
                ".probe { background-image: radial-gradient(red, blue);
                 background-position: -2px -2px; background-size: 4px 4px; background-repeat: repeat; }",
            );
        assert_eq!(pixel(11, 11), pixel(15, 15));
        assert_ne!(pixel(10, 10), pixel(11, 11));

        let pixel = paint_probe(
                ".probe { background-image: linear-gradient(to right, red, blue);
                 background-position: 0.5px 0.5px; background-size: 4px 4px; background-repeat: repeat-x; }",
            );
        assert_eq!(pixel(11, 11), pixel(15, 11));
        assert_ne!(pixel(11, 11), pixel(13, 11));
        assert_eq!(pixel(11, 15), [0, 0, 0, 0]);

        let pixel = paint_probe(
            ".probe { background-image: linear-gradient(to right, red, blue);
                 background-size: 2.5px 4px; background-repeat: repeat-x; }",
        );
        assert_eq!(pixel(10, 11), pixel(15, 11));
        assert_ne!(pixel(10, 11), pixel(11, 11));

        let pixel = paint_probe(
            ".probe { background-image: linear-gradient(red, red);
             background-position: 0.25px 0.25px; background-size: 2.5px 3.5px; background-repeat: repeat; }",
        );
        for y in 10..30 {
            for x in 10..30 {
                assert_eq!(pixel(x, y), RED, "at ({x}, {y})");
            }
        }

        let pixel = paint_probe_with_image(
                ".probe { background-image: none, linear-gradient(rgba(255, 0, 0, 0.5), rgba(255, 0, 0, 0.5)), url(blue.png);
                 background-size: 0 0, 4px 4px, 20px 20px;
                 background-position: left top; background-repeat: no-repeat, repeat, no-repeat; }",
                Some((4, 2)),
            );
        assert_eq!(pixel(11, 11), [128, 0, 127, 255]);
        assert_eq!(pixel(19, 19), [128, 0, 127, 255]);
    }

    #[test]
    fn background_image_layers_paint_first_on_top() {
        let pixel = paint_probe_with_image(
            ".probe { background-color: lime; background-image: url(image.png), url(blue.png);
             background-size: 4px 4px, 10px 10px; background-repeat: no-repeat; }",
            Some((4, 2)),
        );
        assert_eq!(pixel(11, 11), RED);
        assert_eq!(pixel(15, 15), [0, 0, 255, 255]);
        assert_eq!(pixel(25, 25), [0, 255, 0, 255]);

        let pixel = paint_probe_with_image(
            ".probe { background-image: url(blue.png), url(image.png);
             background-size: 4px 4px, 10px 10px; background-repeat: no-repeat; }",
            Some((4, 2)),
        );
        assert_eq!(pixel(11, 11), [0, 0, 255, 255]);
        assert_eq!(pixel(15, 15), RED);

        let pixel = paint_probe_with_image(
            ".probe { background-image: none, url(image.png), url(blue.png);
             background-position: left top, right top, left top;
             background-size: 0 0, 4px 4px, 10px 10px; background-repeat: no-repeat; }",
            Some((4, 2)),
        );
        assert_eq!(pixel(27, 11), RED);
        assert_eq!(pixel(11, 11), [0, 0, 255, 255]);
        assert_eq!(pixel(25, 11), [0, 0, 0, 0]);
    }

    #[test]
    fn background_layers_composite_images_and_gradients() {
        let pixel = paint_probe_with_image(
            ".probe { background-image: url(image.png), linear-gradient(blue, blue);
             background-size: 4px 4px, auto auto; background-repeat: no-repeat; }",
            Some((4, 2)),
        );
        assert_eq!(pixel(11, 11), RED);
        assert_eq!(pixel(20, 20), [0, 0, 255, 255]);

        let pixel = paint_probe_with_image(
            ".probe { background-image: linear-gradient(rgba(255, 0, 0, 0.5), rgba(255, 0, 0, 0.5)), url(blue.png);
             background-size: 10px 10px; background-repeat: no-repeat; }",
            Some((4, 2)),
        );
        assert_eq!(pixel(11, 11), [128, 0, 127, 255]);
    }

    #[test]
    fn layered_background_shorthand_renders_in_layer_order() {
        let pixel = paint_probe_with_image(
            ".probe { background: none,
                     url(image.png) left top / 4px 4px no-repeat,
                     linear-gradient(blue, blue) left top / 10px 10px no-repeat lime; }",
            Some((4, 2)),
        );
        assert_eq!(pixel(11, 11), RED);
        assert_eq!(pixel(15, 15), [0, 0, 255, 255]);
        assert_eq!(pixel(25, 25), [0, 255, 0, 255]);
    }

    #[test]
    fn standard_box_shadow_values_render_and_none_clears() {
        let direct = paint_probe(".probe { box-shadow: red 20px 0; }");
        assert_eq!(direct(40, 20), RED);

        let custom = paint_probe(".probe { --shadow: red 20px 0; box-shadow: var(--shadow); }");
        assert_eq!(custom(40, 20), RED);

        let fallback = paint_probe(".probe { box-shadow: var(--missing, red 20px 0); }");
        assert_eq!(fallback(40, 20), RED);

        let none = paint_probe(".probe { box-shadow: red 20px 0; box-shadow: none; }");
        assert_eq!(none(40, 20), [0, 0, 0, 0]);

        let variable_none =
            paint_probe(".probe { --shadow: none; box-shadow: var(--shadow, red 20px 0); }");
        assert_eq!(variable_none(40, 20), [0, 0, 0, 0]);

        let fallback_none = paint_probe(".probe { box-shadow: var(--missing, none); }");
        assert_eq!(fallback_none(40, 20), [0, 0, 0, 0]);
    }

    #[test]
    fn currentcolor_background_follows_the_font_color() {
        let pixel = paint_probe(".probe { color: red; background-color: currentcolor; }");
        assert_eq!(pixel(20, 20), RED);
    }

    #[test]
    fn currentcolor_shadow_follows_the_font_color() {
        let pixel = paint_probe(".probe { color: red; shadow: 20px 0px currentcolor; }");
        assert_eq!(pixel(40, 20), RED);
    }

    #[test]
    fn shadow_without_a_color_follows_the_font_color() {
        let pixel = paint_probe(".probe { color: red; shadow: 20px 0px; }");
        assert_eq!(pixel(40, 20), RED);
    }

    #[test]
    fn currentcolor_follows_an_inherited_font_color() {
        let pixel = paint_probe(
            ".parent { color: red; }
            .probe { background-color: currentcolor; shadow: 20px 0px currentcolor; }",
        );
        assert_eq!(pixel(20, 20), RED);
        assert_eq!(pixel(40, 20), RED);
    }

    #[test]
    fn each_shadow_in_a_list_resolves_its_own_color() {
        // A 2px spread ring without a color around the box, over an explicit offset shadow.
        let pixel =
            paint_probe(".probe { color: red; shadow: 0px 0px 0px 2px, 20px 0px rgb(0, 255, 0); }");
        // Inside the ring on the left, where the offset shadow does not reach.
        assert_eq!(pixel(9, 20), RED);
        // Inside the offset shadow, beyond the ring on the right.
        assert_eq!(pixel(40, 20), [0, 255, 0, 255]);
    }

    #[test]
    fn explicit_background_and_shadow_colors_ignore_the_font_color() {
        let pixel = paint_probe(
            ".probe { color: red; background-color: blue; shadow: 20px 0px rgb(0, 255, 0); }",
        );
        assert_eq!(pixel(20, 20), [0, 0, 255, 255]);
        assert_eq!(pixel(40, 20), [0, 255, 0, 255]);

        let pixel = paint_probe(".probe { color: red; shadow: 20px 0px transparent; }");
        assert_eq!(pixel(40, 20), [0, 0, 0, 0]);
    }

    use crate::backend::BackendContext;

    fn renderer_rect(cx: &mut Context, x: f32, width: f32, color: Color) -> Entity {
        Element::new(cx)
            .position_type(PositionType::Absolute)
            .left(Pixels(x))
            .top(Pixels(0.0))
            .width(Pixels(width))
            .height(Pixels(16.0))
            .background_color(color)
            .entity()
    }

    fn renderer_backend(cx: Context) -> BackendContext {
        let mut backend = BackendContext::new(cx);
        backend.0.windows.insert(Entity::root(), WindowState::default());
        backend.set_window_size(Entity::root(), 32.0, 16.0);
        backend.process_style_updates();
        backend.process_visual_updates();
        backend
    }

    fn renderer_surfaces() -> (skia_safe::Surface, skia_safe::Surface) {
        (
            skia_safe::surfaces::raster_n32_premul((32, 16)).unwrap(),
            skia_safe::surfaces::raster_n32_premul((32, 16)).unwrap(),
        )
    }

    #[test]
    fn renderer_opacity_percentage_composites_at_half_opacity() {
        let mut cx = Context::new();
        cx.add_stylesheet(".half { opacity: 50%; }").unwrap();
        let rect = renderer_rect(&mut cx, 0.0, 16.0, Color::red());
        cx.style.set_class(&cx.tree, rect, "half", true);
        let mut backend = renderer_backend(cx);
        let (mut surface, mut dirty) = renderer_surfaces();
        assert!(backend.draw(Entity::root(), &mut surface, &mut dirty));
        assert_eq!(
            surface.peek_pixels().unwrap().get_color((4, 8)),
            skia_safe::Color::from_argb(128, 255, 0, 0)
        );
    }

    // Raised overlapping descendants composite once inside each nested opacity group.
    #[test]
    fn renderer_group_opacity_composites_raised_overlap_once() {
        for (outer_opacity, inner_opacity, alpha) in [(0.5, 1.0, 128), (0.55, 0.6, 84)] {
            let mut cx = Context::new();
            let outer = renderer_rect(&mut cx, 0.0, 24.0, Color::transparent());
            cx.style.opacity.insert(outer, outer_opacity.into());
            let inner =
                cx.with_current(outer, |cx| renderer_rect(cx, 0.0, 24.0, Color::transparent()));
            cx.style.opacity.insert(inner, inner_opacity.into());
            cx.with_current(inner, |cx| {
                renderer_rect(cx, 0.0, 16.0, Color::red());
                let raised = renderer_rect(cx, 8.0, 16.0, Color::blue());
                cx.style.z_index.insert(raised, 5);
            });
            let mut backend = renderer_backend(cx);
            let (mut surface, mut dirty) = renderer_surfaces();
            assert!(backend.draw(Entity::root(), &mut surface, &mut dirty));
            let pixels = surface.peek_pixels().unwrap();
            assert_eq!(pixels.get_color((4, 8)), skia_safe::Color::from_argb(alpha, 255, 0, 0));
            assert_eq!(pixels.get_color((12, 8)), skia_safe::Color::from_argb(alpha, 0, 0, 255));
            assert_eq!(pixels.get_color((20, 8)), skia_safe::Color::from_argb(alpha, 0, 0, 255));
            assert_eq!(pixels.get_color((28, 8)), skia_safe::Color::TRANSPARENT);
        }
    }

    // A raised opacity group retains sibling order and equal-z descendants retain tree order.
    #[test]
    fn renderer_group_opacity_preserves_sibling_and_equal_z_order() {
        let mut cx = Context::new();
        let group = renderer_rect(&mut cx, 0.0, 24.0, Color::transparent());
        cx.style.opacity.insert(group, 0.5.into());
        cx.style.z_index.insert(group, 2);
        cx.with_current(group, |cx| {
            for color in [Color::red(), Color::green(), Color::blue(), Color::white()] {
                let raised = renderer_rect(cx, 0.0, 24.0, color);
                cx.style.z_index.insert(raised, 5);
            }
        });
        let behind = renderer_rect(&mut cx, 0.0, 8.0, Color::red());
        cx.style.z_index.insert(behind, 1);
        let ahead = renderer_rect(&mut cx, 16.0, 8.0, Color::green());
        cx.style.z_index.insert(ahead, 3);
        let mut backend = renderer_backend(cx);
        let (mut surface, mut dirty) = renderer_surfaces();
        assert!(backend.draw(Entity::root(), &mut surface, &mut dirty));
        let pixels = surface.peek_pixels().unwrap();
        assert_eq!(pixels.get_color((4, 8)), skia_safe::Color::from_rgb(255, 128, 128));
        assert_eq!(pixels.get_color((12, 8)), skia_safe::Color::from_argb(128, 255, 255, 255));
        assert_eq!(pixels.get_color((20, 8)), skia_safe::Color::from_rgb(0, 128, 0));
    }

    // Dirty redraws apply changed group opacity and preserve hidden inheritance with a visible override.
    #[test]
    fn renderer_group_opacity_redraws_and_preserves_visibility() {
        let mut cx = Context::new();
        let group = renderer_rect(&mut cx, 0.0, 24.0, Color::transparent());
        cx.style.opacity.insert(group, 0.5.into());
        let raised = cx.with_current(group, |cx| renderer_rect(cx, 0.0, 24.0, Color::blue()));
        cx.style.z_index.insert(raised, 5);
        let visible = cx.with_current(group, |cx| renderer_rect(cx, 16.0, 8.0, Color::red()));
        cx.style.z_index.insert(visible, 6);
        cx.style.visibility.insert(visible, Visibility::Visible);
        let mut backend = renderer_backend(cx);
        let (mut surface, mut dirty) = renderer_surfaces();
        for (opacity, hidden, expected) in
            [(0.5, false, 128), (0.25, false, 64), (0.25, true, 0), (0.5, false, 128)]
        {
            backend.0.style.opacity.insert(group, opacity.into());
            backend
                .0
                .style
                .visibility
                .insert(group, if hidden { Visibility::Hidden } else { Visibility::Visible });
            backend.0.needs_redraw(group);
            backend.process_style_updates();
            backend.process_visual_updates();
            assert!(backend.draw(Entity::root(), &mut surface, &mut dirty));
            let pixels = surface.peek_pixels().unwrap();
            assert_eq!(pixels.get_color((4, 8)).a(), expected);
            assert_eq!(
                pixels.get_color((20, 8)),
                skia_safe::Color::from_argb(if opacity == 0.5 { 128 } else { 64 }, 255, 0, 0,)
            );
        }
    }

    // Backdrop clipping bounds ordinary raised content while a disjoint escaping overlay inherits each ancestor and its own opacity exactly once.
    #[test]
    fn renderer_group_opacity_keeps_backdrop_clipping_escape_separate() {
        for (outer, inner, own, blue_alpha, red_alpha) in
            [(1.0, 0.5, 1.0, 128, 128), (0.55, 0.6, 0.5, 84, 42)]
        {
            let mut cx = Context::new();
            let backdrop = renderer_rect(&mut cx, 0.0, 16.0, Color::transparent());
            cx.style.opacity.insert(backdrop, outer.into());
            cx.style.backdrop_filter.insert(backdrop, Filter::Blur(Length::px(0.0)));
            cx.style.overflowx.insert(backdrop, Overflow::Hidden);
            cx.style.overflowy.insert(backdrop, Overflow::Hidden);
            let group =
                cx.with_current(backdrop, |cx| renderer_rect(cx, 0.0, 24.0, Color::transparent()));
            cx.style.opacity.insert(group, inner.into());
            cx.with_current(group, |cx| {
                let raised = renderer_rect(cx, 0.0, 24.0, Color::blue());
                cx.style.z_index.insert(raised, 5);
                Element::new(cx)
                    .position_type(PositionType::Absolute)
                    .left(Pixels(24.0))
                    .top(Pixels(0.0))
                    .width(Pixels(8.0))
                    .height(Pixels(16.0))
                    .background_color(Color::red())
                    .opacity(own)
                    .ignore_clipping(true);
            });
            let mut backend = renderer_backend(cx);
            let (mut surface, mut dirty) = renderer_surfaces();
            assert!(backend.draw(Entity::root(), &mut surface, &mut dirty));
            let pixels = surface.peek_pixels().unwrap();
            assert_eq!(
                pixels.get_color((8, 8)),
                skia_safe::Color::from_argb(blue_alpha, 0, 0, 255)
            );
            assert_eq!(pixels.get_color((20, 8)), skia_safe::Color::TRANSPARENT);
            assert_eq!(
                pixels.get_color((28, 8)),
                skia_safe::Color::from_argb(red_alpha, 255, 0, 0)
            );
        }
    }

    // A group outside a backdrop clip composites an escape from it once and keeps it beneath raised content.
    #[test]
    fn renderer_group_opacity_owns_clipping_escape_from_inner_backdrop() {
        let mut cx = Context::new();
        let group = renderer_rect(&mut cx, 0.0, 32.0, Color::transparent());
        cx.style.opacity.insert(group, 0.5.into());
        let backdrop =
            cx.with_current(group, |cx| renderer_rect(cx, 0.0, 16.0, Color::transparent()));
        cx.style.backdrop_filter.insert(backdrop, Filter::Blur(Length::px(0.0)));
        cx.style.overflowx.insert(backdrop, Overflow::Hidden);
        cx.style.overflowy.insert(backdrop, Overflow::Hidden);
        cx.with_current(backdrop, |cx| {
            let raised = renderer_rect(cx, 0.0, 24.0, Color::blue());
            cx.style.z_index.insert(raised, 5);
            let escape = renderer_rect(cx, 8.0, 16.0, Color::red());
            cx.style.ignore_clipping.insert(escape, true);
        });
        let mut backend = renderer_backend(cx);
        let (mut surface, mut dirty) = renderer_surfaces();
        assert!(backend.draw(Entity::root(), &mut surface, &mut dirty));
        let pixels = surface.peek_pixels().unwrap();
        assert_eq!(pixels.get_color((4, 8)), skia_safe::Color::from_argb(128, 0, 0, 255));
        assert_eq!(pixels.get_color((12, 8)), skia_safe::Color::from_argb(128, 0, 0, 255));
        assert_eq!(pixels.get_color((20, 8)), skia_safe::Color::from_argb(128, 255, 0, 0));
        assert_eq!(pixels.get_color((28, 8)), skia_safe::Color::TRANSPARENT);
    }

    // A raised child inherits the opacity of every ancestor between it and the group draining it.
    #[test]
    fn renderer_group_opacity_restores_closed_intermediate_opacity() {
        for intermediate in ["filter", "backdrop", "blend"] {
            let mut cx = Context::new();
            let outer = renderer_rect(&mut cx, 0.0, 24.0, Color::transparent());
            cx.style.opacity.insert(outer, 0.5.into());
            let inner =
                cx.with_current(outer, |cx| renderer_rect(cx, 0.0, 24.0, Color::transparent()));
            cx.style.opacity.insert(inner, 0.5.into());
            match intermediate {
                "filter" => cx.style.filter.insert(inner, Filter::Blur(Length::px(0.0))),
                "backdrop" => cx.style.backdrop_filter.insert(inner, Filter::Blur(Length::px(0.0))),
                _ => cx.style.blend_mode.insert(inner, BlendMode::Multiply),
            }
            cx.with_current(inner, |cx| {
                renderer_rect(cx, 0.0, 8.0, Color::red());
                let raised = renderer_rect(cx, 8.0, 16.0, Color::blue());
                cx.style.z_index.insert(raised, 5);
            });
            let mut backend = renderer_backend(cx);
            let (mut surface, mut dirty) = renderer_surfaces();
            assert!(backend.draw(Entity::root(), &mut surface, &mut dirty));
            let pixels = surface.peek_pixels().unwrap();
            assert_eq!(
                pixels.get_color((4, 8)),
                skia_safe::Color::from_argb(64, 255, 0, 0),
                "{intermediate}"
            );
            assert_eq!(
                pixels.get_color((12, 8)),
                skia_safe::Color::from_argb(64, 0, 0, 255),
                "{intermediate}"
            );
        }
    }

    // A clip escape below nested opacity groups inherits the opacity of each group once.
    #[test]
    fn renderer_group_opacity_applies_nested_group_opacity_to_clipping_escape() {
        let mut cx = Context::new();
        let outer = renderer_rect(&mut cx, 0.0, 32.0, Color::transparent());
        cx.style.opacity.insert(outer, 0.5.into());
        let backdrop =
            cx.with_current(outer, |cx| renderer_rect(cx, 0.0, 16.0, Color::transparent()));
        cx.style.backdrop_filter.insert(backdrop, Filter::Blur(Length::px(0.0)));
        cx.style.overflowx.insert(backdrop, Overflow::Hidden);
        cx.style.overflowy.insert(backdrop, Overflow::Hidden);
        let inner =
            cx.with_current(backdrop, |cx| renderer_rect(cx, 0.0, 32.0, Color::transparent()));
        cx.style.opacity.insert(inner, 0.5.into());
        let innermost =
            cx.with_current(inner, |cx| renderer_rect(cx, 0.0, 32.0, Color::transparent()));
        cx.style.opacity.insert(innermost, 0.5.into());
        cx.with_current(innermost, |cx| {
            renderer_rect(cx, 0.0, 8.0, Color::blue());
            let escape = renderer_rect(cx, 24.0, 8.0, Color::red());
            cx.style.ignore_clipping.insert(escape, true);
        });
        let mut backend = renderer_backend(cx);
        let (mut surface, mut dirty) = renderer_surfaces();
        assert!(backend.draw(Entity::root(), &mut surface, &mut dirty));
        let pixels = surface.peek_pixels().unwrap();
        assert_eq!(pixels.get_color((4, 8)), skia_safe::Color::from_argb(32, 0, 0, 255));
        assert_eq!(pixels.get_color((28, 8)), skia_safe::Color::from_argb(32, 255, 0, 0));
    }

    // A z-lifted child under a half-opaque parent dims with it, as an un-lifted sibling does.
    #[test]
    fn z_lifted_child_dims_with_translucent_parent() {
        let mut cx = Context::new();
        cx.windows.insert(Entity::root(), WindowState::default());
        let (mut plain, mut lifted) = (Entity::null(), Entity::null());
        let parent = HStack::new(&mut cx, |cx| {
            plain = Element::new(cx).background_color(Color::white()).entity();
            lifted = Element::new(cx).background_color(Color::white()).z_index(5).entity();
        })
        .opacity(0.5)
        .entity();
        let mut backend = BackendContext::new(cx);
        backend.process_style_updates();
        backend.0.cache.set_bounds(Entity::root(), BoundingBox::from_min_max(0.0, 0.0, 16.0, 16.0));
        backend.0.cache.set_bounds(parent, BoundingBox::from_min_max(0.0, 0.0, 16.0, 16.0));
        backend.0.cache.set_bounds(plain, BoundingBox::from_min_max(0.0, 0.0, 8.0, 16.0));
        backend.0.cache.set_bounds(lifted, BoundingBox::from_min_max(8.0, 0.0, 16.0, 16.0));
        let mut surface = skia_safe::surfaces::raster_n32_premul((16, 16)).unwrap();
        let mut dirty = skia_safe::surfaces::raster_n32_premul((16, 16)).unwrap();
        backend.draw(Entity::root(), &mut surface, &mut dirty);
        let pixels = surface.peek_pixels().unwrap();
        let (plain_a, lifted_a) = (pixels.get_color((4, 8)).a(), pixels.get_color((12, 8)).a());
        assert!((126..=129).contains(&plain_a), "un-lifted sibling alpha {plain_a}");
        assert!((126..=129).contains(&lifted_a), "z-lifted child alpha {lifted_a}");
    }

    fn blur_backend(cx: Context, scale: f64, width: f32, height: f32) -> BackendContext {
        let mut backend = BackendContext::new(cx);
        backend.0.windows.insert(Entity::root(), WindowState::default());
        backend.set_scale_factor(scale);
        backend.set_window_size(Entity::root(), width * scale as f32, height * scale as f32);
        backend.process_visual_updates();
        backend
    }

    fn blur_surface(width: f32, height: f32, scale: f64) -> skia_safe::Surface {
        skia_safe::surfaces::raster_n32_premul((
            (width * scale as f32) as i32,
            (height * scale as f32) as i32,
        ))
        .unwrap()
    }

    fn blur_box(cx: &mut Context, left: f32, top: f32, size: f32) -> Handle<'_, Element> {
        Element::new(cx)
            .position_type(PositionType::Absolute)
            .left(Pixels(left))
            .top(Pixels(top))
            .width(Pixels(size))
            .height(Pixels(size))
            .background_color(Color::white())
    }

    /// Adds a transparent view over the whole window, which makes the first draw repaint all of it
    /// without painting anything itself.
    fn cover_window(cx: &mut Context) {
        Element::new(cx).position_type(PositionType::Absolute).size(Stretch(1.0));
    }

    /// Whether `inner` lies within `outer`, edges included.
    fn covers(outer: &BoundingBox, inner: &BoundingBox) -> bool {
        outer.x <= inner.x
            && outer.y <= inner.y
            && inner.x + inner.w <= outer.x + outer.w
            && inner.y + inner.h <= outer.y + outer.h
    }

    /// The smallest rectangle, in device pixels, holding every pixel with some alpha.
    fn painted_extent(surface: &mut skia_safe::Surface) -> BoundingBox {
        let (width, height) = (surface.width(), surface.height());
        let pixels = surface.peek_pixels().unwrap();
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (i32::MAX, i32::MAX, -1, -1);
        for y in 0..height {
            for x in 0..width {
                if pixels.get_color((x, y)).a() != 0 {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }
        BoundingBox::from_min_max(
            min_x as f32,
            min_y as f32,
            (max_x + 1) as f32,
            (max_y + 1) as f32,
        )
    }

    // A narrow view just inside a glow repaints without wiping the glow beneath it.
    #[test]
    fn repainting_inside_a_glow_keeps_the_glow() {
        let mut cx = Context::new();
        let neighbour = Element::new(&mut cx)
            .position_type(PositionType::Absolute)
            .left(Pixels(72.0))
            .top(Pixels(70.0))
            .width(Pixels(6.0))
            .height(Pixels(20.0))
            .entity();
        blur_box(&mut cx, 100.0, 60.0, 40.0).shadow(Shadow::from("0px 0px 20px rgb(0, 0, 0)"));
        let mut backend = blur_backend(cx, 1.0, 200.0, 160.0);
        let mut surface = blur_surface(200.0, 160.0, 1.0);
        let mut dirty = blur_surface(200.0, 160.0, 1.0);
        let alpha = |surface: &mut skia_safe::Surface| {
            let pixels = surface.peek_pixels().unwrap();
            (72..78).map(|x| pixels.get_color((x, 80)).a()).collect::<Vec<_>>()
        };

        backend.draw(Entity::root(), &mut surface, &mut dirty);
        let full = alpha(&mut surface);
        assert!(full.iter().any(|&a| a != 0), "the glow reaches the neighbour: {full:?}");
        backend.context().needs_redraw(neighbour);
        backend.draw(Entity::root(), &mut surface, &mut dirty);
        assert_eq!(alpha(&mut surface), full);
    }

    // A glow that moves away leaves none of its old blur behind.
    #[test]
    fn a_moving_glow_leaves_nothing_behind() {
        let mut cx = Context::new();
        Element::new(&mut cx)
            .position_type(PositionType::Absolute)
            .size(Stretch(1.0))
            .background_color(Color::black());
        let glow = blur_box(&mut cx, 80.0, 100.0, 40.0)
            .shadow(Shadow::from("0px 0px 40px rgb(255, 255, 255)"))
            .entity();
        let mut backend = blur_backend(cx, 1.0, 400.0, 240.0);
        let mut surface = blur_surface(400.0, 240.0, 1.0);
        let mut dirty = blur_surface(400.0, 240.0, 1.0);
        backend.draw(Entity::root(), &mut surface, &mut dirty);

        let cx = backend.context();
        cx.style.left.insert(glow, Pixels(180.0));
        cx.style.needs_relayout(glow);
        cx.needs_redraw(glow);
        backend.process_visual_updates();
        backend.draw(Entity::root(), &mut surface, &mut dirty);

        // 40-50px left of where the box used to be.
        let pixels = surface.peek_pixels().unwrap();
        let ring: Vec<u8> = (30..40).map(|x| pixels.get_color((x, 120)).r()).collect();
        assert!(ring.iter().all(|&r| r == 0), "{ring:?}");
    }

    // A shadow reaches the same logical distance at every scale factor, and its draw bounds
    // cover everything it paints.
    #[test]
    fn shadow_reach_is_scale_independent_and_covered_by_its_bounds() {
        let mut reaches = Vec::new();
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let mut cx = Context::new();
            let glow = blur_box(&mut cx, 100.0, 60.0, 40.0)
                .shadow(Shadow::from("0px 0px 20px rgb(0, 0, 0)"))
                .entity();
            cover_window(&mut cx);
            let mut backend = blur_backend(cx, scale, 300.0, 200.0);
            let mut surface = blur_surface(300.0, 200.0, scale);
            let mut dirty = blur_surface(300.0, 200.0, scale);
            backend.draw(Entity::root(), &mut surface, &mut dirty);

            let painted = painted_extent(&mut surface);
            let cx = backend.context();
            let bounds = screen_bounds(&cx.style, &mut cx.cache, &cx.tree, glow);
            assert!(
                covers(&bounds, &painted),
                "scale {scale}: bounds {bounds:?} painted {painted:?}"
            );
            reaches.push((scale, (100.0 * scale as f32 - painted.x) / scale as f32));
        }
        let (_, base) = reaches[0];
        for (scale, reach) in reaches {
            assert!((reach - base).abs() <= 1.0, "scale {scale}: reach {reach} vs {base}");
        }
    }

    // A shadow follows the transform of its view, and the view's draw bounds cover it.
    #[test]
    fn shadow_follows_the_transform_of_its_view() {
        let draw = |scale: f64, transform: Option<Transform>| {
            let mut cx = Context::new();
            let mut glow = blur_box(&mut cx, 100.0, 60.0, 40.0)
                .shadow(Shadow::from("0px 0px 10px rgb(0, 0, 0)"));
            if let Some(transform) = transform {
                glow = glow.transform(vec![transform]);
            }
            let glow = glow.entity();
            cover_window(&mut cx);
            let mut backend = blur_backend(cx, scale, 300.0, 200.0);
            let mut surface = blur_surface(300.0, 200.0, scale);
            let mut dirty = blur_surface(300.0, 200.0, scale);
            backend.draw(Entity::root(), &mut surface, &mut dirty);
            let painted = painted_extent(&mut surface);
            let cx = backend.context();
            let bounds = screen_bounds(&cx.style, &mut cx.cache, &cx.tree, glow);
            assert!(covers(&bounds, &painted), "bounds {bounds:?} painted {painted:?}");
            painted
        };

        for scale in [1.0, 2.0] {
            let factor = scale as f32;
            // The view is 40px wide and centred on x = 120, so doubling it moves its left edge
            // from 100 to 80.
            let plain = 100.0 * factor - draw(scale, None).x;
            let doubled = draw(
                scale,
                Some(Transform::Scale((
                    vizia_style::PercentageOrNumber::Number(2.0),
                    vizia_style::PercentageOrNumber::Number(2.0),
                ))),
            );
            let doubled = 80.0 * factor - doubled.x;
            assert!(
                (doubled / (2.0 * plain) - 1.0).abs() < 0.15,
                "scale {scale}: reach {doubled} when scaled, {plain} when not"
            );
            draw(scale, Some(Transform::Rotate(Angle::Deg(45.0))));
        }
    }

    fn scale_xy(x: f32, y: f32) -> Transform {
        use vizia_style::PercentageOrNumber::Number;
        Transform::Scale((Number(x), Number(y)))
    }

    // A shadow under a transform that scales one axis more than the other stays inside its draw
    // bounds, whether the transform is on the view itself or on its parent.
    #[test]
    fn shadow_under_a_non_uniform_transform_is_covered_by_its_bounds() {
        let transforms = [
            vec![scale_xy(0.5, 0.25)],
            vec![scale_xy(2.0, 0.5)],
            vec![scale_xy(0.25, 1.0)],
            vec![scale_xy(1.0, 0.1)],
            vec![scale_xy(1.0, 0.25), Transform::Rotate(Angle::Deg(30.0))],
            vec![Transform::Rotate(Angle::Deg(30.0)), scale_xy(1.0, 0.25)],
        ];
        for scale in [1.0, 2.0] {
            for transform in &transforms {
                for on_parent in [false, true] {
                    let mut cx = Context::new();
                    let shadow = Shadow::from("0px 0px 20px rgb(0, 0, 0)");
                    let transformed = if on_parent {
                        let parent = Element::new(&mut cx)
                            .position_type(PositionType::Absolute)
                            .left(Pixels(100.0))
                            .top(Pixels(60.0))
                            .size(Pixels(40.0))
                            .transform(transform.clone())
                            .entity();
                        cx.with_current(parent, |cx| {
                            blur_box(cx, 0.0, 0.0, 40.0).shadow(shadow);
                        });
                        parent
                    } else {
                        blur_box(&mut cx, 100.0, 60.0, 40.0)
                            .shadow(shadow)
                            .transform(transform.clone())
                            .entity()
                    };
                    cover_window(&mut cx);
                    let mut backend = blur_backend(cx, scale, 300.0, 200.0);
                    let mut surface = blur_surface(300.0, 200.0, scale);
                    let mut dirty = blur_surface(300.0, 200.0, scale);
                    backend.draw(Entity::root(), &mut surface, &mut dirty);

                    let painted = painted_extent(&mut surface);
                    let cx = backend.context();
                    let bounds = screen_bounds(&cx.style, &mut cx.cache, &cx.tree, transformed);
                    assert!(
                        is_non_empty(&painted) && covers(&bounds, &painted),
                        "scale {scale}, {transform:?}, on parent {on_parent}: bounds {bounds:?} \
                         painted {painted:?}"
                    );
                }
            }
        }
    }

    /// Adds a 40px view at (`left`, `top`) that hides its overflow along `y` under a skew along x,
    /// or along `x` under a skew along y. Its child glows and overflows it by 40px on both sides
    /// along the hidden axis.
    fn skewed_clipper(cx: &mut Context, left: f32, top: f32, axis: char, degrees: f32) -> Entity {
        let (skew, overflowx, overflowy) = match axis {
            'x' => (Transform::SkewX(Angle::Deg(degrees)), Overflow::Visible, Overflow::Hidden),
            _ => (Transform::SkewY(Angle::Deg(degrees)), Overflow::Hidden, Overflow::Visible),
        };
        let parent = Element::new(cx)
            .position_type(PositionType::Absolute)
            .left(Pixels(left))
            .top(Pixels(top))
            .size(Pixels(40.0))
            .overflowx(overflowx)
            .overflowy(overflowy)
            .transform(vec![skew])
            .entity();
        cx.with_current(parent, |cx| {
            let child = blur_box(cx, 0.0, 0.0, 40.0);
            let child = match axis {
                'x' => child.top(Pixels(-40.0)).height(Pixels(120.0)),
                _ => child.left(Pixels(-40.0)).width(Pixels(120.0)),
            };
            child.shadow(Shadow::from("0px 0px 20px rgb(0, 0, 0)"));
        });
        parent
    }

    // A glow under a skew, clipped by its parent along the axis that the skew slants, stays inside
    // the parent's draw bounds. The glow beside a slanted edge reaches further along the skewed
    // axis than across the edge, and the clip cuts away the part of the bounds that would reach
    // that far after the skew.
    #[test]
    fn a_skewed_glow_clipped_along_one_axis_is_covered_by_its_bounds() {
        for scale in [1.0, 2.0] {
            for axis in ['x', 'y'] {
                let mut cx = Context::new();
                let parent = skewed_clipper(&mut cx, 100.0, 100.0, axis, 45.0);
                cover_window(&mut cx);
                let mut backend = blur_backend(cx, scale, 300.0, 240.0);
                let mut surface = blur_surface(300.0, 240.0, scale);
                let mut dirty = blur_surface(300.0, 240.0, scale);
                backend.draw(Entity::root(), &mut surface, &mut dirty);

                let painted = painted_extent(&mut surface);
                let cx = backend.context();
                let bounds = screen_bounds(&cx.style, &mut cx.cache, &cx.tree, parent);
                assert!(
                    is_non_empty(&painted) && covers(&bounds, &painted),
                    "scale {scale}, skew {axis}: bounds {bounds:?} painted {painted:?}"
                );
            }
        }
    }

    // Repainting a view next to a skewed and clipped glow keeps the part of the glow it covers.
    #[test]
    fn repainting_beside_a_skewed_clipped_glow_keeps_the_glow() {
        let mut cx = Context::new();
        skewed_clipper(&mut cx, 200.0, 60.0, 'x', 60.0);
        // The clip cuts the glow along y = 60, where the left edge of the skewed child crosses
        // x = 165.
        let neighbour = Element::new(&mut cx)
            .position_type(PositionType::Absolute)
            .left(Pixels(98.0))
            .top(Pixels(60.0))
            .width(Pixels(20.0))
            .height(Pixels(8.0))
            .entity();
        let mut backend = blur_backend(cx, 1.0, 400.0, 160.0);
        let mut surface = blur_surface(400.0, 160.0, 1.0);
        let mut dirty = blur_surface(400.0, 160.0, 1.0);
        let alpha = |surface: &mut skia_safe::Surface| {
            let pixels = surface.peek_pixels().unwrap();
            (60..68)
                .flat_map(|y| (98..118).map(move |x| (x, y)))
                .map(|point| pixels.get_color(point).a())
                .collect::<Vec<_>>()
        };

        backend.draw(Entity::root(), &mut surface, &mut dirty);
        let full = alpha(&mut surface);
        assert!(full.iter().any(|&a| a > 4), "the glow reaches the neighbour: {full:?}");
        backend.context().needs_redraw(neighbour);
        backend.draw(Entity::root(), &mut surface, &mut dirty);
        // Under a skew Skia blurs the shape through a mask fitted to the clip, so a partial
        // repaint can round the glow a level apart from a full paint.
        let repainted = alpha(&mut surface);
        assert!(
            repainted.iter().zip(&full).all(|(&a, &b)| a.abs_diff(b) <= 1),
            "{repainted:?} vs {full:?}"
        );
    }

    // Squashing one axis of a shadowed view leaves the bounds along the other axis where they are
    // without the squash.
    #[test]
    fn squashing_one_axis_leaves_the_bounds_of_the_other() {
        for scale in [1.0, 2.0] {
            let mut cx = Context::new();
            let glow = blur_box(&mut cx, 100.0, 60.0, 40.0)
                .shadow(Shadow::from("0px 0px 20px rgb(0, 0, 0)"))
                .transform(vec![scale_xy(1.0, 0.1)])
                .entity();
            let mut backend = blur_backend(cx, scale, 300.0, 200.0);
            let cx = backend.context();
            let bounds = screen_bounds(&cx.style, &mut cx.cache, &cx.tree, glow);
            // The view spans 100 to 140, and a 20px blur reaches 30px past it.
            let factor = scale as f32;
            assert_eq!(
                (bounds.left(), bounds.right()),
                (70.0 * factor, 170.0 * factor),
                "scale {scale}: {bounds:?}"
            );
        }
    }

    // A shadow with a negative blur paints sharp, and its bounds cover it.
    #[test]
    fn a_negative_blur_leaves_the_shadow_bounds_alone() {
        let mut cx = Context::new();
        let shadow = Shadow::new(
            Length::px(20.0),
            Length::px(0.0),
            Some(Length::px(-10.0)),
            None,
            Some(Color::black()),
            false,
        );
        let glow = blur_box(&mut cx, 100.0, 60.0, 40.0).shadow(shadow).entity();
        let mut backend = blur_backend(cx, 1.0, 300.0, 200.0);
        let cx = backend.context();
        let bounds = screen_bounds(&cx.style, &mut cx.cache, &cx.tree, glow);
        assert_eq!(bounds, BoundingBox::from_min_max(100.0, 60.0, 160.0, 100.0));
    }

    // Changing the transform of a parent to one that squashes an axis repaints all of the glow of
    // its child, as a full repaint does.
    #[test]
    fn a_parent_transform_change_repaints_all_of_a_child_glow() {
        use vizia_style::LengthOrPercentage;
        let squash = vec![
            Transform::Translate((LengthOrPercentage::px(0.0), LengthOrPercentage::px(120.0))),
            scale_xy(2.0, 0.5),
        ];
        for scale in [1.0, 2.0] {
            let mut results = Vec::new();
            for changed in [false, true] {
                let mut cx = Context::new();
                let parent = Element::new(&mut cx)
                    .position_type(PositionType::Absolute)
                    .left(Pixels(100.0))
                    .top(Pixels(60.0))
                    .size(Pixels(40.0))
                    .entity();
                cx.with_current(parent, |cx| {
                    blur_box(cx, 0.0, 0.0, 40.0).shadow(Shadow::from("0px 0px 20px rgb(0, 0, 0)"));
                });
                if !changed {
                    cx.style.transform.insert(parent, squash.clone());
                }
                cover_window(&mut cx);
                let mut backend = blur_backend(cx, scale, 240.0, 300.0);
                let mut surface = blur_surface(240.0, 300.0, scale);
                let mut dirty = blur_surface(240.0, 300.0, scale);
                backend.draw(Entity::root(), &mut surface, &mut dirty);
                if changed {
                    let cx = backend.context();
                    cx.style.transform.insert(parent, squash.clone());
                    cx.needs_retransform(parent);
                    backend.process_visual_updates();
                    backend.draw(Entity::root(), &mut surface, &mut dirty);
                }
                results.push(all_pixels(&mut surface));
            }
            assert!(results[0].iter().any(|pixel| pixel.0 != 0), "scale {scale}: nothing painted");
            if let Some(index) = (0..results[0].len()).find(|&i| results[0][i] != results[1][i]) {
                let width = (240.0 * scale) as usize;
                panic!(
                    "scale {scale}: full and partial repaints differ at ({}, {}): {:?} vs {:?}",
                    index % width,
                    index / width,
                    results[0][index],
                    results[1][index]
                );
            }
        }
    }

    /// Every pixel of the surface as (alpha, red, green, blue), row by row.
    fn all_pixels(surface: &mut skia_safe::Surface) -> Vec<(u8, u8, u8, u8)> {
        let (width, height) = (surface.width(), surface.height());
        let pixels = surface.peek_pixels().unwrap();
        (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .map(|point| {
                let color = pixels.get_color(point);
                (color.a(), color.r(), color.g(), color.b())
            })
            .collect()
    }

    // A blurred view repainted on its own bounds paints the same pixels as a full repaint.
    #[test]
    fn filter_blur_is_not_cut_at_its_draw_bounds() {
        for scale in [1.0, 2.0] {
            let mut results = Vec::new();
            for covered in [false, true] {
                let mut cx = Context::new();
                blur_box(&mut cx, 100.0, 60.0, 40.0).filter(Filter::Blur(Length::px(20.0)));
                if covered {
                    cover_window(&mut cx);
                }
                let mut backend = blur_backend(cx, scale, 300.0, 200.0);
                let mut surface = blur_surface(300.0, 200.0, scale);
                let mut dirty = blur_surface(300.0, 200.0, scale);
                backend.draw(Entity::root(), &mut surface, &mut dirty);
                results.push(all_pixels(&mut surface));
            }
            assert!(results[0].iter().any(|pixel| pixel.0 != 0), "scale {scale}: nothing painted");
            if let Some(index) = (0..results[0].len()).find(|&i| results[0][i] != results[1][i]) {
                let width = (300.0 * scale) as usize;
                panic!(
                    "scale {scale}: bounded and full draws differ at ({}, {}): {:?} vs {:?}",
                    index % width,
                    index / width,
                    results[0][index],
                    results[1][index]
                );
            }
        }
    }
}
