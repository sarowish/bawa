//! Builds state directories on disk for tests.

#![allow(
    dead_code,
    reason = "each test file is its own crate, which uses only some of these"
)]

use bawa_core::{Change, Entries, EntryId, LoadOrigin, Parent, ProfileId, SaveLibrary};
use serde_json::{Value, json};
use std::{fs, path::Path};
use tempfile::TempDir;

/// A state directory in a temporary folder, removed when dropped.
pub struct Fixture {
    dir: TempDir,
}

impl Fixture {
    pub fn new() -> Self {
        Self {
            dir: TempDir::new().unwrap(),
        }
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Creates an empty file at `path`, relative to the state directory,
    /// with its parent folders.
    pub fn file(&self, path: &str) -> &Self {
        self.write(path, "")
    }

    /// Creates a folder at `path`, relative to the state directory, with its
    /// parent folders.
    pub fn folder(&self, path: &str) -> &Self {
        fs::create_dir_all(self.path().join(path)).unwrap();
        self
    }

    /// Writes `contents` to `path`, relative to the state directory, creating
    /// its parent folders.
    pub fn write(&self, path: &str, contents: &str) -> &Self {
        let path = self.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
        self
    }

    /// Removes the file or folder at `path`, relative to the state directory.
    pub fn remove(&self, path: &str) -> &Self {
        let path = self.path().join(path);

        if path.is_dir() {
            fs::remove_dir_all(path).unwrap();
        } else {
            fs::remove_file(path).unwrap();
        }

        self
    }

    /// Writes the state file of the folder at `folder`, relative to the state
    /// directory, with the current format version and the fields of `state`.
    pub fn state(&self, folder: &str, mut state: Value) -> &Self {
        state["version"] = json!({ "major": 1, "minor": 0 });
        self.write(&state_file(folder), &state.to_string())
    }

    /// Reads the state file of the folder at `folder`, relative to the state
    /// directory.
    pub fn read_state(&self, folder: &str) -> Vec<u8> {
        fs::read(self.path().join(state_file(folder))).unwrap()
    }

    pub fn open(&self) -> SaveLibrary {
        SaveLibrary::open(self.path()).unwrap()
    }
}

pub fn state_file(folder: &str) -> String {
    if folder.is_empty() {
        ".state.json".to_owned()
    } else {
        format!("{folder}/.state.json")
    }
}

/// Opens the library and reads the profile `profile` of the game `game`.
pub fn open_profile(fixture: &Fixture, game: &str, profile: &str) -> (SaveLibrary, ProfileId) {
    let mut library = fixture.open();
    let game = library.game_by_name(game).unwrap().id();
    library.read_game(game).unwrap();

    let profile = (library.game(game).unwrap())
        .profile_by_name(profile)
        .unwrap()
        .id();
    library.read_profile(profile).unwrap();

    (library, profile)
}

/// Returns the names of the profile's top-level entries.
pub fn top_level_names(entries: &Entries) -> Vec<String> {
    (entries.top_level())
        .map(|id| {
            entries
                .get(id)
                .unwrap()
                .name()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

/// Describes `change` in a few words, with paths relative to `root`, the
/// state directory, so tests can compare lists of changes.
pub fn describe(change: &Change, root: &Path) -> String {
    let name = |name: &std::ffi::OsStr| name.to_string_lossy().into_owned();

    match change {
        Change::GameAdded(game) => format!("game added {}", name(&game.name)),
        Change::GameRemoved(game) => format!("game removed {}", name(&game.name)),
        Change::GameRenamed { game, old_name } => {
            format!("game renamed {} -> {}", name(old_name), name(&game.name))
        }
        Change::ActiveGameChanged(Some(game)) => format!("active game {}", name(&game.name)),
        Change::ActiveGameChanged(None) => "no active game".to_owned(),
        Change::SaveFilePathChanged { game, path } => {
            format!("save file path of {} {path:?}", name(&game.name))
        }
        Change::ProfileAdded(profile) => format!("profile added {}", name(&profile.name)),
        Change::ProfileRemoved(profile) => format!("profile removed {}", name(&profile.name)),
        Change::ProfileRenamed { profile, old_name } => {
            format!(
                "profile renamed {} -> {}",
                name(old_name),
                name(&profile.name)
            )
        }
        Change::ActiveProfileChanged { game, profile } => match profile {
            Some(profile) => format!(
                "active profile of {} {}",
                name(&game.name),
                name(&profile.name)
            ),
            None => format!("no active profile of {}", name(&game.name)),
        },
        Change::EntryAdded(entry) => format!("entry added {}", path(&entry.relative_path)),
        Change::EntryRemoved(entry) => format!("entry removed {}", path(&entry.relative_path)),
        Change::EntryRenamed { entry, old_name } => {
            format!(
                "entry renamed {} -> {}",
                name(old_name),
                path(&entry.relative_path)
            )
        }
        Change::EntryMoved(entry) => format!("entry moved {}", path(&entry.relative_path)),
        Change::StoredIdChanged { entry, old } => {
            let what = match (old, entry.stored_id) {
                (None, Some(_)) => "given to",
                (Some(_), None) => "taken from",
                _ => "changed for",
            };
            format!("stored id {what} {}", path(&entry.relative_path))
        }
        Change::MetadataChanged { entry, metadata } => {
            format!(
                "metadata of {} {}",
                path(&entry.relative_path),
                serde_json::Value::Object(metadata.clone())
            )
        }
        Change::EntriesReordered {
            parent: Parent::Profile(_),
        } => "entries reordered at the top".to_owned(),
        Change::EntriesReordered {
            parent: Parent::Folder(_),
        } => "entries reordered in a folder".to_owned(),
        Change::ActiveSaveChanged { save, .. } => match save {
            Some(save) => format!("active save {}", path(&save.relative_path)),
            None => "no active save".to_owned(),
        },
        Change::SaveLoaded { save, origin } => {
            let by = match origin {
                LoadOrigin::Local => "",
                LoadOrigin::Observed => " (observed)",
                _ => unimplemented!("a load origin the tests don't know"),
            };
            format!("save loaded {}{by}", path(&save.relative_path))
        }
        Change::SaveReplaced { save } => format!("save replaced {}", path(&save.relative_path)),
        Change::ProblemFound(problem) => {
            format!(
                "problem found {}",
                problem.file.strip_prefix(root).unwrap().display()
            )
        }
        Change::ProblemCleared { file } => {
            format!(
                "problem cleared {}",
                file.strip_prefix(root).unwrap().display()
            )
        }
        _ => format!("{change:?}"),
    }
}

fn path(path: &Option<String>) -> &str {
    path.as_deref().unwrap_or("<not UTF-8>")
}

/// Describes the changes `library` collected since they were last drained.
pub fn drain(library: &mut SaveLibrary, root: &Path) -> Vec<String> {
    (library.drain_changes())
        .map(|change| describe(&change, root))
        .collect()
}

/// Returns the entry at `path` in the profile, relative to its folder.
pub fn entry(library: &SaveLibrary, profile: ProfileId, path: &str) -> EntryId {
    let entries = library.entries(profile).unwrap();
    entries.entry_by_path(path).unwrap()
}

/// Returns the paths of the profile's entries, relative to its folder, in
/// order, each folder followed by its entries.
pub fn listing(library: &SaveLibrary, profile: ProfileId) -> Vec<String> {
    let entries = library.entries(profile).unwrap();
    (entries.walk(|_| true))
        .map(|item| entries.relative_path(item.id).unwrap())
        .collect()
}
