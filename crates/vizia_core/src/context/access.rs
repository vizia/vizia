use accesskit::{Node, NodeId, Rect, TextDirection, TextSelection};
use hashbrown::HashMap;

use crate::{cache::CachedData, prelude::*, text::TextContext};

/// A context used for configuring the accessibility features of a view.
pub struct AccessContext<'a> {
    pub(crate) current: Entity,
    pub(crate) tree: &'a Tree<Entity>,
    pub(crate) entity_identifiers: &'a HashMap<String, Entity>,
    pub(crate) style: &'a Style,
    pub(crate) cache: &'a CachedData,
    pub(crate) text_context: &'a mut TextContext,
}

impl AccessContext<'_> {
    /// Returns the bounds of the current view.
    pub fn bounds(&self) -> BoundingBox {
        self.cache.get_bounds(self.current)
    }

    /// Finds the entity that identifier identifies.
    pub fn resolve_entity_identifier(&self, identity: &str) -> Option<Entity> {
        self.entity_identifiers.get(identity).copied()
    }
}

/// Wrapper around an accesskit node builder, a node id, and a list of children to be added to the node.
#[derive(Debug)]
pub struct AccessNode {
    pub(crate) node_id: NodeId,
    pub(crate) node_builder: Node,
    pub(crate) children: Vec<AccessNode>,
}

impl AccessNode {
    /// Creates a new [AccessNode] from a parent [NodeId] and a child index.
    pub fn new_from_parent(parent_id: NodeId, index: usize) -> Self {
        // Concatenate the parent id with the index of the text line to form a unique node id.
        let mut node_id = parent_id.0 << 32;
        node_id |= index as u64;
        let node_id: NodeId = NodeId(node_id);

        Self { node_id, node_builder: Node::default(), children: Vec::new() }
    }

    /// Returns the accesskit id of the access node.
    pub(crate) fn node_id(&self) -> NodeId {
        self.node_id
    }

    /// Adds a child accessibility node.
    pub fn add_child(&mut self, child: AccessNode) {
        self.children.push(child);
    }

    /// Sets the role of the node.
    pub fn set_role(&mut self, role: Role) {
        self.node_builder.set_role(role);
    }

    /// Sets whether this node permits focus and selection but not editing.
    pub fn set_read_only(&mut self, read_only: bool) {
        if read_only {
            self.node_builder.set_read_only();
        } else {
            self.node_builder.clear_read_only();
        }
    }

    /// Sets the direction of any text within the node.
    pub fn set_text_direction(&mut self, text_direction: TextDirection) {
        self.node_builder.set_text_direction(text_direction);
    }

    /// Sets the specified selection of any text within the node.
    pub fn set_text_selection(&mut self, text_selection: TextSelection) {
        self.node_builder.set_text_selection(text_selection);
    }

    /// Sets the accessibility bounds of the node. This is not the same as the layout bounds.
    pub fn set_bounds(&mut self, bounds: BoundingBox) {
        self.node_builder.set_bounds(Rect {
            x0: bounds.left() as f64,
            y0: bounds.top() as f64,
            x1: bounds.right() as f64,
            y1: bounds.bottom() as f64,
        });
    }

    /// Sets the value of a node.
    pub fn set_value(&mut self, value: impl Into<Box<str>>) {
        self.node_builder.set_value(String::from(value.into()));
    }

    /// Sets the array of character lengths for a text node.
    pub fn set_character_lengths(&mut self, character_lengths: impl Into<Box<[u8]>>) {
        self.node_builder.set_character_lengths(Vec::from(character_lengths.into()));
    }

    /// Sets the array of character positions for a text node.
    pub fn set_character_positions(&mut self, character_positions: impl Into<Box<[f32]>>) {
        self.node_builder.set_character_positions(Vec::from(character_positions.into()));
    }

    /// Sets the array of character widths for a text node.
    pub fn set_character_widths(&mut self, character_widths: impl Into<Box<[f32]>>) {
        self.node_builder.set_character_widths(Vec::from(character_widths.into()));
    }

    /// Sets the array of word start character positions for a text node.
    pub fn set_word_starts(&mut self, word_starts: impl Into<Box<[u8]>>) {
        self.node_builder.set_word_starts(Vec::from(word_starts.into()));
    }

    /// Sets the placeholder of a text input node.
    pub fn set_placeholder(&mut self, placeholder: impl Into<Box<str>>) {
        self.node_builder.set_placeholder(String::from(placeholder.into()));
    }

    /// Sets the step for a numerical node.
    pub fn set_numeric_value_step(&mut self, value: f64) {
        self.node_builder.set_numeric_value_step(value);
    }

    /// Sets the value for a numerical node.
    pub fn set_numeric_value(&mut self, value: f64) {
        self.node_builder.set_numeric_value(value);
    }

    /// Sets the jump for a numerical node.
    pub fn set_numeric_value_jump(&mut self, value: f64) {
        self.node_builder.set_numeric_value_jump(value);
    }

    /// Sets the minimum for a numerical node.
    pub fn set_min_numeric_value(&mut self, value: f64) {
        self.node_builder.set_min_numeric_value(value);
    }

    /// Sets the maximum for a numerical node.
    pub fn set_max_numeric_value(&mut self, value: f64) {
        self.node_builder.set_max_numeric_value(value);
    }
}

#[cfg(test)]
mod tests {
    use super::AccessNode;
    use accesskit::NodeId;

    #[test]
    fn access_node_exposes_read_only_state() {
        let mut node = AccessNode::new_from_parent(NodeId(1), 0);
        node.set_read_only(true);
        assert!(node.node_builder.is_read_only());
        node.set_read_only(false);
        assert!(!node.node_builder.is_read_only());
    }
}
