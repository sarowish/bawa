pub use id::NodeId;
pub use node::Node;
use std::{collections::HashMap, ops::Index};
use traverse::{
    Ancestors, Children, Descendants, FollowingSiblings, PrecedingSiblings, Predecessors, Visible,
};

mod id;
mod node;
mod relations;
pub mod traverse;

macro_rules! skip_first {
    ($s:expr) => {{
        let mut s = $s;
        s.next();
        s
    }};
}

#[derive(Debug)]
pub struct Tree<T> {
    /// The map's order is arbitrary, so nodes are never iterated through it.
    /// Every walk starts from the root.
    nodes: HashMap<NodeId, Node<T>, foldhash::fast::RandomState>,
    root: Option<NodeId>,
}

impl<T> Tree<T> {
    /// Returns a reference to the node with the given id or `None` if there is no such node.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let id = tree.insert_root(2);
    ///
    /// let mut other_tree = Tree::default();
    /// let other_id = other_tree.insert_root(2);
    ///
    /// assert!(tree.get(id).is_some());
    /// assert!(tree.get(other_id).is_none());
    /// ```
    pub fn get(&self, id: NodeId) -> Option<&Node<T>> {
        self.nodes.get(&id)
    }

    /// Returns a mutable reference to the value of the node with the given id or `None` if there
    /// is no such node.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let id = tree.insert_root(2);
    ///
    /// if let Some(value) = tree.get_mut(id) {
    ///     *value = 3;
    /// }
    ///
    /// assert_eq!(*tree[id], 3);
    /// ```
    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut T> {
        self.nodes.get_mut(&id).map(|node| &mut node.value)
    }

    /// Returns `true` if the tree has a node with the given id.
    pub fn contains(&self, id: NodeId) -> bool {
        self.nodes.contains_key(&id)
    }

    /// Returns the node with the given id, for changing its relations.
    ///
    /// # Panics
    ///
    /// If the tree has no node with the given id.
    fn node_mut(&mut self, id: NodeId) -> &mut Node<T> {
        self.nodes.get_mut(&id).expect(NO_SUCH_NODE)
    }

    /// Returns the id of the root node, or `None` if the tree is empty.
    pub fn root(&self) -> Option<NodeId> {
        self.root
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Removes every node. Ids of the removed nodes don't find the nodes
    /// added afterwards.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.insert_root("r");
    ///
    /// tree.clear();
    /// assert!(tree.is_empty());
    ///
    /// let new_r = tree.insert_root("r");
    /// assert!(!tree.contains(r));
    /// assert_eq!(tree.root(), Some(new_r));
    /// ```
    pub fn clear(&mut self) {
        self.nodes.clear();
        self.root = None;
    }

    /// Creates the root node with the given value and returns its id.
    ///
    /// # Panics
    ///
    /// If the tree already has a root.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.insert_root("r");
    ///
    /// assert_eq!(tree.root(), Some(r));
    /// assert_eq!(*tree[r], "r");
    /// ```
    pub fn insert_root(&mut self, value: T) -> NodeId {
        assert!(self.root.is_none(), "the tree already has a root");

        let id = NodeId::new();
        self.nodes.insert(id, Node::new(value));
        self.root = Some(id);
        id
    }

    /// Creates a node with the given value as `parent`'s last child and
    /// returns its id.
    ///
    /// # Panics
    ///
    /// If the tree has no node with the id `parent`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let a_b = tree.append_value(a, "b");
    ///
    /// assert_eq!(tree[r].last_child(), Some(a));
    /// assert_eq!(tree[a_b].parent(), Some(a));
    /// ```
    pub fn append_value(&mut self, parent: NodeId, value: T) -> NodeId {
        let last_child = self[parent].last_child;

        let id = NodeId::new();
        self.nodes.insert(id, Node::new(value));
        self.attach(id, Some(parent), last_child, None);
        id
    }

    /// Removes the node with the given id and its descendants, and returns
    /// them as a tree of their own with the node as its root. Returns `None`
    /// if there is no such node.
    ///
    /// The removed nodes keep their ids, so the ids find them in the returned
    /// tree and no longer find anything in this one. Removing the root leaves
    /// this tree empty.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let a_c = tree.append_value(a, "c");
    /// let b = tree.append_value(r, "b");
    ///
    /// let removed = tree.remove(a).unwrap();
    ///
    /// assert!(!tree.contains(a));
    /// assert!(!tree.contains(a_c));
    /// assert_eq!(tree.children(r).collect::<Vec<_>>(), [b]);
    ///
    /// assert_eq!(removed.root(), Some(a));
    /// assert_eq!(removed.children(a).collect::<Vec<_>>(), [a_c]);
    ///
    /// assert!(tree.remove(a).is_none());
    /// ```
    pub fn remove(&mut self, id: NodeId) -> Option<Self> {
        if !self.contains(id) {
            return None;
        }

        self.detach(id);

        let ids = self.descendants(id).collect::<Vec<_>>();
        let nodes = ids
            .into_iter()
            .map(|id| (id, self.nodes.remove(&id).expect(NO_SUCH_NODE)))
            .collect();

        if self.root == Some(id) {
            self.root = None;
        }

        Some(Self {
            nodes,
            root: Some(id),
        })
    }

    /// Returns the id of the node's parent, unless the parent is the root or
    /// there's no such node.
    pub fn non_root_parent(&self, id: NodeId) -> Option<NodeId> {
        self.get(id)?
            .parent
            .filter(|parent| Some(*parent) != self.root)
    }

    /// Moves `node`, with its descendants, to be `parent`'s last child.
    ///
    /// # Panics
    ///
    /// If either id isn't in the tree. In debug builds, also if `parent` is
    /// `node` or one of its descendants, which includes moving the root.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let b = tree.append_value(r, "b");
    ///
    /// tree.append(a, b);
    ///
    /// assert_eq!(tree.children(r).collect::<Vec<_>>(), [a]);
    /// assert_eq!(tree.children(a).collect::<Vec<_>>(), [b]);
    /// ```
    pub fn append(&mut self, parent: NodeId, node: NodeId) {
        self.check_move(node, parent);
        self.detach(node);

        // Read after detaching: `node` may have been the last child.
        let last_child = self[parent].last_child;
        self.attach(node, Some(parent), last_child, None);
    }

    /// Moves `node`, with its descendants, to be `parent`'s first child.
    ///
    /// # Panics
    ///
    /// If either id isn't in the tree. In debug builds, also if `parent` is
    /// `node` or one of its descendants, which includes moving the root.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let b = tree.append_value(r, "b");
    ///
    /// tree.prepend(r, b);
    ///
    /// assert_eq!(tree.children(r).collect::<Vec<_>>(), [b, a]);
    /// ```
    pub fn prepend(&mut self, parent: NodeId, node: NodeId) {
        self.check_move(node, parent);
        self.detach(node);

        // Read after detaching: `node` may have been the first child.
        let first_child = self[parent].first_child;
        self.attach(node, Some(parent), None, first_child);
    }

    /// Moves `node`, with its descendants, to right after `sibling`.
    ///
    /// # Panics
    ///
    /// If either id isn't in the tree. In debug builds, also if `sibling` is
    /// the root, or `node` or one of its descendants.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let b = tree.append_value(r, "b");
    /// let c = tree.append_value(r, "c");
    ///
    /// tree.insert_after(a, c);
    ///
    /// assert_eq!(tree.children(r).collect::<Vec<_>>(), [a, c, b]);
    /// ```
    pub fn insert_after(&mut self, sibling: NodeId, node: NodeId) {
        self.check_move(node, sibling);
        debug_assert!(Some(sibling) != self.root, "{ROOT_SIBLING}");
        self.detach(node);

        // Read after detaching: `node` may have been the next sibling.
        let (parent, next) = {
            let sibling = &self[sibling];
            (sibling.parent, sibling.next_sibling)
        };

        self.attach(node, parent, Some(sibling), next);
    }

    /// Moves `node`, with its descendants, to right before `sibling`.
    ///
    /// # Panics
    ///
    /// If either id isn't in the tree. In debug builds, also if `sibling` is
    /// the root, or `node` or one of its descendants.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let b = tree.append_value(r, "b");
    /// let c = tree.append_value(r, "c");
    ///
    /// tree.insert_before(a, c);
    ///
    /// assert_eq!(tree.children(r).collect::<Vec<_>>(), [c, a, b]);
    /// ```
    pub fn insert_before(&mut self, sibling: NodeId, node: NodeId) {
        self.check_move(node, sibling);
        debug_assert!(Some(sibling) != self.root, "{ROOT_SIBLING}");
        self.detach(node);

        // Read after detaching: `node` may have been the previous sibling.
        let (parent, prev) = {
            let sibling = &self[sibling];
            (sibling.parent, sibling.previous_sibling)
        };

        self.attach(node, parent, prev, Some(sibling));
    }

    /// Checks that `node` can be moved into or next to `target` before
    /// anything is changed, so a failed move leaves the tree as it was.
    ///
    /// The check for cycles walks `node`'s subtree, so it only runs in debug
    /// builds.
    fn check_move(&self, node: NodeId, target: NodeId) {
        assert!(
            self.contains(node) && self.contains(target),
            "{NO_SUCH_NODE}"
        );
        debug_assert!(
            !self.descendants(node).any(|id| id == target),
            "can't move a node into or next to itself or its descendants"
        );
    }

    /// Unlinks the node from its parent and siblings. Its descendants stay
    /// linked to it.
    ///
    /// The node stays in the map but can't be reached from the root, so
    /// every caller attaches it again or takes it out of the map.
    fn detach(&mut self, id: NodeId) {
        let node = self.node_mut(id);
        let parent = node.parent.take();
        let prev = node.previous_sibling.take();
        let next = node.next_sibling.take();

        self.update_neighbours(parent, prev, next);
    }

    /// Returns an iterator over the ids of the tree's nodes, starting with the root
    /// and going depth-first.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let a_d = tree.append_value(a, "d");
    /// let a_d_g = tree.append_value(a_d, "g");
    /// let a_e = tree.append_value(a, "e");
    /// let b = tree.append_value(r, "b");
    /// let b_f = tree.append_value(b, "f");
    /// let c = tree.append_value(r, "c");
    ///
    /// let mut iter = tree.iter_ids();
    /// assert_eq!(iter.next(), Some(r));
    /// assert_eq!(iter.next(), Some(a));
    /// assert_eq!(iter.next(), Some(a_d));
    /// assert_eq!(iter.next(), Some(a_d_g));
    /// assert_eq!(iter.next(), Some(a_e));
    /// assert_eq!(iter.next(), Some(b));
    /// assert_eq!(iter.next(), Some(b_f));
    /// assert_eq!(iter.next(), Some(c));
    ///
    /// assert_eq!(iter.next(), None);
    /// ```
    pub fn iter_ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.root
            .into_iter()
            .flat_map(|root| self.descendants(root))
    }

    /// Returns an iterator over the nodes.
    pub fn iter_nodes(&self) -> impl Iterator<Item = &Node<T>> {
        self.iter_ids().map(|id| &self[id])
    }

    /// Returns an iterator over [parent](NodeId)'s children.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let b = tree.append_value(r, "b");
    /// let b_d = tree.append_value(b, "d");
    /// let b_e = tree.append_value(b, "e");
    /// let c = tree.append_value(r, "c");
    ///
    /// let mut iter = tree.children(r);
    /// assert_eq!(iter.next(), Some(a));
    /// assert_eq!(iter.next(), Some(b));
    /// assert_eq!(iter.next(), Some(c));
    /// assert_eq!(iter.next(), None);
    ///
    /// let mut iter = tree.children(b);
    /// assert_eq!(iter.next(), Some(b_d));
    /// assert_eq!(iter.next(), Some(b_e));
    /// assert_eq!(iter.next(), None);
    /// ```
    pub fn children(&self, parent: NodeId) -> Children<'_, T> {
        Children::new(parent, self)
    }

    /// Returns an iterator over the given node's ancestors.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let a_c = tree.append_value(a, "c");
    /// let a_d = tree.append_value(a, "d");
    /// let b = tree.append_value(r, "b");
    ///
    /// let mut iter = tree.ancestors(a_d);
    /// assert_eq!(iter.next(), Some(a));
    /// assert_eq!(iter.next(), Some(r));
    /// assert_eq!(iter.next(), None);
    /// ```
    pub fn ancestors(&self, node: NodeId) -> Ancestors<'_, T> {
        skip_first!(Ancestors::new(node, self))
    }

    /// Returns an iterator over the given node's predecessors.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let a_c = tree.append_value(a, "c");
    /// let a_d = tree.append_value(a, "d");
    /// let b = tree.append_value(r, "b");
    ///
    /// let mut iter = tree.predecessors(a_d);
    /// assert_eq!(iter.next(), Some(a_c));
    /// assert_eq!(iter.next(), Some(a));
    /// assert_eq!(iter.next(), Some(r));
    /// assert_eq!(iter.next(), None);
    /// ```
    pub fn predecessors(&self, node: NodeId) -> Predecessors<'_, T> {
        skip_first!(Predecessors::new(node, self))
    }

    /// Returns an iterator over the given node's following siblings.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let a_d = tree.append_value(a, "d");
    /// let a_e = tree.append_value(a, "e");
    /// let b = tree.append_value(r, "b");
    /// let c = tree.append_value(r, "c");
    ///
    /// let mut iter = tree.following_siblings(a);
    /// assert_eq!(iter.next(), Some(b));
    /// assert_eq!(iter.next(), Some(c));
    /// assert_eq!(iter.next(), None);
    /// ```
    pub fn following_siblings(&self, node: NodeId) -> FollowingSiblings<'_, T> {
        FollowingSiblings::new(node, self)
    }

    /// Returns an iterator over the given node's preceding siblings.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let a_d = tree.append_value(a, "d");
    /// let a_e = tree.append_value(a, "e");
    /// let b = tree.append_value(r, "b");
    /// let c = tree.append_value(r, "c");
    ///
    /// let mut iter = tree.preceding_siblings(a);
    /// assert_eq!(iter.next(), None);
    ///
    /// let mut iter = tree.preceding_siblings(c);
    /// assert_eq!(iter.next(), Some(b));
    /// assert_eq!(iter.next(), Some(a));
    /// assert_eq!(iter.next(), None);
    /// ```
    pub fn preceding_siblings(&self, node: NodeId) -> PrecedingSiblings<'_, T> {
        PrecedingSiblings::new(node, self)
    }

    /// Returns an iterator over the given node's descendants including itself.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    ///
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let a_c = tree.append_value(a, "c");
    /// let a_d = tree.append_value(a, "d");
    /// let b = tree.append_value(r, "b");
    ///
    /// let mut iter = tree.descendants(a);
    ///
    /// assert_eq!(iter.next(), Some(a));
    /// assert_eq!(iter.next(), Some(a_c));
    /// assert_eq!(iter.next(), Some(a_d));
    ///
    /// assert_eq!(iter.next(), None);
    /// ```
    pub fn descendants(&self, ancestor: NodeId) -> Descendants<'_, T> {
        Descendants::new(ancestor, self)
    }

    /// Returns an iterator over the given node's visible descendants: its
    /// children, and below them the children of each node `is_expanded`
    /// returns `true` for.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    ///
    /// let r = tree.insert_root("r");
    /// let a = tree.append_value(r, "a");
    /// let a_c = tree.append_value(a, "c");
    /// let a_d = tree.append_value(a, "d");
    /// let b = tree.append_value(r, "b");
    ///
    /// let mut iter = tree.visible(r, |_| false);
    ///
    /// assert_eq!(iter.next(), Some(a));
    /// assert_eq!(iter.next(), Some(b));
    /// assert_eq!(iter.next(), None);
    ///
    /// let mut iter = tree.visible(r, |id| id == a);
    ///
    /// assert_eq!(iter.next(), Some(a));
    /// assert_eq!(iter.next(), Some(a_c));
    /// assert_eq!(iter.next(), Some(a_d));
    /// assert_eq!(iter.next(), Some(b));
    /// assert_eq!(iter.next(), None);
    /// ```
    pub fn visible<F>(&self, ancestor: NodeId, is_expanded: F) -> Visible<'_, T, F>
    where
        F: Fn(NodeId) -> bool,
    {
        skip_first!(Visible::new(ancestor, self, is_expanded))
    }
}

impl<T> Default for Tree<T> {
    fn default() -> Self {
        Self {
            nodes: HashMap::default(),
            root: None,
        }
    }
}

const NO_SUCH_NODE: &str = "the tree has no node with this id: it was removed or is another tree's";
const ROOT_SIBLING: &str = "the root can't have siblings";

impl<T> Index<NodeId> for Tree<T> {
    type Output = Node<T>;

    /// # Panics
    ///
    /// If the tree has no node with the given id.
    fn index(&self, index: NodeId) -> &Self::Output {
        self.nodes.get(&index).expect(NO_SUCH_NODE)
    }
}

#[cfg(test)]
mod tests {
    use crate::tree::{NodeId, Tree};

    /// Returns a tree whose root has the children `a`, `b` and `c`, and the
    /// ids of the root and its children.
    fn root_with_three_children() -> (Tree<&'static str>, [NodeId; 4]) {
        let mut tree = Tree::default();

        let r = tree.insert_root("r");
        let a = tree.append_value(r, "a");
        let b = tree.append_value(r, "b");
        let c = tree.append_value(r, "c");

        (tree, [r, a, b, c])
    }

    /// Asserts that `parent`'s children are `expected`, iterating from both
    /// ends. Stops early on a sibling cycle, so a broken link fails instead
    /// of hanging.
    fn assert_children<T>(tree: &Tree<T>, parent: NodeId, expected: &[NodeId]) {
        let limit = expected.len() + 1;

        let forward = tree.children(parent).take(limit).collect::<Vec<_>>();
        assert_eq!(forward, expected, "front to back");

        let mut backward = tree.children(parent).rev().take(limit).collect::<Vec<_>>();
        backward.reverse();
        assert_eq!(backward, expected, "back to front");
    }

    #[test]
    #[should_panic(expected = "the tree has no node with this id")]
    fn indexing_with_another_trees_id_panics() {
        let mut tree = Tree::default();
        tree.insert_root("r");

        let mut other_tree = Tree::default();
        let other_r = other_tree.insert_root("r");

        let _ = &tree[other_r];
    }

    #[test]
    #[should_panic(expected = "the tree already has a root")]
    fn inserting_a_second_root_panics() {
        let mut tree = Tree::default();
        tree.insert_root("r");
        tree.insert_root("s");
    }

    #[test]
    fn reordering_siblings_keeps_both_directions_in_sync() {
        let (mut tree, [r, a, b, c]) = root_with_three_children();

        // Moving a node to where it already is.
        tree.append(r, c);
        assert_children(&tree, r, &[a, b, c]);
        tree.prepend(r, a);
        assert_children(&tree, r, &[a, b, c]);
        tree.insert_after(a, b);
        assert_children(&tree, r, &[a, b, c]);
        tree.insert_before(c, b);
        assert_children(&tree, r, &[a, b, c]);

        tree.insert_after(c, a);
        assert_children(&tree, r, &[b, c, a]);
        tree.insert_before(b, a);
        assert_children(&tree, r, &[a, b, c]);
        tree.append(r, a);
        assert_children(&tree, r, &[b, c, a]);
        tree.prepend(r, a);
        assert_children(&tree, r, &[a, b, c]);
    }

    #[test]
    fn removing_children_keeps_both_directions_in_sync() {
        let (mut tree, [r, a, b, c]) = root_with_three_children();

        tree.remove(a);
        assert_children(&tree, r, &[b, c]);
        tree.remove(c);
        assert_children(&tree, r, &[b]);
        tree.remove(b);
        assert_children(&tree, r, &[]);
        assert!(!tree[r].has_children());
    }

    #[test]
    fn removing_the_root_empties_the_tree() {
        let (mut tree, [r, a, ..]) = root_with_three_children();

        let removed = tree.remove(r).unwrap();

        assert!(tree.is_empty());
        assert_eq!(tree.root(), None);
        assert!(removed.contains(a));

        let new_r = tree.insert_root("r");
        assert_eq!(tree.root(), Some(new_r));
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "can't move a node into or next to itself")]
    fn moving_a_node_next_to_itself_panics() {
        let (mut tree, [_, a, ..]) = root_with_three_children();
        tree.insert_after(a, a);
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "can't move a node into or next to itself or its descendants")]
    fn moving_a_node_into_its_descendant_panics() {
        let (mut tree, [_, a, ..]) = root_with_three_children();
        let a_d = tree.append_value(a, "d");
        tree.append(a_d, a);
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "the root can't have siblings")]
    fn moving_a_node_next_to_the_root_panics() {
        let (mut tree, [r, a, ..]) = root_with_three_children();
        tree.insert_after(r, a);
    }

    #[test]
    fn only_child_has_no_siblings_from_either_end() {
        let mut tree = Tree::default();

        let r = tree.insert_root("r");
        let a = tree.append_value(r, "a");

        assert_eq!(tree.following_siblings(a).next_back(), None);
        assert_eq!(tree.preceding_siblings(a).next_back(), None);
    }

    #[test]
    fn children_are_yielded_once_when_iterating_from_both_ends() {
        let (tree, [r, a, b, c]) = root_with_three_children();

        let mut iter = tree.children(r);

        assert_eq!(iter.next(), Some(a));
        assert_eq!(iter.next_back(), Some(c));
        assert_eq!(iter.next(), Some(b));
        assert_eq!(iter.next_back(), None);
        assert_eq!(iter.next(), None);
    }
}
