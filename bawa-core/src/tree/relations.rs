use super::{Tree, id::NodeId};

impl<T> Tree<T> {
    pub(super) fn on_insert(
        &mut self,
        new: NodeId,
        parent: Option<NodeId>,
        prev_sibling: Option<NodeId>,
        next_sibling: Option<NodeId>,
    ) {
        self.node_mut(new).parent = parent;
        self.update_neighbours(parent, prev_sibling, Some(new));
        self.update_neighbours(parent, Some(new), next_sibling);
    }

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
