//! Builds state directories on disk for tests.

use bawa_core::{Entries, ProfileId, SaveLibrary};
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
