use bawa_core::tree::{
    NodeId, Tree,
    traverse::{Edge, Traverse, next_start},
};
use std::{collections::HashSet, iter::successors};

#[derive(Default)]
pub struct TreeState {
    pub selected: Option<NodeId>,
    pub offset: usize,
    pub marked: HashSet<NodeId>,
    pub active: Option<NodeId>,
    /// The folders whose children are shown.
    pub expanded: HashSet<NodeId>,
}

impl TreeState {
    /// Sets the node with the given `id` as the selected item and expands its ancestors.
    ///
    /// Does nothing if `id` is `None`, the root or a node that isn't in the tree.
    ///
    /// # Examples
    /// ```
    /// use bawa_core::tree::Tree;
    /// use bawa::ui::tree::TreeState;
    ///
    /// let mut tree = Tree::default();
    ///
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let a_b = tree.append_value(a, "b");
    ///
    /// let mut state = TreeState::default();
    ///
    /// assert!(!state.expanded.contains(&a));
    ///
    /// state.select(Some(a_b), &tree);
    ///
    /// assert!(state.expanded.contains(&a));
    /// ```
    pub fn select<T>(&mut self, id: Option<NodeId>, tree: &Tree<T>) {
        if let Some(id) = id {
            if !tree.contains(id) || tree.root() == Some(id) {
                return;
            }

            self.expanded.extend(tree.ancestors(id));
        }

        self.select_unchecked(id);
    }

    /// Sets the node with the given `id` as the selected item.
    ///
    /// Does nothing if `id` is `None`. Doesn't check that the node is in the tree, that it isn't
    /// the root or that its ancestors are expanded.
    ///
    /// # Examples
    /// ```
    /// use bawa_core::tree::Tree;
    /// use bawa::ui::tree::TreeState;
    ///
    /// let mut tree = Tree::default();
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    ///
    /// let mut state = TreeState::default();
    /// state.select_unchecked(Some(a));
    ///
    /// assert_eq!(state.selected, Some(a));
    /// ```
    pub fn select_unchecked(&mut self, id: Option<NodeId>) {
        if id.is_some() {
            self.selected = id;
        }
    }

    pub fn mark(&mut self, id: NodeId) -> bool {
        self.marked.insert(id)
    }

    pub fn unmark(&mut self, id: NodeId) -> bool {
        self.marked.remove(&id)
    }

    /// Removes the node with the given id and its descendants from `tree`,
    /// and forgets their ids: none of them stays selected, marked, expanded
    /// or active. Returns the removed nodes as a tree of their own, or `None`
    /// if `tree` has no such node.
    ///
    /// If the selected item is removed, the visible item before the removed
    /// node is selected instead, or if there's none, the first visible item
    /// after its descendants.
    pub fn remove<T>(&mut self, tree: &mut Tree<T>, id: NodeId) -> Option<Tree<T>> {
        if !tree.contains(id) {
            return None;
        }

        if self
            .selected
            .is_some_and(|selected| tree.descendants(id).any(|node| node == selected))
        {
            self.selected = self.nearest_outside(tree, id);
        }

        let removed = tree.remove(id)?;

        self.marked.retain(|id| !removed.contains(*id));
        self.expanded.retain(|id| !removed.contains(*id));
        self.active = self.active.filter(|id| !removed.contains(*id));

        Some(removed)
    }

    /// Returns the visible item before the node with the given id, or if
    /// there's none, the first visible item after its descendants.
    fn nearest_outside<T>(&self, tree: &Tree<T>, id: NodeId) -> Option<NodeId> {
        let is_expanded = |id| self.expanded.contains(&id);

        let before = next_start(
            &mut successors(Some(Edge::Start(id)), |edge| {
                edge.prev_visible(tree, is_expanded)
            })
            .skip(1),
        )
        // Walking back from the first item reaches the root, which isn't an item.
        .filter(|before| Some(*before) != tree.root());

        // Walking on from the node's end skips its descendants. It enters no
        // folder before reaching the first item, so folds don't matter.
        before.or_else(|| next_start(&mut successors(Some(Edge::End(id)), |edge| edge.next(tree))))
    }

    /// Selects the next visible item or the first one if no item is selected.
    ///
    /// # Examples
    ///
    /// ```
    /// use bawa_core::tree::Tree;
    /// use bawa::ui::tree::TreeState;
    ///
    /// let mut tree = Tree::default();
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let a_c = tree.append_value(a, "c");
    /// let a_c_d = tree.append_value(a_c, "d");
    /// let b = tree.append_value(r, "b");
    ///
    /// let mut state = TreeState::default();
    /// state.expanded.insert(a);
    ///
    /// state.select_next(&tree);
    /// assert_eq!(state.selected, Some(a));
    /// state.select_next(&tree);
    /// assert_eq!(state.selected, Some(a_c));
    /// state.select_next(&tree);
    /// assert_eq!(state.selected, Some(b));
    /// state.select_next(&tree);
    /// assert_eq!(state.selected, Some(a));
    /// state.expanded.remove(&a);
    /// state.select_next(&tree);
    /// assert_eq!(state.selected, Some(b));
    /// ```
    pub fn select_next<T>(&mut self, tree: &Tree<T>) {
        if let Some((id, root)) = self.selected.zip(tree.root()) {
            self.selected = next_start(
                &mut Traverse::new(root, tree)
                    .visible(|id| self.expanded.contains(&id))
                    .from(id)
                    .skip(1),
            );
        }

        if self.selected.is_none() {
            self.select_first(tree);
        }
    }

    /// Selects the previous visible item or the last one if no item is selected.
    ///
    /// # Examples
    ///
    /// ```
    /// use bawa_core::tree::Tree;
    /// use bawa::ui::tree::TreeState;
    ///
    /// let mut tree = Tree::default();
    ///
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let a_c = tree.append_value(a, "c");
    /// let a_c_d = tree.append_value(a_c, "d");
    /// let b = tree.append_value(r, "b");
    ///
    /// let mut state = TreeState::default();
    /// state.expanded.insert(a);
    ///
    /// state.select_prev(&tree);
    /// assert_eq!(state.selected, Some(b));
    /// state.select_prev(&tree);
    /// assert_eq!(state.selected, Some(a_c));
    /// state.select_prev(&tree);
    /// assert_eq!(state.selected, Some(a));
    /// state.select_prev(&tree);
    /// assert_eq!(state.selected, Some(b));
    /// state.expanded.remove(&a);
    /// state.select_prev(&tree);
    /// assert_eq!(state.selected, Some(a));
    /// ```
    pub fn select_prev<T>(&mut self, tree: &Tree<T>) {
        if let Some((id, root)) = self.selected.zip(tree.root()) {
            self.selected = next_start(
                &mut Traverse::new(root, tree)
                    .visible(|id| self.expanded.contains(&id))
                    .to(id)
                    .rev()
                    .skip(1),
            );
        }

        if self.selected.is_none() {
            self.select_last(tree);
        }
    }

    /// Selects the first item of the tree.
    ///
    /// # Examples
    ///
    /// ```
    /// use bawa_core::tree::Tree;
    /// use bawa::ui::tree::TreeState;
    ///
    /// let mut tree = Tree::default();
    ///
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let b = tree.append_value(r, "b");
    ///
    /// let mut state = TreeState::default();
    /// state.select_first(&tree);
    ///
    /// assert_eq!(state.selected, Some(a));
    /// ```
    pub fn select_first<T>(&mut self, tree: &Tree<T>) {
        self.selected = tree.root().and_then(|root| tree[root].first_child());
    }

    /// Selects the last visible item of the tree.
    ///
    /// # Examples
    ///
    /// ```
    /// use bawa_core::tree::Tree;
    /// use bawa::ui::tree::TreeState;
    ///
    /// let mut tree = Tree::default();
    ///
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let b = tree.append_value(r, "b");
    /// let b_c = tree.append_value(b, "c");
    ///
    /// let mut state = TreeState::default();
    /// state.expanded.insert(b);
    /// state.select_last(&tree);
    ///
    /// assert_eq!(state.selected, Some(b_c));
    /// ```
    pub fn select_last<T>(&mut self, tree: &Tree<T>) {
        self.selected =
            std::iter::successors(tree.root().and_then(|root| tree[root].last_child()), |id| {
                self.expanded
                    .contains(id)
                    .then(|| tree.get(*id).and_then(|node| node.last_child()))
                    .flatten()
            })
            .last();
    }
}

#[cfg(test)]
mod tests {
    use super::TreeState;
    use bawa_core::tree::Tree;
    use std::collections::HashSet;

    #[test]
    fn removing_a_folder_forgets_its_descendants() {
        let mut tree = Tree::default();
        let r = tree.insert_root("r");
        let a = tree.append_value(r, "a");
        let b = tree.append_value(r, "b");
        let b_c = tree.append_value(b, "c");
        let b_d = tree.append_value(b, "d");
        let e = tree.append_value(r, "e");

        let mut state = TreeState {
            selected: Some(b_d),
            marked: HashSet::from([b_c, e]),
            active: Some(b_c),
            expanded: HashSet::from([b]),
            ..TreeState::default()
        };

        state.remove(&mut tree, b);

        assert_eq!(state.selected, Some(a));
        assert_eq!(state.marked, HashSet::from([e]));
        assert_eq!(state.active, None);
        assert!(state.expanded.is_empty());
    }

    #[test]
    fn removing_the_selected_first_item_selects_the_item_after_it() {
        let mut tree = Tree::default();
        let r = tree.insert_root("r");
        let a = tree.append_value(r, "a");
        tree.append_value(a, "x");
        let b = tree.append_value(r, "b");
        tree.append_value(r, "c");

        let mut state = TreeState {
            selected: Some(a),
            expanded: HashSet::from([a]),
            ..TreeState::default()
        };

        state.remove(&mut tree, a);

        assert_eq!(state.selected, Some(b));
    }
}
