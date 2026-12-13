//! Updating state files for what another program renamed or moved, so it
//! keeps its id and stays active.
//!
//! Each patch first checks that the rename it's for is still what the disk
//! and the state files show: the old path is gone and the new one is there,
//! and the state file still names the old path. So a patch applied twice, by
//! two watching processes or for a rename the library made itself, changes
//! nothing the second time. A state file that can't be read, or has a newer
//! major version, is left alone, as with every write.

use crate::{
    error::Result,
    format::{self, EntryState, GameState, ProfileState, ReadState, RootState, STATE_FILE},
};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
};

/// Returns `true` if what was at `from` is gone and something is at `to`, as
/// after a rename from `from` to `to`.
///
/// Each path counts as there only if the folder it's in has an item with its
/// exact name. Looking it up instead would find `save` after a rename to
/// `Save` on systems that ignore case, so the rename would look undone.
pub(crate) fn disk_shows_rename(from: &Path, to: &Path) -> bool {
    let gone = match exists_with_exact_name(from) {
        Ok(exists) => !exists,
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    };

    gone && exists_with_exact_name(to).unwrap_or(false)
}

/// Returns `true` if the folder `path` is in has an item with `path`'s exact
/// name, not only one whose name differs in case. Fails if the folder can't
/// be read.
fn exists_with_exact_name(path: &Path) -> io::Result<bool> {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return Ok(false);
    };

    for item in std::fs::read_dir(folder)? {
        if item?.file_name() == name {
            return Ok(true);
        }
    }

    Ok(false)
}

/// Updates the active game stored in the state directory at `root`, if it's
/// `from`, to `to`. See [`rename_active`].
pub(crate) fn rename_active_game(root: &Path, from: &OsStr, to: Option<&OsStr>) -> Result<()> {
    patch_state(&root.join(STATE_FILE), |state: &mut RootState| {
        rename_active(&mut state.active_game, from, to)
    })
}

/// Updates the active profile stored in the game's folder at `game`, if
/// it's `from`, to `to`. See [`rename_active`].
pub(crate) fn rename_active_profile(game: &Path, from: &OsStr, to: Option<&OsStr>) -> Result<()> {
    patch_state(&game.join(STATE_FILE), |state: &mut GameState| {
        rename_active(&mut state.active_profile, from, to)
    })
}

/// Replaces the name stored in `active`, if it's `from`, with `to`. Stores
/// no name if `to` is `None`, or isn't valid UTF-8, since it can't be stored.
/// Returns `true` if `active` changed.
fn rename_active(active: &mut Option<String>, from: &OsStr, to: Option<&OsStr>) -> bool {
    if active.as_deref().map(OsStr::new) != Some(from) {
        return false;
    }

    *active = to.and_then(OsStr::to_str).map(str::to_owned);
    true
}

/// Reads the state file at `file`, and writes it again if `patch` changes it.
/// A missing file names nothing, so there's nothing to patch.
fn patch_state<T: Serialize + DeserializeOwned>(
    file: &Path,
    patch: impl FnOnce(&mut T) -> bool,
) -> Result<()> {
    let Ok(ReadState::Known(mut state)) = format::read::<T>(file) else {
        return Ok(());
    };

    if patch(&mut state) {
        format::write(file, &state)?;
    }

    Ok(())
}

/// Updates the state files of the profiles for an entry renamed or moved
/// from `from` to `to`, so they list it at its new path, in the state
/// directory at `root`. Each path is given by its names: the game's, the
/// profile's, then those on the entry's path in the profile.
///
/// The entry keeps what its profile's state stores for it, like its id, and
/// the entries listed inside it. Renamed in its folder, it keeps its place.
/// Moved to another folder, it goes after the entries listed there; folders
/// on the way that aren't listed yet are listed after the others, without
/// an id. Like every listing, the new one stops at
/// [`LISTED_DEPTH`](format::LISTED_DEPTH), so what the entry brings below
/// that is no longer listed. If the profile's active save is the entry or is inside it, it
/// follows the entry, or, if the entry moved to another profile, no save of
/// its old profile is active anymore.
///
/// An entry moved to another profile is written to the new profile's state
/// first, which is created if there's none. If writing the old profile's
/// state then fails, the entry stays listed in both, keeping its id rather
/// than losing it, and patching again for the same move only writes the old
/// profile's state.
///
/// Does nothing if the old path is still there or the new one isn't, if the
/// old path isn't listed or the new one already is, if the entry has listed
/// entries but the new path isn't a folder, if a state file has a problem,
/// or if a name on either path in its profile isn't valid UTF-8, since it
/// can't be listed.
pub(crate) fn relist_entry(root: &Path, from: &[OsString], to: &[OsString]) -> Result<()> {
    let (Some(old), Some(new)) = (EntryPath::new(root, from), EntryPath::new(root, to)) else {
        return Ok(());
    };
    if !disk_shows_rename(&old.path(), &new.path()) {
        return Ok(());
    }
    let Ok(ReadState::Known(mut old_state)) = format::read::<ProfileState>(&old.state_file())
    else {
        return Ok(());
    };

    if old.profile_folder == new.profile_folder {
        if !can_relist(&old_state.entries, &old_state.entries, &old, &new) {
            return Ok(());
        }

        relist_in_profile(&mut old_state, &old, &new);
        format::limit_depth(&mut old_state.entries);
        return format::write(&old.state_file(), &old_state);
    }

    let mut new_state = match format::read::<ProfileState>(&new.state_file()) {
        Ok(ReadState::Missing) => ProfileState::default(),
        Ok(ReadState::Known(state)) => state,
        _ => return Ok(()),
    };

    if is_half_relisted(&old_state.entries, &new_state.entries, &old, &new) {
        remove_listed(&mut old_state.entries, &old.names);
        rename_active_save(&mut old_state.active_save, &old, None);
        return format::write(&old.state_file(), &old_state);
    }

    if !can_relist(&old_state.entries, &new_state.entries, &old, &new) {
        return Ok(());
    }

    relist_across_profiles(&mut old_state, &mut new_state, &old, &new);
    format::limit_depth(&mut new_state.entries);
    format::write(&new.state_file(), &new_state)?;
    format::write(&old.state_file(), &old_state)
}

/// Where an entry is in the state directory, for [`relist_entry`].
struct EntryPath<'a> {
    /// The folder of the entry's profile.
    profile_folder: PathBuf,
    /// The names on the entry's path in its profile, from the top down. Never
    /// empty.
    names: Vec<&'a str>,
}

impl<'a> EntryPath<'a> {
    /// Returns the path given by `names` in the state directory at `root`:
    /// the names of a game, of one of its profiles, then of the entries on
    /// the way to the entry. Returns `None` if there's no entry name, or if
    /// one of the entries' names isn't valid UTF-8.
    fn new(root: &Path, names: &'a [OsString]) -> Option<Self> {
        let (profile, names) = names.split_at_checked(2)?;
        let [game, profile] = profile else {
            return None;
        };
        let names = (names.iter())
            .map(|name| name.to_str())
            .collect::<Option<Vec<_>>>()?;

        (!names.is_empty()).then(|| Self {
            profile_folder: root.join(game).join(profile),
            names,
        })
    }

    fn path(&self) -> PathBuf {
        let mut path = self.profile_folder.clone();
        path.extend(&self.names);
        path
    }

    /// The state file of the entry's profile.
    fn state_file(&self) -> PathBuf {
        self.profile_folder.join(STATE_FILE)
    }

    /// The names on the path of the folder the entry is in, in its profile.
    fn folder(&self) -> &[&'a str] {
        &self.names[..self.names.len() - 1]
    }

    fn name(&self) -> &'a str {
        self.names[self.names.len() - 1]
    }

    /// The entry's path in its profile, joined with `/` as state files store
    /// it.
    fn relative(&self) -> String {
        self.names.join("/")
    }
}

/// Returns `true` if the entry can be relisted from `old`, in `old_entries`,
/// to `new`, in `new_entries`: it's listed at `old`, nothing
/// is listed at `new`, and `new` is a folder if the entry has entries
/// listed.
fn can_relist(
    old_entries: &Option<Vec<EntryState>>,
    new_entries: &Option<Vec<EntryState>>,
    old: &EntryPath,
    new: &EntryPath,
) -> bool {
    let Some(entry) = find_listed(old_entries, &old.names) else {
        return false;
    };
    let has_entries = (entry.entries.as_ref()).is_some_and(|entries| !entries.is_empty());

    find_listed(new_entries, &new.names).is_none() && (!has_entries || new.path().is_dir())
}

/// Returns `true` if both `old_entries` and `new_entries` list the entry,
/// with the same id: the new profile's state was written to list it at
/// `new`, but the old profile's wasn't written to remove it.
fn is_half_relisted(
    old_entries: &Option<Vec<EntryState>>,
    new_entries: &Option<Vec<EntryState>>,
    old: &EntryPath,
    new: &EntryPath,
) -> bool {
    let id = |entries, path: &EntryPath| find_listed(entries, &path.names)?.id;
    id(old_entries, old).is_some_and(|old_id| id(new_entries, new) == Some(old_id))
}

/// Lists the entry at `new` instead of `old` in the profile's `state`, for a
/// rename or move in the same profile. [`can_relist`] must have said it can.
fn relist_in_profile(state: &mut ProfileState, old: &EntryPath, new: &EntryPath) {
    if old.folder() == new.folder() {
        let entry = find_listed_mut(&mut state.entries, &old.names).expect("the entry is listed");
        entry.name = new.name().to_owned();
    } else {
        let mut entry = remove_listed(&mut state.entries, &old.names).expect("the entry is listed");
        entry.name = new.name().to_owned();
        listed_folder_or_add(&mut state.entries, new.folder()).push(entry);
    }

    rename_active_save(&mut state.active_save, old, Some(new));
}

/// Removes the entry listed at `old` from `old_state` and lists it at `new`
/// in `new_state`, another profile's. [`can_relist`] must have said it can.
fn relist_across_profiles(
    old_state: &mut ProfileState,
    new_state: &mut ProfileState,
    old: &EntryPath,
    new: &EntryPath,
) {
    let mut entry = remove_listed(&mut old_state.entries, &old.names).expect("the entry is listed");
    entry.name = new.name().to_owned();
    listed_folder_or_add(&mut new_state.entries, new.folder()).push(entry);

    rename_active_save(&mut old_state.active_save, old, None);
}

/// Updates the active save stored in `active`, if it's the entry moved from
/// `old` or is inside it: to its path under `new`, or to none if `new` is
/// `None`, since the entry moved to another profile.
fn rename_active_save(active: &mut Option<String>, old: &EntryPath, new: Option<&EntryPath>) {
    let Some(rest) = (active.as_deref()).and_then(|active| under(active, &old.relative())) else {
        return;
    };

    let renamed = new.map(|new| new.relative() + rest);
    *active = renamed;
}

/// Returns what follows `prefix` in the path `path`, which is empty if
/// `path` is `prefix`, or starts with `/` if `path` is inside it. Returns
/// `None` otherwise.
fn under<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    let rest = path.strip_prefix(prefix)?;
    (rest.is_empty() || rest.starts_with('/')).then_some(rest)
}

/// Returns the entry listed at the path `names` in `entries`.
fn find_listed<'a>(entries: &'a Option<Vec<EntryState>>, names: &[&str]) -> Option<&'a EntryState> {
    let (name, rest) = names.split_first()?;
    let entry = entries.as_ref()?.iter().find(|entry| entry.name == *name)?;

    if rest.is_empty() {
        Some(entry)
    } else {
        find_listed(&entry.entries, rest)
    }
}

fn find_listed_mut<'a>(
    entries: &'a mut Option<Vec<EntryState>>,
    names: &[&str],
) -> Option<&'a mut EntryState> {
    let (name, rest) = names.split_first()?;
    let entry = (entries.as_mut()?.iter_mut()).find(|entry| entry.name == *name)?;

    if rest.is_empty() {
        Some(entry)
    } else {
        find_listed_mut(&mut entry.entries, rest)
    }
}

/// Removes the entry listed at the path `names` in `entries`, and returns
/// it.
fn remove_listed(entries: &mut Option<Vec<EntryState>>, names: &[&str]) -> Option<EntryState> {
    let (name, rest) = names.split_first()?;
    let list = entries.as_mut()?;
    let index = list.iter().position(|entry| entry.name == *name)?;

    if !rest.is_empty() {
        return remove_listed(&mut list[index].entries, rest);
    }

    let entry = list.remove(index);
    // A folder with no entries listed leaves its list out.
    if list.is_empty() {
        *entries = None;
    }

    Some(entry)
}

/// Returns the entries listed in the folder at the path `names` in
/// `entries`, listing the folders on the way that aren't listed yet.
fn listed_folder_or_add<'a>(
    entries: &'a mut Option<Vec<EntryState>>,
    names: &[&str],
) -> &'a mut Vec<EntryState> {
    let list = entries.get_or_insert_default();
    let Some((name, rest)) = names.split_first() else {
        return list;
    };

    let index = match list.iter().position(|entry| entry.name == *name) {
        Some(index) => index,
        None => {
            list.push(EntryState {
                name: (*name).to_owned(),
                ..EntryState::default()
            });
            list.len() - 1
        }
    };

    listed_folder_or_add(&mut list[index].entries, rest)
}

#[cfg(test)]
mod tests {
    use super::relist_entry;
    use crate::format::STATE_FILE;
    use serde_json::{Value, json};
    use std::{
        ffi::OsString,
        fs,
        path::{Path, PathBuf},
    };
    use tempfile::TempDir;

    /// A state directory with the game `g`, whose profiles are `p` and `q`.
    struct Dir(TempDir);

    impl Dir {
        fn new() -> Self {
            let dir = Self(TempDir::new().unwrap());
            fs::create_dir_all(dir.path("g/p")).unwrap();
            fs::create_dir_all(dir.path("g/q")).unwrap();
            dir
        }

        fn path(&self, path: &str) -> PathBuf {
            self.0.path().join(path)
        }

        /// Creates empty files at `paths`, with their folders.
        fn files(&self, paths: &[&str]) -> &Self {
            for path in paths {
                let path = self.path(path);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, "").unwrap();
            }
            self
        }

        /// Writes the state of the profile at `profile`.
        fn state(&self, profile: &str, mut state: Value) -> &Self {
            state["version"] = json!({ "major": 1, "minor": 0 });
            fs::write(self.path(profile).join(STATE_FILE), state.to_string()).unwrap();
            self
        }

        fn read_state(&self, profile: &str) -> Value {
            serde_json::from_slice(&self.read_bytes(profile)).unwrap()
        }

        fn read_bytes(&self, profile: &str) -> Vec<u8> {
            fs::read(self.path(profile).join(STATE_FILE)).unwrap()
        }

        /// Renames `from` to `to` on disk, then patches the state files for
        /// it.
        fn rename(&self, from: &str, to: &str) -> &Self {
            fs::create_dir_all(self.path(to).parent().unwrap()).unwrap();
            fs::rename(self.path(from), self.path(to)).unwrap();
            self.patch(from, to)
        }

        /// Patches the state files for a rename from `from` to `to`.
        fn patch(&self, from: &str, to: &str) -> &Self {
            relist_entry(self.0.path(), &names(from), &names(to)).unwrap();
            self
        }
    }

    fn names(path: &str) -> Vec<OsString> {
        Path::new(path).iter().map(ToOwned::to_owned).collect()
    }

    #[test]
    fn an_entry_renamed_in_its_folder_keeps_its_place_and_what_is_stored_for_it() {
        let dir = Dir::new();
        dir.files(&["g/p/a", "g/p/b", "g/p/c"]).state(
            "g/p",
            json!({ "entries": [
                { "name": "a", "id": "00000000-0000-0000-0000-00000000000a" },
                { "name": "b", "id": "00000000-0000-0000-0000-00000000000b", "metadata": { "runs": 3 } },
                { "name": "c" },
            ] }),
        );

        dir.rename("g/p/b", "g/p/x");

        assert_eq!(
            dir.read_state("g/p")["entries"],
            json!([
                { "name": "a", "id": "00000000-0000-0000-0000-00000000000a" },
                { "name": "x", "id": "00000000-0000-0000-0000-00000000000b", "metadata": { "runs": 3 } },
                { "name": "c" },
            ])
        );

        // Another process watching the same directory patches it again.
        let bytes = dir.read_bytes("g/p");
        dir.patch("g/p/b", "g/p/x");
        assert_eq!(dir.read_bytes("g/p"), bytes);
    }

    #[test]
    fn an_entry_moved_to_another_folder_goes_after_the_entries_listed_there() {
        let dir = Dir::new();
        dir.files(&["g/p/f/y", "g/p/s"]).state(
            "g/p",
            json!({ "entries": [
                { "name": "f", "entries": [{ "name": "y" }] },
                { "name": "s", "id": "00000000-0000-0000-0000-00000000000a" },
            ] }),
        );

        dir.rename("g/p/s", "g/p/f/s");

        assert_eq!(
            dir.read_state("g/p")["entries"],
            json!([{ "name": "f", "entries": [
                { "name": "y" },
                { "name": "s", "id": "00000000-0000-0000-0000-00000000000a" },
            ] }])
        );
    }

    #[test]
    fn folders_on_the_way_that_are_not_listed_are_listed_after_the_others() {
        let dir = Dir::new();
        dir.files(&["g/p/a", "g/p/s"]).state(
            "g/p",
            json!({ "entries": [
                { "name": "s", "id": "00000000-0000-0000-0000-00000000000a" },
                { "name": "a" },
            ] }),
        );

        dir.rename("g/p/s", "g/p/f/h/s");

        assert_eq!(
            dir.read_state("g/p")["entries"],
            json!([
                { "name": "a" },
                { "name": "f", "entries": [{ "name": "h", "entries": [
                    { "name": "s", "id": "00000000-0000-0000-0000-00000000000a" },
                ] }] },
            ])
        );
    }

    #[test]
    fn what_a_moved_folder_brings_below_32_folders_deep_is_no_longer_listed() {
        let chain = ["d"; 30].join("/");

        for profile in ["g/p", "g/q"] {
            let dir = Dir::new();
            dir.files(&["g/p/m/a/b/s"]).state(
                "g/p",
                json!({ "entries": [{
                    "name": "m",
                    "id": "00000000-0000-0000-0000-00000000000a",
                    "entries": [{ "name": "a", "entries": [{ "name": "b" }] }],
                }] }),
            );

            dir.rename("g/p/m", &format!("{profile}/{chain}/m"));

            // `m` is 31 folders deep, `a` 32 and `b` 33.
            let state = dir.read_state(profile);
            let mut entries = &state["entries"];
            for _ in 0..30 {
                entries = &entries[0]["entries"];
            }
            assert_eq!(
                *entries,
                json!([{
                    "name": "m",
                    "id": "00000000-0000-0000-0000-00000000000a",
                    "entries": [{ "name": "a" }],
                }]),
                "moved within {profile}"
            );
        }
    }

    #[test]
    fn an_entry_already_listed_at_its_new_path_is_left_alone() {
        let dir = Dir::new();
        dir.files(&["g/p/a", "g/p/b"]).state(
            "g/p",
            json!({ "entries": [
                { "name": "a", "id": "00000000-0000-0000-0000-00000000000a" },
                { "name": "b", "id": "00000000-0000-0000-0000-00000000000b" },
            ] }),
        );
        let bytes = dir.read_bytes("g/p");

        // `b` is replaced by `a`, so both are listed.
        dir.rename("g/p/a", "g/p/b");

        assert_eq!(dir.read_bytes("g/p"), bytes);
    }

    #[test]
    fn the_active_save_follows_the_folder_it_is_in() {
        let dir = Dir::new();
        dir.files(&["g/p/f/x", "g/q/f/x", "g/q/fx"])
            .state(
                "g/p",
                json!({ "active_save": "f/x", "entries": [{ "name": "f" }] }),
            )
            .state(
                "g/q",
                json!({ "active_save": "fx", "entries": [{ "name": "f" }, { "name": "fx" }] }),
            );

        dir.rename("g/p/f", "g/p/h").rename("g/q/f", "g/q/h");

        assert_eq!(dir.read_state("g/p")["active_save"], "h/x");
        // Only the folder `f` was renamed, not every path starting with `f`.
        assert_eq!(dir.read_state("g/q")["active_save"], "fx");
    }

    #[test]
    fn an_entry_moved_to_another_profile_takes_what_is_stored_for_it() {
        let dir = Dir::new();
        dir.files(&["g/p/s", "g/q/t"])
            .state(
                "g/p",
                json!({
                    "active_save": "s",
                    "entries": [{ "name": "s", "id": "00000000-0000-0000-0000-00000000000a", "metadata": { "runs": 3 } }],
                }),
            )
            .state(
                "g/q",
                json!({ "active_save": "t", "entries": [{ "name": "t" }] }),
            );

        dir.rename("g/p/s", "g/q/s");

        let (p, q) = (dir.read_state("g/p"), dir.read_state("g/q"));
        assert_eq!(p.get("active_save"), None);
        assert_eq!(p.get("entries"), None);
        assert_eq!(q["active_save"], "t");
        assert_eq!(
            q["entries"],
            json!([
                { "name": "t" },
                { "name": "s", "id": "00000000-0000-0000-0000-00000000000a", "metadata": { "runs": 3 } },
            ])
        );
    }

    #[test]
    fn a_state_file_with_a_problem_is_left_alone() {
        let dir = Dir::new();
        dir.files(&["g/p/a", "g/p/b", "g/r/c"]).state(
            "g/p",
            json!({ "entries": [{ "name": "a" }, { "name": "b" }] }),
        );
        fs::write(dir.path("g/q").join(STATE_FILE), "not JSON").unwrap();
        // Written by a newer version of bawa, with fields this one may not know.
        let newer = json!({
            "version": { "major": 2, "minor": 0 },
            "entries": [{ "name": "c" }],
        })
        .to_string();
        fs::write(dir.path("g/r").join(STATE_FILE), &newer).unwrap();
        let bytes = dir.read_bytes("g/p");

        dir.rename("g/p/a", "g/q/a").rename("g/p/b", "g/r/b");

        assert_eq!(dir.read_bytes("g/p"), bytes);
        assert_eq!(dir.read_bytes("g/q"), b"not JSON");
        assert_eq!(dir.read_bytes("g/r"), newer.as_bytes());
    }

    #[test]
    fn an_entry_moved_to_a_profile_without_a_state_file_is_listed_there() {
        let dir = Dir::new();
        dir.files(&["g/p/s", "g/q/t"]).state(
            "g/p",
            json!({ "entries": [{ "name": "s", "id": "00000000-0000-0000-0000-00000000000a" }] }),
        );

        dir.rename("g/p/s", "g/q/s");

        assert_eq!(
            dir.read_state("g/q")["entries"],
            json!([{ "name": "s", "id": "00000000-0000-0000-0000-00000000000a" }])
        );
    }

    #[test]
    fn a_folder_with_listed_entries_is_left_alone_if_a_file_took_its_place() {
        // The watcher reported `f` renamed to `x`, but `x` was replaced by a
        // file before the rename was caught up with.
        let dir = Dir::new();
        dir.files(&["g/p/x"]).state(
            "g/p",
            json!({ "entries": [{ "name": "f", "entries": [{ "name": "s" }] }] }),
        );
        let bytes = dir.read_bytes("g/p");

        dir.patch("g/p/f", "g/p/x");

        assert_eq!(dir.read_bytes("g/p"), bytes);
    }

    #[test]
    fn a_rename_the_disk_no_longer_shows_is_left_alone() {
        // `a` was renamed to `b`, then a new `a` was created, before the rename
        // was caught up with.
        let dir = Dir::new();
        dir.files(&["g/p/a", "g/p/b"])
            .state("g/p", json!({ "entries": [{ "name": "a" }] }));
        let bytes = dir.read_bytes("g/p");

        dir.patch("g/p/a", "g/p/b");

        assert_eq!(dir.read_bytes("g/p"), bytes);
    }

    #[test]
    fn a_rename_that_only_changes_the_case_is_followed() {
        let dir = Dir::new();
        dir.files(&["g/p/save"]).state(
            "g/p",
            json!({ "entries": [{ "name": "save", "id": "00000000-0000-0000-0000-00000000000a" }] }),
        );
        // On systems that don't ignore case, the old name is gone as usual.
        if !dir.path("g/p/SAVE").exists() {
            return;
        }

        dir.rename("g/p/save", "g/p/SAVE");

        assert_eq!(
            dir.read_state("g/p")["entries"],
            json!([{ "name": "SAVE", "id": "00000000-0000-0000-0000-00000000000a" }])
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_move_to_another_profile_is_completed_when_patched_again() {
        use crate::error::Error;
        use std::os::unix::fs::PermissionsExt;

        let dir = Dir::new();
        let id = "00000000-0000-0000-0000-00000000000a";
        dir.files(&["g/p/s"]).state(
            "g/p",
            json!({ "active_save": "s", "entries": [{ "name": "s", "id": id }] }),
        );
        fs::rename(dir.path("g/p/s"), dir.path("g/q/s")).unwrap();

        // State files are replaced through a temporary file in their folder,
        // so the old profile's state can't be written.
        let p = dir.path("g/p");
        fs::set_permissions(&p, fs::Permissions::from_mode(0o555)).unwrap();
        let restore = || fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        // Permissions don't keep root from writing.
        if fs::write(p.join("probe"), "").is_ok() {
            restore();
            return;
        }

        let result = relist_entry(dir.0.path(), &names("g/p/s"), &names("g/q/s"));
        restore();
        assert!(
            matches!(result, Err(Error::WriteStateFile { .. })),
            "{result:?}"
        );

        dir.patch("g/p/s", "g/q/s");

        let state = dir.read_state("g/p");
        assert_eq!(state.get("entries"), None);
        assert_eq!(state.get("active_save"), None);
        assert_eq!(
            dir.read_state("g/q")["entries"],
            json!([{ "name": "s", "id": id }])
        );
    }
}
