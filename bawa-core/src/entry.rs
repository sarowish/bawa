use crate::{
    error::Result,
    format::EntryState,
    fs,
    tree::{NodeId, Tree},
};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    path::Path,
};

/// A save file or a folder in a profile.
#[derive(Debug)]
pub struct Entry {
    /// The name in its parent folder. Empty for a profile tree's root, which
    /// stands for the profile's folder and is never handed out as an entry.
    name: OsString,
    is_folder: bool,
}

impl Entry {
    pub fn name(&self) -> &OsStr {
        &self.name
    }

    pub fn is_folder(&self) -> bool {
        self.is_folder
    }

    pub fn is_file(&self) -> bool {
        !self.is_folder
    }
}

/// Reads a profile's folder at `path`, and everything in it, into a tree
/// whose root stands for the folder.
///
/// In each folder, the entries `listed` in the profile's state come first,
/// in their stored order, followed by the rest sorted by name. Listed names
/// that aren't in the folder are left out.
///
/// Returns an error, and no tree, if a folder can't be read.
pub(crate) fn read_tree(path: &Path, listed: Vec<EntryState>) -> Result<Tree<Entry>> {
    let mut tree = Tree::default();
    let root = tree.insert_root(Entry {
        name: OsString::new(),
        is_folder: true,
    });
    read_children(&mut tree, root, path, listed)?;

    Ok(tree)
}

/// Reads the folder at `path` into `tree` as `parent`'s children, then their
/// children.
fn read_children(
    tree: &mut Tree<Entry>,
    parent: NodeId,
    path: &Path,
    listed: Vec<EntryState>,
) -> Result<()> {
    let items = fs::read_folder(path)?;

    // Matching listed names against the folder's items, and taking each out
    // once matched, skips names listed twice and names that can't be in the
    // folder, like ones with a path separator.
    let mut unlisted = (items.iter())
        .map(|item| (item.name.as_os_str(), item))
        .collect::<HashMap<_, _>>();
    let mut ordered = Vec::with_capacity(items.len());

    for state in listed {
        if let Some(item) = unlisted.remove(OsStr::new(&state.name)) {
            ordered.push((item, state.entries.unwrap_or_default()));
        }
    }

    let mut unlisted = unlisted.into_values().collect::<Vec<_>>();
    fs::sort_by_name(&mut unlisted, |item| &item.name);
    ordered.extend(unlisted.into_iter().map(|item| (item, Vec::new())));

    for (item, children) in ordered {
        let entry = Entry {
            name: item.name.clone(),
            is_folder: item.is_folder,
        };
        let id = tree.append_value(parent, entry);

        if item.is_folder {
            read_children(tree, id, &path.join(&item.name), children)?;
        }
    }

    Ok(())
}

/// Returns the entry at `path`, which is relative to the profile's folder and
/// joined with `/`. Returns `None` if there's no such entry or the path is
/// empty.
pub(crate) fn find_by_path(tree: &Tree<Entry>, path: &str) -> Option<NodeId> {
    let mut id = tree.root()?;

    // An empty path or component never matches: only the root has an empty
    // name.
    for name in path.split('/') {
        id = tree.children(id).find(|child| tree[*child].name == *name)?;
    }

    Some(id)
}

#[cfg(test)]
mod tests {
    use super::{Entry, read_tree};
    use crate::{
        format::EntryState,
        tree::{NodeId, Tree},
    };
    use serde_json::json;
    use std::fs;
    use tempfile::TempDir;

    fn listed(value: serde_json::Value) -> Vec<EntryState> {
        serde_json::from_value(value).unwrap()
    }

    fn child_names(tree: &Tree<Entry>, parent: NodeId) -> Vec<&str> {
        (tree.children(parent))
            .map(|id| tree[id].name.to_str().unwrap())
            .collect()
    }

    fn child(tree: &Tree<Entry>, parent: NodeId, name: &str) -> NodeId {
        (tree.children(parent))
            .find(|id| tree[*id].name == name)
            .unwrap()
    }

    #[test]
    fn listed_entries_come_first_and_unlisted_ones_follow_sorted() {
        let dir = TempDir::new().unwrap();
        let path = dir.path();

        for name in ["e", "b", "A", "c", "D", ".hidden", "f/x", "f/y"] {
            let file = path.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "").unwrap();
        }

        let tree = read_tree(
            path,
            listed(json!([
                { "name": "c" },
                { "name": "gone" },
                { "name": "f", "entries": [{ "name": "y" }] },
                { "name": "c" },
                { "name": "f/x" },
            ])),
        )
        .unwrap();

        let root = tree.root().unwrap();
        assert_eq!(child_names(&tree, root), ["c", "f", "A", "b", "D", "e"]);
        assert_eq!(child_names(&tree, child(&tree, root, "f")), ["y", "x"]);
    }
}
