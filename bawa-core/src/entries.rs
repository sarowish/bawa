use crate::{
    entry::{self, Entry},
    game::{Profile, ProfileContents},
    id::{EntryId, ProfileId, StoredEntryId},
    tree::{
        NodeId, Tree,
        traverse::{Edge, Traverse},
    },
};
use std::path::PathBuf;

/// An entry reached by [`Entries::walk`], with its depth: 0 for top-level
/// entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct WalkItem {
    pub id: EntryId,
    pub depth: usize,
}

/// The save files and folders in a profile, borrowed from its library. In
/// each folder, the entries listed in the profile's state come first, in
/// their stored order, and the rest follow sorted by name.
///
/// Methods given an id that isn't in this profile, because the entry was
/// removed or belongs to another profile, return `None` or an empty
/// iterator.
pub struct Entries<'a> {
    /// The profile's folder.
    path: PathBuf,
    profile: ProfileId,
    /// The tree's root stands for the profile's folder. It's never handed
    /// out as an entry.
    tree: &'a Tree<Entry>,
    root: NodeId,
    active_save: Option<NodeId>,
}

impl<'a> Entries<'a> {
    /// `path` is the profile's folder.
    pub(crate) fn new(path: PathBuf, profile: &Profile, contents: &'a ProfileContents) -> Self {
        Self {
            path,
            profile: profile.id(),
            tree: &contents.entries,
            root: (contents.entries.root()).expect("a profile that was read has a root"),
            active_save: contents.active_save,
        }
    }

    fn id(&self, node: NodeId) -> EntryId {
        EntryId::new(self.profile, node)
    }

    /// Returns the node of the entry, if it's in this profile.
    fn node(&self, id: EntryId) -> Option<NodeId> {
        let node = id.node();
        (id.profile() == self.profile && node != self.root && self.tree.contains(node))
            .then_some(node)
    }

    /// Returns the entry with the given id.
    pub fn get(&self, id: EntryId) -> Option<&'a Entry> {
        Some(&self.tree.get(self.node(id)?)?.value)
    }

    /// Returns an iterator over the profile's top-level entries, in order.
    pub fn top_level(&self) -> impl DoubleEndedIterator<Item = EntryId> + use<'a> {
        let profile = self.profile;

        (self.tree.children(self.root)).map(move |node| EntryId::new(profile, node))
    }

    /// Returns an iterator over the folder's entries, in order. Empty for a
    /// save file.
    pub fn children(&self, id: EntryId) -> impl DoubleEndedIterator<Item = EntryId> + use<'a> {
        let (tree, profile) = (self.tree, self.profile);

        (self.node(id).into_iter())
            .flat_map(move |node| tree.children(node))
            .map(move |node| EntryId::new(profile, node))
    }

    /// Returns the folder containing the entry, or `None` for a top-level
    /// entry.
    pub fn parent(&self, id: EntryId) -> Option<EntryId> {
        let parent = self.tree.non_root_parent(self.node(id)?)?;
        Some(self.id(parent))
    }

    /// Returns the entry right after this one in its folder, or among the
    /// top-level entries, or `None` for the last one.
    pub fn next_sibling(&self, id: EntryId) -> Option<EntryId> {
        let next = self.tree[self.node(id)?].next_sibling()?;
        Some(self.id(next))
    }

    /// Returns the entry right before this one in its folder, or among the
    /// top-level entries, or `None` for the first one.
    pub fn previous_sibling(&self, id: EntryId) -> Option<EntryId> {
        let previous = self.tree[self.node(id)?].previous_sibling()?;
        Some(self.id(previous))
    }

    /// Returns an iterator over the folders containing the entry, from its
    /// parent up to the top-level folder. Unlike `Path::ancestors`, the entry
    /// itself isn't included.
    pub fn ancestors(&self, id: EntryId) -> impl Iterator<Item = EntryId> + use<'a> {
        let (tree, profile, root) = (self.tree, self.profile, self.root);

        (self.node(id).into_iter())
            .flat_map(move |node| tree.ancestors(node))
            .take_while(move |node| *node != root)
            .map(move |node| EntryId::new(profile, node))
    }

    /// Returns an iterator over all of the profile's entries in order,
    /// depth-first: each folder comes right before its entries.
    pub fn iter(&self) -> impl Iterator<Item = EntryId> + use<'a> {
        let (tree, profile) = (self.tree, self.profile);

        // Leaves out the root, which comes first.
        (tree.descendants(self.root).skip(1)).map(move |node| EntryId::new(profile, node))
    }

    /// Walks through the profile's entries in order, depth-first, entering a
    /// folder only if `descend` returns `true` for it. `descend` is only
    /// asked about folders.
    pub fn walk<F>(&self, descend: F) -> impl Iterator<Item = WalkItem> + use<'a, F>
    where
        F: Fn(EntryId) -> bool,
    {
        let (tree, profile, root) = (self.tree, self.profile, self.root);

        Traverse::new(root, tree)
            .visible(move |node| tree[node].is_folder() && descend(EntryId::new(profile, node)))
            // Leaves out the root's own edges, the first and the last.
            .skip(1)
            .filter(move |edge| *edge != Edge::End(root))
            .scan(0, move |depth, edge| {
                Some(match edge {
                    Edge::Start(node) => {
                        let id = EntryId::new(profile, node);
                        let item = WalkItem { id, depth: *depth };
                        *depth += 1;
                        Some(item)
                    }
                    Edge::End(_) => {
                        *depth -= 1;
                        None
                    }
                })
            })
            .flatten()
    }

    /// The save that was last loaded from this profile, if it still exists.
    pub fn active_save(&self) -> Option<EntryId> {
        self.active_save.map(|node| self.id(node))
    }

    /// Returns the entry's path, starting with the state directory's path.
    pub fn path(&self, id: EntryId) -> Option<PathBuf> {
        Some(entry::path(self.tree, self.node(id)?, &self.path))
    }

    /// Returns the entry's path relative to the profile's folder, joined with
    /// `/`. Returns `None` if a name on the way isn't valid UTF-8, since it
    /// can't be written this way.
    pub fn relative_path(&self, id: EntryId) -> Option<String> {
        entry::relative_path(self.tree, self.node(id)?)
    }

    /// Returns the entry at `path`, which is relative to the profile's folder
    /// and joined with `/`.
    pub fn entry_by_path(&self, path: &str) -> Option<EntryId> {
        entry::find_by_path(self.tree, path).map(|node| self.id(node))
    }

    /// Returns the entry whose stored id is `id`. See [`StoredEntryId`] for
    /// when entries have one.
    pub fn entry_by_stored_id(&self, id: StoredEntryId) -> Option<EntryId> {
        entry::find_by_stored_id(self.tree, id).map(|node| self.id(node))
    }
}
