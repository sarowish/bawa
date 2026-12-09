use bawa_core::tree::{
    NodeId, Tree,
    traverse::{Traverse, next_start},
};
use std::collections::HashSet;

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
    /// Does nothing if `id` is `None`, the root or a node that isn't attached to the root.
    ///
    /// # Examples
    /// ```
    /// use bawa_core::tree::Tree;
    /// use bawa::ui::tree::TreeState;
    ///
    /// let mut tree = Tree::default();
    ///
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let a_b = tree.add_value("b");
    ///
    /// tree.append(r, a);
    /// tree.append(a, a_b);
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
            if !tree.contains(id) || tree.detached_from_root(id) || tree.root() == Some(id) {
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
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// tree.append(r, a);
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

    /// Selects the next visible item or the first one if no item is selected.
    ///
    /// # Examples
    ///
    /// ```
    /// use bawa_core::tree::Tree;
    /// use bawa::ui::tree::TreeState;
    ///
    /// let mut tree = Tree::default();
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    /// let a_c = tree.add_value("c");
    /// let a_c_d = tree.add_value("d");
    /// tree.append(r, a);
    /// tree.append(a, a_c);
    /// tree.append(a_c, a_c_d);
    /// tree.append(r, b);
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
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    /// let a_c = tree.add_value("c");
    /// let a_c_d = tree.add_value("d");
    ///
    /// tree.append(r, a);
    /// tree.append(a, a_c);
    /// tree.append(a_c, a_c_d);
    /// tree.append(r, b);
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
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    ///
    /// tree.append(r, a);
    /// tree.append(r, b);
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
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    /// let b_c =  tree.add_value("c");
    ///
    /// tree.append(r, a);
    /// tree.append(r, b);
    /// tree.append(b, b_c);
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
