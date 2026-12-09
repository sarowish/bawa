use std::num::NonZeroU64;

/// Identifies a node of a [`Tree`](super::Tree).
///
/// No two nodes get the same id in a process, even in different trees. An id
/// of a node that's gone, or of another tree's node, never finds a node.
#[derive(PartialEq, Eq, Hash, Debug, Clone, Copy)]
pub struct NodeId(NonZeroU64);

impl NodeId {
    pub(super) fn new() -> Self {
        Self(crate::id::next())
    }
}
