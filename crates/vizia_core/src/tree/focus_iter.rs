use crate::entity::Entity;
use crate::prelude::Style;
use crate::style::Abilities;
use vizia_id::GenerationalId;
use vizia_storage::{
    DoubleEndedTreeTour, FocusTreeIterator, TourDirection, Tree, TreeExt, TreeTour,
};

/// Should the user be able to navigate to the entity with tab?
pub(crate) fn is_navigatable(
    tree: &Tree<Entity>,
    style: &Style,
    node: Entity,
    lock_focus_to: Entity,
) -> bool {
    // Skip invisible widgets
    // if cx.cache.get_visibility(node) == Visibility::Hidden {
    //     return false;
    // }

    // Skip disabled widgets
    if style.disabled.get(node).cloned().unwrap_or_default() {
        return false;
    }

    // Skip non-displayed widgets, and widgets inside one. Nothing above `lock_focus_to` is checked,
    // because a dialog can be built before the styles that show its parents are applied.
    let hidden_parent = node
        .parent_iter(tree)
        .take_while(|entity| *entity != lock_focus_to)
        .any(|entity| {
            style.is_hidden(entity) || style.hidden.get(entity).copied().unwrap_or(false)
        });
    if style.is_hidden(node)
        || style.hidden.get(node).copied().unwrap_or(false)
        || hidden_parent
    {
        return false;
    }

    // Skip nodes outside of the subtree
    if !node.is_descendant_of(tree, lock_focus_to) {
        return false;
    }

    // Skip ignored widgets
    if tree.is_ignored(node) {
        return false;
    }

    style
        .abilities
        .get(node)
        .map(|abilities| abilities.contains(Abilities::NAVIGABLE))
        .unwrap_or(false)
}

/// Get the next entity to be focused during forward keyboard navigation.
pub(crate) fn focus_forward(
    tree: &Tree<Entity>,
    style: &Style,
    node: Entity,
    lock_focus_to: Entity,
) -> Option<Entity> {
    FocusTreeIterator::new(
        tree,
        DoubleEndedTreeTour::new(Some(node), Some(Entity::root())),
        |node| {
            style.is_hidden(node) || style.hidden.get(node).copied().unwrap_or(false)
        },
    )
    .skip(1)
    .find(|node| is_navigatable(tree, style, *node, lock_focus_to))
}

/// Get the next entity to be focused during backward keybaord navigation.
pub(crate) fn focus_backward(
    tree: &Tree<Entity>,
    style: &Style,
    node: Entity,
    lock_focus_to: Entity,
) -> Option<Entity> {
    let mut iter = FocusTreeIterator::new(
        tree,
        DoubleEndedTreeTour::new_raw(
            TreeTour::new(Some(Entity::root())),
            TreeTour::with_direction(Some(node), TourDirection::Leaving),
        ),
        |node| {
            // Check if any ancestors are not displayed, up to `lock_focus_to` like `is_navigatable`.
            // TODO: Think of a better way to do thus.
            for ancestor in node.parent_iter(tree).take_while(|entity| *entity != lock_focus_to) {
                if style.is_hidden(ancestor)
                    || style.hidden.get(ancestor).copied().unwrap_or(false)
                {
                    return true;
                }
            }

            false
        },
    );
    iter.next_back();
    iter.rfind(|node| is_navigatable(tree, style, *node, lock_focus_to))
}
