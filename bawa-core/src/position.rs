//! Where entries are, and where operations put them.

use crate::{
    entry::Entry,
    id::{EntryId, ProfileId},
    tree::{NodeId, Tree},
};

/// Where entries are: at the top of a profile, or in a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Parent {
    Profile(ProfileId),
    Folder(EntryId),
}

/// Where an operation puts an entry: first or last among a profile's
/// top-level entries or a folder's entries, or right before or after
/// another entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Position {
    First(Parent),
    Last(Parent),
    Before(EntryId),
    After(EntryId),
}

impl Position {
    /// The profile the position is in.
    pub(crate) fn profile(self) -> ProfileId {
        match self {
            Self::First(parent) | Self::Last(parent) => match parent {
                Parent::Profile(profile) => profile,
                Parent::Folder(folder) => folder.profile(),
            },
            Self::Before(entry) | Self::After(entry) => entry.profile(),
        }
    }
}

/// A [`Position`] found in a profile's tree. The nodes are a folder, or the
/// root, for `First` and `Last`, and an entry for `Before` and `After`.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Place {
    First(NodeId),
    Last(NodeId),
    Before(NodeId),
    After(NodeId),
}

impl Place {
    /// The folder the place is in, or the root.
    pub fn parent(self, tree: &Tree<Entry>) -> NodeId {
        match self {
            Self::First(parent) | Self::Last(parent) => parent,
            Self::Before(sibling) | Self::After(sibling) => {
                tree[sibling].parent().expect("an entry has a parent")
            }
        }
    }

    /// The entry the place is given relative to: `x` for `Before(x)` and
    /// `After(x)`. `None` for `First` and `Last`, which are given by their
    /// folder, whatever entries they're next to.
    pub fn anchor(self) -> Option<NodeId> {
        match self {
            Self::First(_) | Self::Last(_) => None,
            Self::Before(sibling) | Self::After(sibling) => Some(sibling),
        }
    }

    /// Moves `node` to the place, and returns the place for the entry that
    /// should follow it, so entries put one after another keep their order.
    pub fn put(self, tree: &mut Tree<Entry>, node: NodeId) -> Self {
        match self {
            Self::First(parent) => {
                tree.prepend(parent, node);
                Self::After(node)
            }
            Self::Last(parent) => {
                tree.append(parent, node);
                self
            }
            Self::Before(sibling) => {
                tree.insert_before(sibling, node);
                self
            }
            Self::After(sibling) => {
                tree.insert_after(sibling, node);
                Self::After(node)
            }
        }
    }
}
