use hashbrown::HashSet;
use morphorm::Node;
use vizia_storage::LayoutTreeIterator;

use crate::context::InternalEvent;
use crate::events::ProxyEvent;
use crate::layout::node::SubLayout;
use crate::prelude::*;
use crate::tree::minimal_layout_dirty_roots;

use super::{clipping_system, text_layout_system, text_system, transform_system};

fn hover_geometry_changed(entity: Entity, hovered: Entity, geo: GeoChanged) -> bool {
    entity == hovered
        && geo.intersects(
            GeoChanged::POSX_CHANGED
                | GeoChanged::POSY_CHANGED
                | GeoChanged::WIDTH_CHANGED
                | GeoChanged::HEIGHT_CHANGED,
        )
}

/// Returns whether an entity is a valid restart point for incremental layout, mirroring
/// morphorm's `NodeExt::is_restartable`: its width and height must both be `Pixels` or `Stretch`.
fn is_restartable(style: &Style, entity: Entity) -> bool {
    let width =
        style.width.get_resolved(entity, &style.custom_units_props).unwrap_or(Units::Stretch(1.0));
    let height =
        style.height.get_resolved(entity, &style.custom_units_props).unwrap_or(Units::Stretch(1.0));
    matches!(width, Units::Pixels(_) | Units::Stretch(_))
        && matches!(height, Units::Pixels(_) | Units::Stretch(_))
}

/// Returns the ancestor that morphorm restarts layout from for a dirty `entity`, mirroring
/// `NodeExt::find_relayout_root`. Used to determine which views undergo layout for the debug overlay.
fn layout_restart_root(style: &Style, tree: &Tree<Entity>, entity: Entity) -> Entity {
    let mut root = match tree.get_layout_parent(entity) {
        Some(parent) => parent,
        None => return entity,
    };
    // If the dirty node is itself absolutely positioned it is out of its parent's flow, so a change
    // to it cannot alter the parent's size — restart from the parent without walking up (mirrors
    // morphorm).
    if style.position_type.get(entity).copied().unwrap_or_default()
        == morphorm::PositionType::Absolute
    {
        return root;
    }
    while let Some(parent) = tree.get_layout_parent(root) {
        // An absolutely-positioned node is out of its parent's flow, so its size never affects the
        // parent's layout — stop here regardless of its own sizing (mirrors morphorm).
        if style.position_type.get(root).copied().unwrap_or_default()
            == morphorm::PositionType::Absolute
        {
            break;
        }
        if is_restartable(style, root) {
            break;
        }
        root = parent;
    }
    root
}

/// Determines the size and position of views.
///
/// Relayout is performed incrementally: only the subtrees rooted at the dirty nodes (tracked in
/// [`Style::relayout`](crate::style::Style)) are recomputed. Dirty descendants covered by a dirty
/// ancestor are collapsed away via [`minimal_layout_dirty_roots`], and for each remaining root
/// `Node::layout` walks up to the best ancestor to restart layout from before recomputing that
/// subtree. Marking the root dirty performs a full relayout.
pub(crate) fn layout_system(cx: &mut Context) {
    let _scope = crate::profiling::scope("layout_system");
    let mut hover_geometry_affected = false;
    text_system(cx);

    if !cx.style.relayout.is_empty() {
        // Padding can move a view's text without changing the view's own bounds, and only a change
        // of bounds marks the text for layout below.
        for entity in &cx.style.relayout {
            if cx.style.text.contains(*entity) {
                cx.style.text_layout.insert(*entity);
            }
        }

        // Determine the minimal set of subtree roots to lay out. Marking the root dirty triggers a full relayout.
        // Otherwise, relayout only the minimal set of dirty subtrees.
        let relayout_roots: Vec<Entity> = if cx.style.relayout.contains(&Entity::root()) {
            vec![Entity::root()]
        } else {
            let dirty = std::mem::take(&mut cx.style.relayout);
            minimal_layout_dirty_roots(&cx.tree, &dirty).into_iter().collect()
        };
        cx.style.relayout.clear();

        // Debug overlay: record which views undergo layout (the subtree of each restart root).
        // The overlay persists until the next layout pass, so schedule a redraw of the previously
        // highlighted views to erase their outlines before recording the new set.
        if cx.style.debug_layout {
            for entity in std::mem::take(&mut cx.style.laid_out) {
                cx.needs_redraw(entity);
            }
            let mut laid_out = HashSet::new();
            for &root in &relayout_roots {
                let restart = layout_restart_root(&cx.style, &cx.tree, root);
                for entity in LayoutTreeIterator::subtree(&cx.tree, restart) {
                    laid_out.insert(entity);
                }
            }
            cx.style.laid_out = laid_out;
        }

        for entity in relayout_roots {
            entity.layout(
                &mut cx.cache,
                &cx.tree,
                &cx.style,
                &mut SubLayout {
                    text_context: &mut cx.text_context,
                    resource_manager: &cx.resource_manager,
                },
            );
        }

        let cx = &mut EventContext::new(cx);

        let iter = LayoutTreeIterator::full(cx.tree);

        for entity in iter {
            cx.current = entity;
            if !cx.style.has_own_box(entity) {
                continue;
            }
            // Morphorm produces relative positions so convert to absolute.
            if let Some(parent) = cx.tree.get_layout_parent(entity) {
                let parent_bounds = cx.cache.get_bounds(parent);
                if let Some(bounds) = cx.cache.bounds.get_mut(entity)
                    && let Some(relative_bounds) = cx.cache.relative_bounds.get(entity)
                {
                    let x = relative_bounds.x + parent_bounds.x;
                    let y = relative_bounds.y + parent_bounds.y;
                    let w = relative_bounds.w;
                    let h = relative_bounds.h;

                    let mut geo_changed = GeoChanged::empty();

                    if x != bounds.x {
                        geo_changed.set(GeoChanged::POSX_CHANGED, true);
                    }

                    if y != bounds.y {
                        geo_changed.set(GeoChanged::POSY_CHANGED, true);
                    }

                    if w != bounds.w {
                        geo_changed.set(GeoChanged::WIDTH_CHANGED, true);
                        cx.cache.path.remove(entity);
                    }

                    if h != bounds.h {
                        geo_changed.set(GeoChanged::HEIGHT_CHANGED, true);
                        cx.cache.path.remove(entity);
                    }

                    if let Some(geo) = cx.cache.geo_changed.get_mut(entity) {
                        *geo = geo_changed;
                    }

                    let new_bounds = BoundingBox { x, y, w, h };

                    // if new_bounds != *bounds && *bounds != BoundingBox::default() {
                    //     cx.needs_redraw();
                    // }

                    *bounds = new_bounds;
                }
            }

            if let Some(geo) = cx.cache.geo_changed.get(entity).copied() {
                hover_geometry_affected |= hover_geometry_changed(entity, *cx.hovered, geo);

                if !geo.is_empty() && cx.style.text.contains(entity) {
                    cx.style.needs_text_layout(entity);
                }

                if !geo.is_empty()
                // && cx.style.text.get(entity).is_some()
                {
                    cx.needs_redraw();

                    cx.needs_retransform();
                    cx.needs_reclip();

                    // Cached draw bounds are independent of ancestor clips, except that clips with
                    // a single hidden axis extend to the window bounds.
                    if cx.tree.is_window(entity) {
                        for descendant in LayoutTreeIterator::subtree(cx.tree, entity).skip(1) {
                            cx.cache.draw_bounds.remove(descendant);
                        }
                    }
                }

                // TODO: Use geo changed to determine whether an entity needs to be redrawn.

                if !geo.is_empty() {
                    let mut event = Event::new(WindowEvent::GeometryChanged(geo))
                        .target(entity)
                        .origin(entity)
                        .propagate(Propagation::Direct);
                    visit_entity(cx, entity, &mut event);
                }
            }

            if let Some(geo) = cx.cache.geo_changed.get_mut(entity) {
                *geo = GeoChanged::empty();
            }
        }

        cx.style.system_flags.set(SystemFlags::RELAYOUT, false);
    }

    // Spans are skipped above, since text layout is what places them.
    let hovered_bounds = cx.cache.bounds.get(cx.hovered).copied();
    text_layout_system(cx);
    hover_geometry_affected |= cx.cache.bounds.get(cx.hovered).copied() != hovered_bounds;
    let transform_hover_changed = transform_system(cx);
    let clipping_hover_changed = clipping_system(cx);

    if (hover_geometry_affected || transform_hover_changed || clipping_hover_changed)
        && cx.captured.is_null()
        && let Some(proxy) = &cx.event_proxy
        && let Some(window) = hover_refresh_window(&cx.tree, cx.hovered, cx.windows.keys().copied())
    {
        // The hover of a window is tested against that window's views, so the refresh has to come from it.
        let event = ProxyEvent::new(InternalEvent::RefreshHover)
            .target(Entity::root())
            .origin(window)
            .propagate(Propagation::Up);

        proxy.send(event).expect("Failed to send event");
    }
}

/// Returns the window whose hover to refresh: the one containing the hovered view, or otherwise the first window.
fn hover_refresh_window(
    tree: &Tree<Entity>,
    hovered: Entity,
    windows: impl Iterator<Item = Entity>,
) -> Option<Entity> {
    let windows: Vec<Entity> = windows.collect();
    let containing = if windows.contains(&hovered) {
        Some(hovered)
    } else {
        tree.get_parent_window(hovered).filter(|window| windows.contains(window))
    };

    containing.or_else(|| windows.into_iter().min_by_key(|window| window.index()))
}

fn visit_entity(cx: &mut EventContext, entity: Entity, event: &mut Event) {
    // Send event to models attached to the entity
    if let Some(ids) =
        cx.models.get(&entity).map(|models| models.keys().cloned().collect::<Vec<_>>())
    {
        for id in ids {
            if let Some(mut model) =
                cx.models.get_mut(&entity).and_then(|models| models.remove(&id))
            {
                cx.current = entity;

                model.event(cx, event);

                cx.models.get_mut(&entity).and_then(|models| models.insert(id, model));
            }
        }
    }

    // Return early if the event was consumed by a model
    if event.meta.consumed {
        return;
    }

    // Send event to the view attached to the entity
    if let Some(mut view) = cx.views.remove(&entity) {
        cx.current = entity;
        view.event(cx, event);

        cx.views.insert(entity, view);
    }
}

#[cfg(test)]
mod tests {
    use super::{hover_geometry_changed, hover_refresh_window};
    use crate::prelude::*;

    #[test]
    fn hover_refresh_requires_geometry_change_on_hovered_entity() {
        let hovered = Entity::root();

        assert!(hover_geometry_changed(hovered, hovered, GeoChanged::WIDTH_CHANGED));
        assert!(hover_geometry_changed(hovered, hovered, GeoChanged::POSY_CHANGED));
        assert!(!hover_geometry_changed(hovered, hovered, GeoChanged::empty()));
        assert!(!hover_geometry_changed(Entity::null(), hovered, GeoChanged::WIDTH_CHANGED));
    }

    #[test]
    fn hover_is_refreshed_in_the_window_containing_the_hovered_view() {
        let mut cx = Context::default();
        let window = Element::new(&mut cx).entity();
        cx.tree.set_window(window, true);
        let inside = cx.with_current(window, |cx| Element::new(cx).entity());
        let other = Element::new(&mut cx).entity();
        cx.tree.set_window(other, true);
        let other_inside = cx.with_current(other, |cx| Element::new(cx).entity());
        let windows = [window, other];

        // The root is not a window here, as in an application which creates its windows explicitly, so a
        // refresh from it would find nothing under the cursor.
        let refresh = |hovered| hover_refresh_window(&cx.tree, hovered, windows.into_iter());
        assert_eq!(refresh(inside), Some(window));
        assert_eq!(refresh(other_inside), Some(other));
        assert_eq!(refresh(other), Some(other));
        assert_eq!(refresh(Entity::root()), Some(window));
        assert_eq!(refresh(Entity::null()), Some(window));
    }

    #[test]
    fn hover_is_refreshed_in_the_root_window_when_it_is_the_only_one() {
        let cx = Context::default();
        let hover = |hovered| hover_refresh_window(&cx.tree, hovered, [Entity::root()].into_iter());
        assert_eq!(hover(Entity::root()), Some(Entity::root()));
        assert_eq!(hover(Entity::null()), Some(Entity::root()));
    }
}
