use crate::{
    error::{NotUtf8Snafu, Result, TooDeepToListSnafu},
    format::{EntryState, LISTED_DEPTH, Unknown},
    fs,
    id::StoredEntryId,
    tree::{NodeId, Tree},
};
use serde_json::{Map, Value};
use snafu::ensure;
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    iter, mem,
    path::{Path, PathBuf},
};
use uuid::Uuid;

/// A save file or a folder in a profile.
#[derive(Debug, Default)]
pub struct Entry {
    /// The name in its parent folder. Empty for a profile tree's root, which
    /// stands for the profile's folder and is never handed out as an entry.
    name: OsString,
    is_folder: bool,
    /// The id stored for the entry in the profile's state, if any. See
    /// [`StoredEntryId`].
    id: Option<Uuid>,
    /// Data other apps keep about the entry in the profile's state.
    metadata: Map<String, Value>,
    /// The fields stored for the entry in the profile's state that this crate
    /// doesn't know.
    unknown: Unknown,
}

impl Entry {
    /// Returns an entry just created, with nothing stored for it yet.
    pub(crate) fn new(name: OsString, is_folder: bool) -> Self {
        Self {
            name,
            is_folder,
            ..Self::default()
        }
    }

    pub(crate) fn set_name(&mut self, name: OsString) {
        self.name = name;
    }

    pub fn name(&self) -> &OsStr {
        &self.name
    }

    pub fn is_folder(&self) -> bool {
        self.is_folder
    }

    pub fn is_file(&self) -> bool {
        !self.is_folder
    }

    /// Returns the id stored for the entry in its profile's state. It's
    /// `None` until the state is written with the entry in it: by any library
    /// creating, renaming, moving, deleting or importing entries in the
    /// profile, or changing its active save. Entries whose path holds a name
    /// that isn't valid UTF-8, and entries more than 32 folders deep, are left
    /// out of the state, so they never get one.
    pub fn stored_id(&self) -> Option<StoredEntryId> {
        self.id.map(StoredEntryId::new)
    }

    /// Returns the data apps keep about the entry in its profile's state, by
    /// key. Change it with
    /// [`SaveLibrary::update_metadata`](crate::SaveLibrary::update_metadata).
    ///
    /// To keep apps from using the same key for different things, start keys
    /// with your app's name and a dot, like `myapp.notes`. Keys come in no
    /// particular order.
    ///
    /// The metadata is stored with the entry's [stored id](Self::stored_id),
    /// and stays with the entry as long as the id does. It's empty for an
    /// entry without one.
    pub fn metadata(&self) -> &Map<String, Value> {
        &self.metadata
    }

    /// Replaces the entry's metadata, and returns what it was.
    pub(crate) fn replace_metadata(&mut self, metadata: Map<String, Value>) -> Map<String, Value> {
        mem::replace(&mut self.metadata, metadata)
    }
}

/// Reads a profile's folder at `path`, and everything in it, into a tree
/// whose root stands for the folder.
///
/// In each folder, the entries `listed` in the profile's state come first,
/// in their stored order, followed by the rest sorted by name. Listed names
/// that aren't in the folder are left out.
///
/// An id stored for more than one entry is kept only for the first of them,
/// in depth-first order, so no two entries of the tree share an id.
///
/// Returns an error, and no tree, if a folder can't be read.
pub(crate) fn read_tree(path: &Path, listed: Vec<EntryState>) -> Result<Tree<Entry>> {
    let mut tree = empty_tree();
    let root = tree.root().expect("the tree has a root");
    read_children(&mut tree, root, path, listed, &mut HashSet::new())?;

    Ok(tree)
}

/// Returns the tree of a profile with no entries: only its root, which stands
/// for the profile's folder.
pub(crate) fn empty_tree() -> Tree<Entry> {
    let mut tree = Tree::default();
    tree.insert_root(Entry {
        is_folder: true,
        ..Entry::default()
    });

    tree
}

/// Reads the folder at `path` into `tree` as `parent`'s children, then their
/// children. `ids` holds the ids given to entries so far.
fn read_children(
    tree: &mut Tree<Entry>,
    parent: NodeId,
    path: &Path,
    listed: Vec<EntryState>,
    ids: &mut HashSet<Uuid>,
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
            ordered.push((item, Some(state)));
        }
    }

    let mut unlisted = unlisted.into_values().collect::<Vec<_>>();
    fs::sort_by_name(&mut unlisted, |item| &item.name);
    ordered.extend(unlisted.into_iter().map(|item| (item, None)));

    for (item, state) in ordered {
        let mut entry = Entry {
            name: item.name.clone(),
            is_folder: item.is_folder,
            ..Entry::default()
        };
        let mut children = Vec::new();

        if let Some(state) = state {
            entry.id = state.id.filter(|id| ids.insert(*id));
            entry.metadata = state.metadata;
            entry.unknown = state.unknown;
            children = state.entries.unwrap_or_default();
        }

        let node = tree.append_value(parent, entry);

        if item.is_folder {
            read_children(tree, node, &path.join(&item.name), children, ids)?;
        }
    }

    Ok(())
}

/// Updates `tree`, a profile's entries as read before, to match `fresh`, the
/// same profile read again, and keeps the node ids of the entries that are
/// still there.
///
/// An entry of `fresh` is the same as an entry of `tree`, if both are of the
/// same kind, and:
/// 1. both have the same stored id, wherever they are in the profile, so an
///    entry renamed or moved by a process that kept its id keeps its node;
/// 2. or else, both have the same name and their parents are the same,
///    unless both have stored ids that differ.
///
/// Entries of `tree` that are the same as a fresh one take its name, id and
/// place. The other entries of `tree` are removed, with their descendants,
/// and the other fresh ones are added.
pub(crate) fn merge(tree: &mut Tree<Entry>, mut fresh: Tree<Entry>) {
    let root = tree.root().expect("a profile's tree has a root");
    let fresh_root = fresh.root().expect("a profile's tree has a root");

    // Depth-first, so each entry comes after its parent.
    let old = tree.iter_ids().skip(1).collect::<Vec<_>>();
    let new = fresh.iter_ids().skip(1).collect::<Vec<_>>();

    // Each fresh node's counterpart in `tree`.
    let mut same = HashMap::from([(fresh_root, root)]);
    let mut taken = HashSet::from([root]);

    let by_id = (old.iter())
        .filter_map(|&node| Some((tree[node].id?, node)))
        .collect::<HashMap<_, _>>();

    // Ids are matched first, so an entry renamed by another process isn't
    // taken by a new entry with its old name.
    for &node in &new {
        let entry = &fresh[node];

        if let Some(&old) = entry.id.and_then(|id| by_id.get(&id))
            && tree[old].is_folder == entry.is_folder
        {
            same.insert(node, old);
            taken.insert(old);
        }
    }

    for &node in &new {
        if same.contains_key(&node) {
            continue;
        }

        let entry = &fresh[node];
        let parent = entry.parent().expect("only the root has no parent");
        let Some(&old_parent) = same.get(&parent) else {
            continue;
        };

        let old = tree.children(old_parent).find(|old| {
            let old_entry = &tree[*old];
            !taken.contains(old)
                && old_entry.name == entry.name
                && old_entry.is_folder == entry.is_folder
                && !matches!((old_entry.id, entry.id), (Some(a), Some(b)) if a != b)
        });

        if let Some(old) = old {
            same.insert(node, old);
            taken.insert(old);
        }
    }

    // Each entry is appended to its parent in the fresh order, so the entries
    // left before them in each folder are the ones to remove. Parents come
    // before their children, so an entry's new parent is already in its final
    // place when the entry is moved into it, and can't be inside the entry.
    for node in new {
        let parent = same[&fresh[node].parent().expect("only the root has no parent")];
        let entry = mem::take(fresh.get_mut(node).expect("the node is in the fresh tree"));

        let kept = match same.get(&node) {
            Some(&old) => {
                *tree.get_mut(old).expect("the node is in the tree") = entry;
                tree.append(parent, old);
                old
            }
            None => tree.append_value(parent, entry),
        };

        same.insert(node, kept);
    }

    // The entries kept were moved out of the folders removed here, so this
    // only removes entries that are gone. A removed folder takes its
    // descendants along, so they may be gone already.
    for node in old {
        if !taken.contains(&node) {
            tree.remove(node);
        }
    }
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

/// Returns the entry whose stored id is `id`, if any.
pub(crate) fn find_by_stored_id(tree: &Tree<Entry>, id: StoredEntryId) -> Option<NodeId> {
    let root = tree.root()?;
    (tree.descendants(root)).find(|node| tree[*node].stored_id() == Some(id))
}

/// Returns the names of the entry `node`'s ancestors below the root, then its
/// own, from the top down. None for the root.
fn names(tree: &Tree<Entry>, node: NodeId) -> Vec<&OsStr> {
    let mut names = iter::once(node)
        .chain(tree.ancestors(node))
        .map(|node| &tree[node])
        // Only the root has no parent, and it isn't part of the path.
        .filter(|entry| entry.parent().is_some())
        .map(|entry| entry.name.as_os_str())
        .collect::<Vec<_>>();
    names.reverse();

    names
}

/// Returns the first name on the path of the entry `node` that isn't valid
/// UTF-8, from the top down, if any.
pub(crate) fn non_utf8_name(tree: &Tree<Entry>, node: NodeId) -> Option<OsString> {
    (names(tree, node).into_iter())
        .find(|name| name.to_str().is_none())
        .map(OsStr::to_owned)
}

/// Fails unless the entry `node` is listed when the profile's state is
/// written, which what's stored for it needs. `profile` is the profile's
/// folder.
pub(crate) fn ensure_listable(tree: &Tree<Entry>, node: NodeId, profile: &Path) -> Result<()> {
    if let Some(name) = non_utf8_name(tree, node) {
        return NotUtf8Snafu { name }.fail();
    }

    let parent = tree[node].parent().expect("an entry has a parent");
    ensure_listable_in(tree, parent, profile)
}

/// Fails unless an entry with a valid UTF-8 name in the folder `parent`, or
/// at the top level for the root, is listed when the profile's state is
/// written. `profile` is the profile's folder.
pub(crate) fn ensure_listable_in(tree: &Tree<Entry>, parent: NodeId, profile: &Path) -> Result<()> {
    if let Some(name) = non_utf8_name(tree, parent) {
        return NotUtf8Snafu { name }.fail();
    }

    // The folder is as many folders deep as it has ancestors, the root
    // included, and its entries one more.
    ensure!(
        tree.ancestors(parent).count() < LISTED_DEPTH,
        TooDeepToListSnafu {
            folder: path(tree, parent, profile)
        }
    );

    Ok(())
}

/// Returns the path of the entry `node`, or of the profile's folder for the
/// root. `profile` is the profile's folder.
pub(crate) fn path(tree: &Tree<Entry>, node: NodeId, profile: &Path) -> PathBuf {
    let mut path = profile.to_owned();
    path.extend(names(tree, node));

    path
}

/// Returns the path of the entry `node`, relative to the profile's folder and
/// joined with `/`. Returns `None` if a name on the way isn't valid UTF-8,
/// since it can't be written this way.
pub(crate) fn relative_path(tree: &Tree<Entry>, node: NodeId) -> Option<String> {
    let names = (names(tree, node).into_iter())
        .map(OsStr::to_str)
        .collect::<Option<Vec<_>>>()?;

    Some(names.join("/"))
}

/// Returns how the profile's state lists its entries: the top-level ones,
/// each folder followed by its entries.
///
/// Entries the state has no id for are listed with a new one. The new ids
/// are returned too, with the nodes they were given to, so they can be kept
/// for the entries with [`keep_ids`] once the state is stored.
///
/// Entries whose names aren't valid UTF-8 can't be listed, and neither can
/// entries deeper than [`LISTED_DEPTH`]: they're left out, with their
/// descendants, and come after the listed ones when the profile is read
/// again.
pub(crate) fn to_states(tree: &Tree<Entry>) -> (Vec<EntryState>, Vec<(NodeId, Uuid)>) {
    let root = tree.root().expect("a profile's tree has a root");
    let mut new_ids = Vec::new();
    let states = states_below(tree, root, 1, &mut new_ids);

    (states, new_ids)
}

/// Returns how the profile's state lists the children of `parent`, which are
/// `depth` folders deep, then their children. Adds the ids it gives to
/// entries that had none to `new_ids`.
fn states_below(
    tree: &Tree<Entry>,
    parent: NodeId,
    depth: usize,
    new_ids: &mut Vec<(NodeId, Uuid)>,
) -> Vec<EntryState> {
    let mut states = Vec::new();

    for node in tree.children(parent) {
        let entry = &tree[node];
        let Some(name) = entry.name.to_str().map(str::to_owned) else {
            continue;
        };

        let id = entry.id.unwrap_or_else(|| {
            let id = Uuid::now_v7();
            new_ids.push((node, id));
            id
        });

        let entries = (entry.is_folder && depth < LISTED_DEPTH)
            .then(|| states_below(tree, node, depth + 1, new_ids))
            .filter(|entries| !entries.is_empty());

        states.push(EntryState {
            name,
            id: Some(id),
            metadata: entry.metadata.clone(),
            entries,
            unknown: entry.unknown.clone(),
        });
    }

    states
}

/// Keeps the ids [`to_states`] gave to entries of `tree` that had none. Call
/// it only once the state listing them is stored: other processes can't know
/// an id that wasn't, and give the entry another one.
pub(crate) fn keep_ids(tree: &mut Tree<Entry>, new_ids: Vec<(NodeId, Uuid)>) {
    for (node, id) in new_ids {
        tree.get_mut(node).expect("the node is in the tree").id = Some(id);
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, read_tree};
    use crate::{
        format::EntryState,
        tree::{NodeId, Tree},
    };
    use serde_json::json;
    use std::{fs, path::Path};
    use tempfile::TempDir;
    use uuid::Uuid;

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

    /// Creates empty files at `paths`, relative to `dir`, with their parent
    /// folders.
    fn files(dir: &Path, paths: &[&str]) {
        for path in paths {
            let file = dir.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "").unwrap();
        }
    }

    #[test]
    fn listed_entries_come_first_and_unlisted_ones_follow_sorted() {
        let dir = TempDir::new().unwrap();
        let path = dir.path();
        files(path, &["e", "b", "A", "c", "D", ".hidden", "f/x", "f/y"]);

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

    #[test]
    fn an_id_stored_twice_is_kept_for_the_first_entry_depth_first() {
        let dir = TempDir::new().unwrap();
        let path = dir.path();
        files(path, &["f/x", "b", "c", "g/y"]);

        let [u, v] = [1, 2].map(Uuid::from_u128);
        let tree = read_tree(
            path,
            listed(json!([
                { "name": "f", "entries": [{ "name": "x", "id": u }] },
                { "name": "b", "id": u },
                { "name": "c", "id": v },
                { "name": "g", "entries": [{ "name": "y", "id": v }] },
            ])),
        )
        .unwrap();

        let root = tree.root().unwrap();
        let id = |parent, name| tree[child(&tree, parent, name)].id;
        let [f, g] = ["f", "g"].map(|name| child(&tree, root, name));

        assert_eq!(id(f, "x"), Some(u));
        assert_eq!(id(root, "b"), None);
        assert_eq!(id(root, "c"), Some(v));
        assert_eq!(id(g, "y"), None);
    }
}
