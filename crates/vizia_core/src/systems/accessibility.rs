use crate::{accessibility::IntoNode, events::ViewHandler, prelude::*};
use accesskit::{
    Node, NodeId, Orientation as AccessOrientation, Rect, Toggled, TreeInfo, TreeUpdate,
};
use hashbrown::HashMap;
use vizia_storage::LayoutTreeIterator;

/// Updates node properties from view properties
/// Should be run after layout so that things like bounding box are correct.
/// This system doesn't change the structure of the accessibility tree as this is done when views are built/removed.
pub fn accessibility_system(cx: &mut Context) {
    let _scope = crate::profiling::scope("accessibility_system");
    if !cx.style.reaccess.is_empty() {
        // Only update entities which are still in the tree, parents before children.
        let root = Entity::root();
        let mut entities = std::mem::take(&mut cx.style.reaccess)
            .into_iter()
            .filter(|entity| {
                cx.entity_manager.is_alive(*entity)
                    && (*entity == root || cx.tree.get_parent(*entity).is_some())
                    && !cx.tree.is_ignored(*entity)
            })
            .collect::<Vec<_>>();
        cx.tree.sort_by_depth(&mut entities);

        // All of the nodes are sent in one update so that a client never sees a tree where a node
        // refers to a node which was removed by another entity's update, such as the `controls` of a
        // combobox which refers to its popup.
        let mut nodes = Vec::new();

        for entity in entities {
            let mut access_context = AccessContext {
                current: entity,
                tree: &cx.tree,
                entity_identifiers: &cx.entity_identifiers,
                cache: &cx.cache,
                style: &cx.style,
                text_context: &mut cx.text_context,
            };

            if let Some(node) = get_access_node(&mut access_context, &mut cx.views, entity) {
                nodes.push((node.node_id(), node.node_builder));

                // If child nodes were generated then append them to the nodes list
                nodes.extend(
                    node.children
                        .into_iter()
                        .map(|child_node| (child_node.node_id(), child_node.node_builder)),
                );
            }
        }

        if !nodes.is_empty() {
            cx.tree_updates.push(Some(TreeUpdate {
                nodes,
                tree: None,
                tree_id: accesskit::TreeId::ROOT,
                focus: if cx.window_has_focus { cx.focused.accesskit_id() } else { NodeId(0u64) },
            }));
        }
    }

    merge_tree_updates(cx);
}

/// Merges the pending tree updates into a single update.
///
/// A client of the accessibility tree can query it between two updates, so each update must leave
/// the tree consistent. Views send their own update when they are built, while the properties of
/// other nodes, such as the `controls` of a combobox which refers to its popup, are updated later.
/// Applying these one at a time leaves nodes which refer to nodes that were already removed.
///
/// Where a node appears more than once, the last version of it is used. Nodes of views which were
/// built and removed again before the update was sent are dropped, as a client rejects nodes which
/// are not in the tree and are not a child of another node.
fn merge_tree_updates(cx: &mut Context) {
    if cx.tree_updates.len() < 2 {
        return;
    }

    let mut nodes: Vec<(NodeId, Node)> = Vec::new();
    let mut positions: HashMap<NodeId, usize> = HashMap::new();
    let mut tree = None;
    let mut focus = None;

    for update in cx.tree_updates.drain(..).flatten() {
        for (id, node) in update.nodes {
            match positions.get(&id) {
                Some(&position) => nodes[position].1 = node,
                None => {
                    positions.insert(id, nodes.len());
                    nodes.push((id, node));
                }
            }
        }
        tree = update.tree.or(tree);
        focus = Some(update.focus);
    }

    // Keep the nodes of views which are still in the tree, and the nodes they generate themselves,
    // such as the lines of a textbox, which are only referred to by the children of those nodes.
    let in_tree: hashbrown::HashSet<NodeId> =
        LayoutTreeIterator::full(&cx.tree).map(|entity| entity.accesskit_id()).collect();
    let mut keep: hashbrown::HashSet<NodeId> =
        nodes.iter().map(|(id, _)| *id).filter(|id| in_tree.contains(id)).collect();
    loop {
        let kept = keep.len();
        for (id, node) in &nodes {
            if keep.contains(id) {
                keep.extend(node.children().iter().copied());
            }
        }
        if keep.len() == kept {
            break;
        }
    }
    nodes.retain(|(id, _)| keep.contains(id));

    if let Some(focus) = focus {
        cx.tree_updates.push(Some(TreeUpdate {
            nodes,
            tree,
            tree_id: accesskit::TreeId::ROOT,
            focus,
        }));
    }
}

pub fn initial_accessibility_system(cx: &mut Context) -> TreeUpdate {
    let iterator = LayoutTreeIterator::full(&cx.tree);

    let mut nodes = vec![];

    for entity in iterator {
        let mut access_context = AccessContext {
            current: entity,
            tree: &cx.tree,
            entity_identifiers: &cx.entity_identifiers,
            cache: &cx.cache,
            style: &cx.style,
            text_context: &mut cx.text_context,
        };

        if let Some(node) = get_access_node(&mut access_context, &mut cx.views, entity) {
            // let navigable = cx
            //     .style
            //     .abilities
            //     .get(entity)
            //     .copied()
            //     .unwrap_or_default()
            //     .contains(Abilities::NAVIGABLE);

            // if node.node_builder.role() == Role::Unknown && !navigable {
            //     continue;
            // }

            //let mut nodes = vec![(node.node_id(), node.node_builder)];
            nodes.push((node.node_id(), node.node_builder));

            // If child nodes were generated then append them to the nodes list
            if !node.children.is_empty() {
                nodes.extend(
                    node.children
                        .into_iter()
                        .map(|child_node| (child_node.node_id(), child_node.node_builder)),
                );
            }
        }

        // }
    }

    TreeUpdate {
        nodes,
        tree: Some(TreeInfo::new(Entity::root().accesskit_id())),
        tree_id: accesskit::TreeId::ROOT,
        focus: Entity::root().accesskit_id(),
    }
}

pub(crate) fn get_access_node(
    cx: &mut AccessContext,
    views: &mut HashMap<Entity, Box<dyn ViewHandler>>,
    entity: Entity,
) -> Option<AccessNode> {
    let mut node_builder = Node::default();

    let role = cx.style.role.get(entity).copied();
    if let Some(role) = role {
        node_builder.set_role(role);
    }

    let bounds = cx.cache.get_bounds(entity);

    node_builder.set_bounds(Rect {
        x0: bounds.left() as f64,
        y0: bounds.top() as f64,
        x1: bounds.right() as f64,
        y1: bounds.bottom() as f64,
    });

    if let Some(disabled) = cx.style.disabled.get(entity).copied() {
        if disabled {
            node_builder.set_disabled();
        } else {
            node_builder.clear_disabled();
        }
    }

    let focusable = cx
        .style
        .abilities
        .get(entity)
        .map(|flags| flags.contains(Abilities::NAVIGABLE))
        .unwrap_or(false);

    if focusable {
        node_builder.add_action(Action::Focus);
    } else {
        node_builder.remove_action(Action::Focus);
    }

    if let Some(value) = cx.style.text_value.get(entity) {
        node_builder.set_value(value.clone().into_boxed_str());
    }

    if let Some(name) = cx.style.name.get(entity) {
        match cx.style.role.get(entity) {
            Some(Role::Label | Role::TextRun) => {
                node_builder.set_value(name.clone().into_boxed_str());
            }
            _ => {
                node_builder.set_label(name.clone().into_boxed_str());
            }
        }
    }

    if let Some(numeric_value) = cx.style.numeric_value.get(entity) {
        node_builder.set_numeric_value(*numeric_value);
    }

    if let Some(hidden) = cx.style.hidden.get(entity) {
        if *hidden {
            node_builder.set_hidden();
        } else {
            node_builder.clear_hidden();
        }
    }

    let has_expanded = cx.style.expanded.get(entity).copied();
    if let Some(expanded) = has_expanded {
        node_builder.set_expanded(expanded);
    }

    if let Some(has_popup) = cx.style.has_popup.get(entity).copied() {
        node_builder.set_has_popup(has_popup);
    }

    // A button which reports an expanded state is a disclosure button, such as a collapsible header.
    if cx.style.has_popup.get(entity).is_some()
        || (role == Some(Role::Button) && has_expanded.is_some())
    {
        node_builder.add_action(if has_expanded == Some(true) {
            Action::Collapse
        } else {
            Action::Expand
        });
    }

    // A link is activated by clicking it, which a view with this role must handle.
    if role == Some(Role::Link) {
        node_builder.add_action(Action::Click);
    }

    if let Some(selected) = cx.style.selected.get(entity).copied() {
        node_builder.set_selected(selected);
    }

    if let Some(multiselectable) = cx.style.multiselectable.get(entity).copied() {
        if multiselectable {
            node_builder.set_multiselectable();
        } else {
            node_builder.clear_multiselectable();
        }
    }

    if let Some(sort_direction) = cx.style.sort_direction.get(entity).copied() {
        node_builder.set_sort_direction(sort_direction);
    } else {
        node_builder.clear_sort_direction();
    }

    if let Some(level) = cx.style.level.get(entity).copied() {
        node_builder.set_level(level);
    }

    if let Some(size_of_set) = cx.style.size_of_set.get(entity).copied() {
        node_builder.set_size_of_set(size_of_set);
    }

    if let Some(position_in_set) = cx.style.position_in_set.get(entity).copied() {
        node_builder.set_position_in_set(position_in_set);
    }

    if let Some(row_count) = cx.style.row_count.get(entity).copied() {
        node_builder.set_row_count(row_count);
    }

    if let Some(column_count) = cx.style.column_count.get(entity).copied() {
        node_builder.set_column_count(column_count);
    }

    if let Some(row_index) = cx.style.row_index.get(entity).copied() {
        node_builder.set_row_index(row_index);
    }

    if let Some(column_index) = cx.style.column_index.get(entity).copied() {
        node_builder.set_column_index(column_index);
    }

    if let Some(orientation) = cx.style.orientation.get(entity).copied() {
        let orientation = match orientation {
            Orientation::Horizontal => AccessOrientation::Horizontal,
            Orientation::Vertical => AccessOrientation::Vertical,
        };
        node_builder.set_orientation(orientation);
    }

    if let Some(live) = cx.style.live.get(entity) {
        node_builder.set_live(*live);
    }

    // if let Some(default_action_verb) = cx.style.default_action_verb.get(entity) {
    //     node_builder.set_default_action_verb(*default_action_verb);
    // }

    if let Some(labelled_by_id) = cx.style.labelled_by.get(entity)
        && let Some(labelled_by) = cx.resolve_entity_identifier(labelled_by_id)
    {
        node_builder.set_labelled_by(vec![labelled_by.accesskit_id()]);
    }

    if let Some(described_by_id) = cx.style.described_by.get(entity)
        && let Some(described_by) = cx.resolve_entity_identifier(described_by_id)
    {
        node_builder.set_described_by(vec![described_by.accesskit_id()]);
    }

    if let Some(controlled_id) = cx.style.controls.get(entity)
        && let Some(controlled) = cx.resolve_entity_identifier(controlled_id)
    {
        node_builder.set_controls(vec![controlled.accesskit_id()]);
    }

    if let Some(active_descendant_id) = cx.style.active_descendant.get(entity)
        && let Some(active_descendant) = cx.resolve_entity_identifier(active_descendant_id)
    {
        node_builder.set_active_descendant(active_descendant.accesskit_id());
    }

    let checkable = cx
        .style
        .abilities
        .get(entity)
        .map(|abilities| abilities.contains(Abilities::CHECKABLE))
        .unwrap_or_default();

    if checkable
        && let Some(checked) = cx
            .style
            .pseudo_classes
            .get(entity)
            .map(|pseudoclass| pseudoclass.contains(PseudoClassFlags::CHECKED))
    {
        if checked {
            node_builder.set_toggled(Toggled::True);
        } else {
            node_builder.set_toggled(Toggled::False);
        }
    }

    let mut node =
        AccessNode { node_id: entity.accesskit_id(), node_builder, children: Vec::new() };

    if let Some(view) = views.remove(&entity) {
        view.accessibility(cx, &mut node);

        views.insert(entity, view);
    }

    // Layout children
    let children =
        entity.child_iter(cx.tree).map(|entity| entity.accesskit_id()).collect::<Vec<_>>();

    // Children added by `accessibility` function
    let mut child_ids =
        node.children.iter().map(|child_node| child_node.node_id()).collect::<Vec<_>>();

    child_ids.extend(children);

    if !child_ids.is_empty() {
        node.node_builder.set_children(child_ids);
    }

    Some(node)
}
