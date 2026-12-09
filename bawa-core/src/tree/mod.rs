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
    /// let id = tree.add_value(2);
    ///
    /// let mut other_tree = Tree::default();
    /// let other_id = other_tree.add_value(2);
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
    /// let id = tree.add_value(2);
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
    /// let r = tree.add_value("r");
    ///
    /// tree.clear();
    /// assert!(tree.is_empty());
    ///
    /// let new_r = tree.add_value("r");
    /// assert!(!tree.contains(r));
    /// assert_eq!(tree.root(), Some(new_r));
    /// ```
    pub fn clear(&mut self) {
        self.nodes.clear();
        self.root = None;
    }

    /// Creates a node with the given value and adds it to the tree. Returns the [`NodeId`] assigned
    /// to it. The first node added to an empty tree becomes its root.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.add_value(1);
    /// let a = tree.add_value(2);
    ///
    /// assert_eq!(*tree[a], 2);
    /// assert_eq!(tree.root(), Some(r));
    /// ```
    pub fn add_value(&mut self, value: T) -> NodeId {
        let id = NodeId::new();
        self.nodes.insert(id, Node::new(value));
        self.root.get_or_insert(id);
        id
    }

    /// Returns the id of the node's parent, unless the parent is the root or
    /// there's no such node.
    pub fn non_root_parent(&self, id: NodeId) -> Option<NodeId> {
        self.get(id)?
            .parent
            .filter(|parent| Some(*parent) != self.root)
    }

    /// Sets [new](NodeId) as [parent](NodeId)'s last child.
    ///
    /// # Examples
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    /// tree.append(r, a);
    /// tree.append(r, b);
    /// let mut iter = tree.children(r);
    /// assert_eq!(iter.next(), Some(a));
    /// assert_eq!(iter.next(), Some(b));
    /// assert_eq!(iter.next(), None);
    /// ```
    pub fn append(&mut self, parent: NodeId, new: NodeId) {
        self.on_insert(new, Some(parent), self[parent].last_child, None);
    }

    /// Sets [new](NodeId) as [parent](NodeId)'s first child.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    ///
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    ///
    /// tree.prepend(r, a);
    /// tree.prepend(r, b);
    ///
    /// let mut iter = tree.children(r);
    ///
    /// assert_eq!(iter.next(), Some(b));
    /// assert_eq!(iter.next(), Some(a));
    ///
    /// assert_eq!(iter.next(), None);
    /// ```
    pub fn prepend(&mut self, parent: NodeId, new: NodeId) {
        self.on_insert(new, Some(parent), None, self[parent].first_child);
    }

    /// Inserts [new](NodeId) after [sibling](NodeId).
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    /// let c = tree.add_value("c");
    /// tree.append(r, a);
    /// tree.append(r, b);
    /// tree.insert_after(a, c);
    ///
    /// let mut iter = tree.children(r);
    /// assert_eq!(iter.next(), Some(a));
    /// assert_eq!(iter.next(), Some(c));
    /// assert_eq!(iter.next(), Some(b));
    /// assert_eq!(iter.next(), None);
    /// ```
    pub fn insert_after(&mut self, sibling: NodeId, new: NodeId) {
        let (parent, next) = {
            let sibling = &self[sibling];
            (sibling.parent, sibling.next_sibling)
        };

        self.on_insert(new, parent, Some(sibling), next);
    }

    /// Inserts [new](NodeId) before [sibling](NodeId).
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    /// let c = tree.add_value("c");
    /// tree.append(r, a);
    /// tree.append(r, b);
    /// tree.insert_before(a, c);
    ///
    /// let mut iter = tree.children(r);
    /// assert_eq!(iter.next(), Some(c));
    /// assert_eq!(iter.next(), Some(a));
    /// assert_eq!(iter.next(), Some(b));
    /// assert_eq!(iter.next(), None);
    /// ```
    pub fn insert_before(&mut self, sibling: NodeId, new: NodeId) {
        let (parent, prev) = {
            let sibling = &self[sibling];
            (sibling.parent, sibling.previous_sibling)
        };

        self.on_insert(new, parent, prev, Some(sibling));
    }

    /// Detaches a node from its parent and siblings.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    /// let c = tree.add_value("c");
    /// tree.append(r, a);
    /// tree.append(r, b);
    /// tree.append(r, c);
    /// tree.detach(b);
    ///
    /// assert!(tree[b].parent().is_none());
    /// assert!(tree[b].next_sibling().is_none());
    /// assert!(tree[b].previous_sibling().is_none());
    /// ```
    pub fn detach(&mut self, id: NodeId) {
        let node = self.node_mut(id);
        let parent = node.parent.take();
        let prev = node.previous_sibling.take();
        let next = node.next_sibling.take();

        self.update_neighbours(parent, prev, next);
    }

    /// Detaches [entry](NodeId) and reattaches it relative to
    /// [relative](NodeId) using the `f` method.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    ///
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    /// let a_c = tree.add_value("c");
    ///
    /// tree.append(r, a);
    /// tree.append(a, a_c);
    /// tree.append(r, b);
    ///
    /// tree.move_entry(Tree::prepend, b, a);
    ///
    /// assert!(tree[b].previous_sibling().is_none());
    /// assert_eq!(tree[b].first_child(), Some(a));
    ///
    /// ```
    pub fn move_entry(
        &mut self,
        f: fn(&mut Self, NodeId, NodeId),
        relative: NodeId,
        entry: NodeId,
    ) {
        self.detach(entry);
        f(self, relative, entry);
    }

    /// Returns `true` if the node is not connected to the root node.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    /// tree.append(r, a);
    ///
    /// assert!(!tree.detached_from_root(a));
    /// assert!(tree.detached_from_root(b));
    /// ```
    pub fn detached_from_root(&self, id: NodeId) -> bool {
        Ancestors::new(id, self)
            .last()
            .is_some_and(|id| Some(id) != self.root)
    }

    /// Returns an iterator over the ids of the nodes attached to the root, starting with the root
    /// and going depth-first.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa_core::tree::Tree;
    /// let mut tree = Tree::default();
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    /// let c = tree.add_value("c");
    /// let a_d = tree.add_value("d");
    /// let a_e = tree.add_value("e");
    /// let b_f = tree.add_value("f");
    /// let a_d_g = tree.add_value("g");
    /// tree.append(r, a);
    /// tree.append(a, a_d);
    /// tree.append(a_d, a_d_g);
    /// tree.append(a, a_e);
    /// tree.append(r, b);
    /// tree.append(b, b_f);
    /// tree.append(r, c);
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
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    /// let c = tree.add_value("c");
    /// let b_d = tree.add_value("d");
    /// let b_e = tree.add_value("e");
    /// tree.append(r, a);
    /// tree.append(r, b);
    /// tree.append(b, b_d);
    /// tree.append(b, b_e);
    /// tree.append(r, c);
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
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    /// let a_c = tree.add_value("c");
    /// let a_d = tree.add_value("d");
    /// tree.append(r, a);
    /// tree.append(a, a_c);
    /// tree.append(a, a_d);
    /// tree.append(r, b);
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
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    /// let a_c = tree.add_value("c");
    /// let a_d = tree.add_value("d");
    /// tree.append(r, a);
    /// tree.append(a, a_c);
    /// tree.append(a, a_d);
    /// tree.append(r, b);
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
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    /// let c = tree.add_value("c");
    /// let a_d = tree.add_value("d");
    /// let a_e = tree.add_value("e");
    /// tree.append(r, a);
    /// tree.append(a, a_d);
    /// tree.append(a, a_e);
    /// tree.append(r, b);
    /// tree.append(r, c);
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
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    /// let c = tree.add_value("c");
    /// let a_d = tree.add_value("d");
    /// let a_e = tree.add_value("e");
    /// tree.append(r, a);
    /// tree.append(a, a_d);
    /// tree.append(a, a_e);
    /// tree.append(r, b);
    /// tree.append(r, c);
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
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    /// let a_c = tree.add_value("c");
    /// let a_d = tree.add_value("d");
    ///
    /// tree.append(r, a);
    /// tree.append(a, a_c);
    /// tree.append(a, a_d);
    /// tree.append(r, b);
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
    /// let r = tree.add_value("r");
    /// let a = tree.add_value("a");
    /// let b = tree.add_value("b");
    /// let a_c = tree.add_value("c");
    /// let a_d = tree.add_value("d");
    ///
    /// tree.append(r, a);
    /// tree.append(a, a_c);
    /// tree.append(a, a_d);
    /// tree.append(r, b);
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
    use crate::tree::Tree;

    #[test]
    #[should_panic(expected = "the tree has no node with this id")]
    fn indexing_with_another_trees_id_panics() {
        let mut tree = Tree::default();
        tree.add_value("r");

        let mut other_tree = Tree::default();
        let other_r = other_tree.add_value("r");

        let _ = &tree[other_r];
    }

    #[test]
    fn swap_nodes() {
        let mut tree = Tree::default();

        let r = tree.add_value("r");
        let a = tree.add_value("a");
        let b = tree.add_value("b");
        let c = tree.add_value("c");

        tree.append(r, a);
        tree.append(r, b);
        tree.append(r, c);

        tree.move_entry(Tree::insert_after, c, a);

        let mut iter = tree.children(r);

        assert_eq!(iter.next(), Some(b));
        assert_eq!(iter.next(), Some(c));
        assert_eq!(iter.next(), Some(a));

        assert_eq!(iter.next(), None);
    }

    #[test]
    fn only_child_has_no_siblings_from_either_end() {
        let mut tree = Tree::default();

        let r = tree.add_value("r");
        let a = tree.add_value("a");

        tree.append(r, a);

        assert_eq!(tree.following_siblings(a).next_back(), None);
        assert_eq!(tree.preceding_siblings(a).next_back(), None);
    }

    #[test]
    fn children_are_yielded_once_when_iterating_from_both_ends() {
        let mut tree = Tree::default();

        let r = tree.add_value("r");
        let a = tree.add_value("a");
        let b = tree.add_value("b");
        let c = tree.add_value("c");

        tree.append(r, a);
        tree.append(r, b);
        tree.append(r, c);

        let mut iter = tree.children(r);

        assert_eq!(iter.next(), Some(a));
        assert_eq!(iter.next_back(), Some(c));
        assert_eq!(iter.next(), Some(b));
        assert_eq!(iter.next_back(), None);
        assert_eq!(iter.next(), None);
    }
}
