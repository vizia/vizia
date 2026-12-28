use hashbrown::HashSet;
use vizia_storage::{LayoutParentIterator, LayoutTreeIterator};

use crate::{animation::Interpolator, prelude::*, systems::draw::has_blurred_shadow};

/// Computes the local transform of each marked entity, relative to its layout parent.
///
/// Transforms in window coordinates are derived from the local transforms of an entity and its
/// ancestors when needed, so a transform change only visits descendants when it changes the
/// proportion in which the transform stretches its axes, or its rotation or skew, to redraw those
/// with blurred shadows. Otherwise only the window-space clip paths of descendants which clip their
/// content need to be recomputed.
pub(crate) fn transform_system(cx: &mut Context) -> bool {
    let _scope = crate::profiling::scope("transform_system");
    if cx.style.retransform.is_empty() {
        return false;
    }

    let retransform = std::mem::take(&mut cx.style.retransform);

    let mut changed = HashSet::new();
    let mut reshaped = Vec::new();
    for entity in retransform {
        match update_transform(cx, entity) {
            TransformChange::None => {}
            TransformChange::SameShape => {
                changed.insert(entity);
            }
            TransformChange::NewShape => {
                changed.insert(entity);
                reshaped.push(entity);
            }
        }
    }

    if changed.is_empty() {
        return false;
    }

    let hover_affected =
        LayoutParentIterator::new(&cx.tree, cx.hovered).any(|entity| changed.contains(&entity));

    for &entity in &changed {
        // The draw system dirties the previous and new areas of redrawn entities, and recomputes
        // their draw bounds.
        cx.needs_redraw(entity);
    }

    // How far a blurred shadow reaches in the coordinates of its view depends on how its transform
    // in window coordinates stretches each axis, so the draw bounds of blurred shadows below a
    // view whose transform changes shape are recomputed by redrawing them. A translation, such as
    // a scroll, or a uniform scale leaves them as they are, and the transforms of views in child
    // windows start at their window.
    let window_of = |entity| {
        if cx.tree.is_window(entity) { Some(entity) } else { cx.tree.get_parent_window(entity) }
    };
    let blurred: Vec<Entity> = reshaped
        .iter()
        .flat_map(|&entity| {
            let window = window_of(entity);
            LayoutTreeIterator::subtree(&cx.tree, entity)
                .skip(1)
                .filter(|&descendant| has_blurred_shadow(&cx.style, descendant))
                .filter(move |&descendant| window_of(descendant) == window)
        })
        .collect();
    for entity in blurred {
        cx.needs_redraw(entity);
    }

    for &entity in &cx.cache.own_clips {
        let mut current = Some(entity);
        while let Some(ancestor) = current {
            if changed.contains(&ancestor) {
                cx.style.reclip.insert(entity);
                break;
            }
            if cx.tree.is_window(ancestor) {
                break;
            }
            current = cx.tree.get_layout_parent(ancestor);
        }
    }

    hover_affected
}

/// How the local transform of an entity changed.
enum TransformChange {
    None,
    /// Only the translation or a uniform scale changed, so the transform still stretches its axes
    /// in the same proportion.
    SameShape,
    /// The proportion in which the transform stretches its axes, its rotation or its skew changed.
    NewShape,
}

/// How far apart, relative to their size, two cross products of a uniform rescale may be. Each
/// coefficient of a transform is rounded once or twice as the transform is composed, and each
/// product once more, so the two sides of an exact rescale can differ in their last few bits.
const RESCALE_TOLERANCE: f32 = 8.0 * f32::EPSILON;

/// Returns true if the 2x2 part `new` is `old` scaled by the same factor on both axes, up to the
/// rounding of their coefficients. Both must be invertible, since a zero matrix passes the check
/// against any other.
///
/// A change this cannot tell apart from a new shape counts as one, which only costs a walk of the
/// subtree. One it takes for a rescale changes how far a blur reaches by a fraction of about the
/// tolerance, far less than a pixel.
fn is_uniform_rescale(old: [f32; 4], new: [f32; 4]) -> bool {
    let invertible = |[a, b, c, d]: [f32; 4]| a * d - b * c != 0.0;
    let proportional = |i: usize, j: usize| {
        let (a, b) = (new[i] * old[j], new[j] * old[i]);
        (a - b).abs() <= RESCALE_TOLERANCE * (a.abs() + b.abs())
    };
    invertible(old) && invertible(new) && (0..4).all(|i| (i + 1..4).all(|j| proportional(i, j)))
}

/// Recomputes the local transform of an entity and returns how it changed.
fn update_transform(cx: &mut Context, entity: Entity) -> TransformChange {
    if cx.cache.bounds.get(entity).is_none() {
        return TransformChange::None;
    }
    let new_transform = local_transform(cx, entity).unwrap_or_default();
    let Some(tx) = cx.cache.local_transform.get_mut(entity) else {
        return TransformChange::None;
    };

    let shape = |m: &skia_safe::Matrix| [m.scale_x(), m.skew_x(), m.skew_y(), m.scale_y()];
    let (old, new) = (shape(tx), shape(&new_transform));
    let change = if *tx == new_transform {
        TransformChange::None
    } else if old == new || is_uniform_rescale(old, new) {
        TransformChange::SameShape
    } else {
        TransformChange::NewShape
    };
    *tx = new_transform;
    change
}
/// Returns the transform of an entity relative to its parent, or `None` if the entity has no
/// transform properties.
fn local_transform(cx: &Context, entity: Entity) -> Option<skia_safe::Matrix> {
    let style = &cx.style;
    if style.transform_origin.get(entity).is_none()
        && style.translate.get(entity).is_none()
        && style.rotate.get(entity).is_none()
        && style.scale.get(entity).is_none()
        && style.transform.get(entity).is_none()
    {
        return None;
    }

    let bounds = cx.cache.bounds.get(entity).copied().unwrap();
    let scale_factor = style.scale_factor(entity);

    // Apply transform origin.
    let mut origin = style
        .transform_origin
        .get(entity)
        .map(|transform_origin| {
            let mut origin = skia_safe::Matrix::translate(bounds.top_left());
            let offset = transform_origin.as_transform(bounds, scale_factor);
            origin = offset * origin;
            origin
        })
        .unwrap_or(skia_safe::Matrix::translate(bounds.center()));
    // transform = origin * transform;
    let mut transform = origin;
    origin = origin.invert().unwrap();

    // Apply translation.
    if let Some(translate) = style.translate.get(entity) {
        transform = transform * translate.as_transform(bounds, scale_factor);
    }

    // Apply rotation.
    if let Some(rotate) = style.rotate.get(entity) {
        transform = transform * rotate.as_transform(bounds, scale_factor);
    }

    // Apply scaling.
    if let Some(scale) = style.scale.get(entity) {
        transform = transform * scale.as_transform(bounds, scale_factor);
    }

    // Apply transform functions.
    if let Some(transforms) = style.transform.get(entity) {
        // Check if the transform is currently animating
        // Get the animation state
        // Manually interpolate the value to get the overall transform for the current frame
        if let Some(animation_state) = style.transform.get_active_animation(entity) {
            if let Some(start) = animation_state.keyframes.first()
                && let Some(end) = animation_state.keyframes.last()
            {
                let start_transform = start.value.as_transform(bounds, scale_factor);
                let end_transform = end.value.as_transform(bounds, scale_factor);
                let t = animation_state.t;
                let animated_transform =
                    skia_safe::Matrix::interpolate(&start_transform, &end_transform, t);
                transform = transform * animated_transform;
            }
        } else {
            transform = transform * transforms.as_transform(bounds, scale_factor);
        }
    }

    Some(transform * origin)
}
#[cfg(test)]
mod tests {
    use super::{local_transform, transform_system};
    use crate::prelude::*;
    use skia_safe::Matrix;

    fn element(cx: &mut Context, parent: Entity) -> Entity {
        let entity = cx.with_current(parent, |cx| Element::new(cx).entity());
        cx.cache.set_bounds(entity, BoundingBox { x: 10.0, y: 10.0, w: 100.0, h: 100.0 });
        entity
    }

    fn translate(cx: &mut Context, entity: Entity, x: f32, y: f32) {
        cx.style.translate.insert(
            entity,
            Translate {
                x: LengthOrPercentage::Length(Length::px(x)),
                y: LengthOrPercentage::Length(Length::px(y)),
            },
        );
        cx.needs_retransform(entity);
    }

    fn transform(cx: &Context, entity: Entity) -> Matrix {
        cx.cache.absolute_transform(&cx.tree, entity)
    }

    /// Builds root > a > b > c and runs the transform system once.
    fn setup() -> (Context, Entity, Entity, Entity) {
        let mut cx = Context::default();
        let a = element(&mut cx, Entity::root());
        let b = element(&mut cx, a);
        let c = element(&mut cx, b);
        transform_system(&mut cx);
        cx.style.reclip.clear();
        (cx, a, b, c)
    }

    fn clip(cx: &mut Context, entity: Entity) {
        cx.style.overflowx.insert(entity, Overflow::Hidden);
        cx.style.overflowy.insert(entity, Overflow::Hidden);
        cx.cache.own_clips.insert(entity);
    }

    #[test]
    fn single_value_transform_origin_positions_scale_pivot() {
        let mut cx = Context::default();
        cx.add_stylesheet(".probe { transform-origin: left; scale: 2; }").unwrap();
        let entity = Element::new(&mut cx).class("probe").entity();
        cx.cache.set_bounds(entity, BoundingBox { x: 0.0, y: 0.0, w: 100.0, h: 80.0 });
        crate::systems::style_system(&mut cx);

        let matrix = local_transform(&cx, entity).unwrap();
        assert_eq!(matrix.map_point((0.0, 40.0)), skia_safe::Point::new(0.0, 40.0));
        assert_eq!(matrix.map_point((50.0, 80.0)), skia_safe::Point::new(100.0, 120.0));
    }

    #[test]
    fn unitless_zero_transform_origin_positions_scale_pivot() {
        let mut cx = Context::default();
        cx.add_stylesheet(".probe { transform-origin: 0 0; scale: 2; }").unwrap();
        let entity = Element::new(&mut cx).class("probe").entity();
        cx.cache.set_bounds(entity, BoundingBox { x: 0.0, y: 0.0, w: 100.0, h: 80.0 });
        crate::systems::style_system(&mut cx);

        let matrix = local_transform(&cx, entity).unwrap();
        assert_eq!(matrix.map_point((0.0, 0.0)), skia_safe::Point::new(0.0, 0.0));
        assert_eq!(matrix.map_point((50.0, 40.0)), skia_safe::Point::new(100.0, 80.0));
    }

    #[test]
    fn absolute_lengths_resolve_in_css_translations() {
        for (declaration, scale, expected) in [
            ("translate: 6pt 3pt;", 1.0, (8.0, 4.0)),
            ("transform: translate(6pt, 3pt);", 2.0, (16.0, 8.0)),
        ] {
            let mut cx = Context::default();
            cx.style.set_scale_factor(Entity::root(), scale);
            cx.add_stylesheet(crate::util::CSS::from_string(&format!(
                ".probe {{ {declaration} }}"
            )))
            .unwrap();
            let entity = Element::new(&mut cx).class("probe").entity();
            cx.cache.set_bounds(entity, BoundingBox { x: 0.0, y: 0.0, w: 100.0, h: 80.0 });
            crate::systems::style_system(&mut cx);

            let matrix = local_transform(&cx, entity).unwrap();
            assert_eq!(matrix.map_point((0.0, 0.0)), skia_safe::Point::from(expected));
        }
    }

    #[test]
    fn descendants_inherit_ancestor_transforms() {
        let (mut cx, a, b, c) = setup();
        translate(&mut cx, a, 10.0, 20.0);
        transform_system(&mut cx);

        let expected = Matrix::translate((10.0, 20.0));
        assert_eq!(transform(&cx, a), expected);
        assert_eq!(transform(&cx, b), expected);
        assert_eq!(transform(&cx, c), expected);
        // Only the local transform of the changed entity is stored.
        assert!(cx.cache.local_transform.get(b).unwrap().is_identity());
        assert!(cx.style.retransform.is_empty());
    }

    #[test]
    fn only_clipping_entities_within_changed_subtrees_are_reclipped() {
        let (mut cx, a, b, c) = setup();
        let d = element(&mut cx, Entity::root());
        clip(&mut cx, b);
        clip(&mut cx, d);
        cx.style.reclip.clear();
        translate(&mut cx, a, 10.0, 0.0);
        transform_system(&mut cx);

        assert_eq!(cx.style.reclip, [b].into());
        assert_eq!(transform(&cx, c), Matrix::translate((10.0, 0.0)));
        assert!(transform(&cx, d).is_identity());
    }

    #[test]
    fn nested_transforms_combine() {
        let (mut cx, a, b, c) = setup();
        translate(&mut cx, a, 10.0, 0.0);
        translate(&mut cx, b, 0.0, 5.0);
        transform_system(&mut cx);

        assert_eq!(transform(&cx, a), Matrix::translate((10.0, 0.0)));
        assert_eq!(transform(&cx, c), Matrix::translate((10.0, 5.0)));

        translate(&mut cx, b, -10.0, 0.0);
        transform_system(&mut cx);
        assert!(transform(&cx, c).is_identity());
    }

    #[test]
    fn changed_transforms_are_redrawn() {
        let (mut cx, a, b, _) = setup();
        cx.windows.entry(Entity::root()).or_default();
        translate(&mut cx, a, 10.0, 0.0);
        transform_system(&mut cx);

        let redraw_list = &cx.windows[&Entity::root()].redraw_list;
        assert!(redraw_list.contains(&a));
        assert!(!redraw_list.contains(&b));
    }

    #[test]
    fn scaling_an_ancestor_redraws_descendants_with_blurred_shadows() {
        use vizia_style::PercentageOrNumber::Number;
        let (mut cx, a, b, c) = setup();
        cx.windows.entry(Entity::root()).or_default();
        cx.style.shadow.insert(c, vec![Shadow::from("0px 0px 8px rgb(0, 0, 0)")]);
        cx.style.shadow.insert(b, vec![Shadow::from("4px 4px 0px rgb(0, 0, 0)")]);

        // Moving an ancestor does not change how a shadow blur maps to the window.
        translate(&mut cx, a, 10.0, 0.0);
        transform_system(&mut cx);
        assert!(!cx.windows[&Entity::root()].redraw_list.contains(&c));

        cx.style.transform.insert(a, vec![Transform::Scale((Number(2.0), Number(0.5)))]);
        cx.needs_retransform(a);
        transform_system(&mut cx);
        let redraw_list = &cx.windows[&Entity::root()].redraw_list;
        assert!(redraw_list.contains(&c));
        // A shadow without a blur scales with its view, which its bounds already do.
        assert!(!redraw_list.contains(&b));
    }

    fn set_transform(cx: &mut Context, entity: Entity, transform: Vec<Transform>) {
        cx.style.transform.insert(entity, transform);
        cx.needs_retransform(entity);
        cx.windows.get_mut(&Entity::root()).unwrap().redraw_list.clear();
        transform_system(cx);
    }

    fn scale(cx: &mut Context, entity: Entity, x: f32, y: f32) {
        use vizia_style::PercentageOrNumber::Number;
        set_transform(cx, entity, vec![Transform::Scale((Number(x), Number(y)))]);
    }

    /// Builds root > a > b > c with a blurred shadow on c.
    fn setup_blurred() -> (Context, Entity, Entity) {
        let (mut cx, a, _, c) = setup();
        cx.windows.entry(Entity::root()).or_default();
        cx.style.shadow.insert(c, vec![Shadow::from("0px 0px 8px rgb(0, 0, 0)")]);
        (cx, a, c)
    }

    #[test]
    fn a_uniform_scale_of_an_ancestor_leaves_blurred_shadows_alone() {
        let (mut cx, a, c) = setup_blurred();
        scale(&mut cx, a, 2.0, 2.0);
        let redraw_list = &cx.windows[&Entity::root()].redraw_list;
        assert!(redraw_list.contains(&a));
        assert!(!redraw_list.contains(&c));
    }

    // Scaling a rotated ancestor by a factor that does not round exactly still counts as a
    // uniform scale, while scaling one of its axes slightly more than the other does not.
    #[test]
    fn a_uniform_scale_of_a_rotated_ancestor_leaves_blurred_shadows_alone() {
        use vizia_style::PercentageOrNumber::Number;
        let rotated_scale = |degrees: f32, x: f32, y: f32| {
            vec![Transform::Rotate(Angle::Deg(degrees)), Transform::Scale((Number(x), Number(y)))]
        };
        for degrees in [10.0, 30.0, 45.0, 73.0, 120.0] {
            for factor in [1.05, 0.9, 1.1, 2.5, 0.333] {
                let (mut cx, a, c) = setup_blurred();
                set_transform(&mut cx, a, rotated_scale(degrees, 1.0, 1.0));
                set_transform(&mut cx, a, rotated_scale(degrees, factor, factor));
                let redraw_list = &cx.windows[&Entity::root()].redraw_list;
                assert!(redraw_list.contains(&a));
                assert!(!redraw_list.contains(&c), "rotate({degrees}deg) scale({factor})");

                set_transform(&mut cx, a, rotated_scale(degrees, factor, factor * 1.001));
                assert!(
                    cx.windows[&Entity::root()].redraw_list.contains(&c),
                    "rotate({degrees}deg) scale({factor}, {})",
                    factor * 1.001
                );
            }
        }
    }

    #[test]
    fn scaling_an_ancestor_up_from_zero_redraws_blurred_shadows() {
        let (mut cx, a, c) = setup_blurred();
        // Under a's zero scale c's squash makes no difference to its blur, under a's unit scale
        // it does.
        scale(&mut cx, c, 1.0, 0.25);
        scale(&mut cx, a, 0.0, 0.0);
        scale(&mut cx, a, 1.0, 1.0);
        assert!(cx.windows[&Entity::root()].redraw_list.contains(&c));
    }

    #[test]
    fn scaling_an_ancestor_leaves_blurred_shadows_in_child_windows_alone() {
        let (mut cx, a, _) = setup_blurred();
        let window = element(&mut cx, a);
        cx.tree.set_window(window, true);
        cx.windows.entry(window).or_default();
        let glow = element(&mut cx, window);
        cx.style.shadow.insert(glow, vec![Shadow::from("0px 0px 8px rgb(0, 0, 0)")]);
        transform_system(&mut cx);
        cx.windows.get_mut(&window).unwrap().redraw_list.clear();

        scale(&mut cx, a, 2.0, 0.5);
        assert!(!cx.windows[&window].redraw_list.contains(&glow));
    }

    #[test]
    fn hovered_entity_ancestor_transform_requests_refresh() {
        let (mut cx, ancestor, _, hovered) = setup();
        cx.hovered = hovered;
        translate(&mut cx, ancestor, 10.0, 0.0);

        assert!(transform_system(&mut cx));
    }

    #[test]
    fn unrelated_descendant_transform_does_not_request_refresh() {
        let (mut cx, _, parent, hovered) = setup();
        cx.hovered = parent;
        translate(&mut cx, hovered, 10.0, 0.0);

        assert!(!transform_system(&mut cx));
    }
}
