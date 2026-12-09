use super::{Tree, id::NodeId};

impl<T> Tree<T> {
    /// Links a node that has no parent or siblings into the tree, between
    /// `prev_sibling` and `next_sibling` under `parent`.
    pub(super) fn attach(
        &mut self,
        node: NodeId,
        parent: Option<NodeId>,
        prev_sibling: Option<NodeId>,
        next_sibling: Option<NodeId>,
    ) {
        self.node_mut(node).parent = parent;
        self.update_neighbours(parent, prev_sibling, Some(node));
        self.update_neighbours(parent, Some(node), next_sibling);
    }

    /// Links `prev` and `next` to each other as adjacent children of
    /// `parent`. A missing `prev` makes `next` the first child, and a missing
    /// `next` makes `prev` the last child.
    pub(super) fn update_neighbours(
        &mut self,
        parent: Option<NodeId>,
        prev: Option<NodeId>,
        next: Option<NodeId>,
    ) {
        if let Some(prev) = prev {
            self.node_mut(prev).next_sibling = next;
        } else if let Some(id) = parent {
            self.node_mut(id).first_child = next;
        }

        if let Some(next) = next {
            self.node_mut(next).previous_sibling = prev;
        } else if let Some(id) = parent {
            self.node_mut(id).last_child = prev;
        }
    }
}
