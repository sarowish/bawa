//! The format of the `.state.json` files and of the load record.
//!
//! The state directory, each game folder and each profile folder hold one
//! state file. Every file starts with its format version:
//!
//! ```json
//! { "version": { "major": 1, "minor": 0 }, ... }
//! ```
//!
//! A file with a newer major version than a reader knows is read as far as
//! the reader's fields allow, and is never written. A file with a newer minor
//! version is read and written normally, and the writer stamps its own minor
//! version, so a newer reader can tell that an older writer touched it.
//!
//! Writers keep the fields they don't know, on the file and on each entry,
//! and write them back unchanged. So a field added in a minor version must
//! stay valid when an older writer carries it along unchanged while changing
//! everything around it, or a newer reader must be able to repair it when it
//! sees a lower minor version. A field that can't meet either rule goes in a
//! separate dot-prefixed file, which older versions ignore, or comes with a
//! new major version.
//!
//! Names are stored as UTF-8 strings, and paths inside a profile are joined
//! with `/` on every system.
//!
//! A profile's state lists its entries down to [`LISTED_DEPTH`] nested
//! folders, counting top-level entries as depth 1. Deeper entries aren't
//! listed, and come after the listed ones when the profile is read. JSON
//! readers limit how deeply a file may nest, serde_json to 128 levels, and
//! each listed folder takes two of them: its object and its `entries` array.
//! The listing stops well before that to leave room for the entries' metadata
//! and unknown fields. Writers refuse to write a file nested more deeply than
//! serde_json reads.
//!
//! # The load record
//!
//! Each time a save is loaded, `.last-load.json` in the state directory is
//! replaced with a record of it, so other processes can tell:
//!
//! ```json
//! {
//!   "version": { "major": 1, "minor": 0 },
//!   "sequence": 42,
//!   "game": "Elden Ring",
//!   "profile": "main",
//!   "save": "bosses/before margit.sl2",
//!   "id": "01939d5e-7c1a-7e2b-9f00-3b5c2d9e8a41"
//! }
//! ```
//!
//! `sequence` is the previous record's plus one, or 1 if there was none or it
//! couldn't be read. It changes with every load, even of the same save, and
//! readers only compare it for inequality. `save` is the save's path in its
//! profile, and `id` the id stored for it, left out if there's none. A load
//! whose game, profile or save path isn't valid UTF-8 writes no record.
//!
//! Each load replaces the whole record, so fields a writer doesn't know
//! aren't kept, and a field added later must be optional. The record is a
//! hint: writers don't wait for it to reach the disk, and a record that can't
//! be read or written is ignored. A record with a newer major version is
//! ignored too, except that the next record continues its `sequence`.
//!
//! # The format of bawa 0.1
//!
//! bawa 0.1 stored the state of game and profile folders in `.state` files,
//! encoded with bincode, and the name of the active game in a text file
//! named `active_game` in the state directory. A state directory with such
//! files and no `.state.json` of its own is converted when it's opened.

use crate::{
    error::{
        ParseStateFileSnafu, Problem, ProblemKind, ReadStateFileSnafu, Result, StateTooDeepSnafu,
        WriteStateFileSnafu,
    },
    fs,
    id::StoredEntryId,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned, de::IgnoredAny};
use serde_json::{Map, Value};
use snafu::{ResultExt, ensure};
use std::{io, path::Path, path::PathBuf, sync::Arc};
use uuid::Uuid;

/// The name of every state file.
pub(crate) const STATE_FILE: &str = ".state.json";

/// The newest major version of the format this crate reads and writes.
pub(crate) const MAJOR: u32 = 1;

/// The newest minor version of [`MAJOR`] this crate knows, which it writes
/// whatever minor version it read.
pub(crate) const MINOR: u32 = 0;

/// How many folders deep a profile's state lists entries, as described in
/// the [module docs](self).
pub(crate) const LISTED_DEPTH: usize = 32;

/// The fields of a state file, or of an entry in one, that this crate
/// doesn't know. They're written back unchanged.
pub(crate) type Unknown = Map<String, Value>;

// Each state type reads the version along with the rest, so it isn't taken
// for an unknown field. It's written by `write`.

/// The state file in the state directory.
#[derive(Default, Deserialize, Serialize)]
pub(crate) struct RootState {
    #[serde(rename = "version", skip_serializing)]
    pub _version: IgnoredAny,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_game: Option<String>,
    #[serde(flatten)]
    pub unknown: Unknown,
}

/// The state file in a game's folder.
#[derive(Default, Deserialize, Serialize)]
pub(crate) struct GameState {
    #[serde(rename = "version", skip_serializing)]
    pub _version: IgnoredAny,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_profile: Option<String>,
    /// Where the game reads its save file from, as an absolute path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub save_file_path: Option<String>,
    #[serde(flatten)]
    pub unknown: Unknown,
}

/// The state file in a profile's folder.
#[derive(Default, Deserialize, Serialize)]
pub(crate) struct ProfileState {
    #[serde(rename = "version", skip_serializing)]
    pub _version: IgnoredAny,
    /// The path of the active save, relative to the profile's folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_save: Option<String>,
    /// The order of the profile's top-level entries.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<EntryState>>,
    #[serde(flatten)]
    pub unknown: Unknown,
}

/// An entry listed in a profile's state file, which gives its place among
/// its siblings.
#[derive(Default, Deserialize, Serialize)]
pub(crate) struct EntryState {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Uuid>,
    /// Data other apps keep about the entry.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub metadata: Map<String, Value>,
    /// The order of a folder's entries. Left out for files and for folders
    /// with no entries listed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<EntryState>>,
    #[serde(flatten)]
    pub unknown: Unknown,
}

/// What reading a state file found.
pub(crate) enum ReadState<T> {
    /// There's no state file.
    Missing,
    /// The file has a major version this crate knows.
    Known(T),
    /// The file has a newer major version. `state` holds what could be read
    /// with this crate's fields, if anything.
    Newer { major: u32, state: Option<T> },
}

/// Reads the state file at `path`.
///
/// Returns an error if the file can't be read, or if it has a known major
/// version but doesn't parse as one.
pub(crate) fn read<T: DeserializeOwned>(path: &Path) -> Result<ReadState<T>> {
    #[derive(Deserialize)]
    struct Versioned {
        version: Version,
    }

    #[derive(Deserialize)]
    struct Version {
        major: u32,
    }

    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(ReadState::Missing),
        Err(error) => return Err(error).context(ReadStateFileSnafu { path }),
    };

    // The version comes first because it decides how strictly the rest is
    // read.
    let major = serde_json::from_slice::<Versioned>(&bytes)
        .context(ParseStateFileSnafu { path })?
        .version
        .major;

    if major > MAJOR {
        let state = serde_json::from_slice(&bytes).ok();
        return Ok(ReadState::Newer { major, state });
    }

    let state = serde_json::from_slice(&bytes).context(ParseStateFileSnafu { path })?;
    Ok(ReadState::Known(state))
}

/// Reads the state file at `path` and returns what could be used of it,
/// with the problem that keeps the file from being written, if any.
///
/// A missing file is no problem: there's no state yet.
pub(crate) fn read_or_problem<T: DeserializeOwned>(path: PathBuf) -> (Option<T>, Option<Problem>) {
    match read(&path) {
        Ok(ReadState::Missing) => (None, None),
        Ok(ReadState::Known(state)) => (Some(state), None),
        Ok(ReadState::Newer { major, state }) => (
            state,
            Some(Problem {
                file: path,
                kind: ProblemKind::NewerVersion { major },
            }),
        ),
        Err(error) => (
            None,
            Some(Problem {
                file: path,
                kind: ProblemKind::Unreadable(Arc::new(error)),
            }),
        ),
    }
}

/// Leaves the entries deeper than [`LISTED_DEPTH`] out of `entries`, a
/// profile's listing.
pub(crate) fn limit_depth(entries: &mut Option<Vec<EntryState>>) {
    limit_below(entries, 1);
}

/// Leaves the entries deeper than [`LISTED_DEPTH`] out of `entries`, which
/// are `depth` folders deep.
fn limit_below(entries: &mut Option<Vec<EntryState>>, depth: usize) {
    if depth > LISTED_DEPTH {
        *entries = None;
        return;
    }

    for entry in entries.iter_mut().flatten() {
        limit_below(&mut entry.entries, depth + 1);
    }
}

/// Writes `state` to the state file at `path`, with the newest version this
/// crate knows. The file is replaced as a whole, so a crash leaves either
/// the old file or the new one.
///
/// Must not be called for a file with a problem: writing one that couldn't be
/// read would lose what couldn't be read, and writing one with a newer major
/// version would lose what this crate doesn't know.
///
/// Fails with [`Error::StateTooDeep`](crate::Error::StateTooDeep), writing
/// nothing, if the file would nest too deeply to be read back.
pub(crate) fn write<T: Serialize>(path: &Path, state: &T) -> Result<()> {
    let bytes = stamped(state);

    // The bytes are valid JSON, so parsing them only fails where serde_json's
    // nesting limit stops it, as it would stop `read`. They're parsed into a
    // `Value`, since serde_json skips an `IgnoredAny` without counting how
    // deeply it nests.
    ensure!(
        serde_json::from_slice::<Value>(&bytes).is_ok(),
        StateTooDeepSnafu { path }
    );

    fs::write_atomic(path, &bytes).context(WriteStateFileSnafu { path })
}

/// Returns `fields` as JSON, after the newest version this crate knows.
fn stamped<T: Serialize>(fields: &T) -> Vec<u8> {
    #[derive(Serialize)]
    struct Stamped<'a, T> {
        version: Version,
        #[serde(flatten)]
        fields: &'a T,
    }

    #[derive(Serialize)]
    struct Version {
        major: u32,
        minor: u32,
    }

    let stamped = Stamped {
        version: Version {
            major: MAJOR,
            minor: MINOR,
        },
        fields,
    };

    // Every field is a number, a string, an id or JSON already, and maps have
    // string keys, so this can't fail.
    let mut bytes = serde_json::to_vec_pretty(&stamped).expect("fields are valid JSON");
    bytes.push(b'\n');

    bytes
}

/// The name of the state files of game and profile folders in bawa 0.1.
pub(crate) const V0_STATE_FILE: &str = ".state";

/// The name of the file in the state directory in which bawa 0.1 stored the
/// active game's name.
pub(crate) const V0_ACTIVE_GAME: &str = "active_game";

/// Returns `true` if the state directory at `state_dir` is in bawa 0.1's
/// format: it has no state file of its own, but has `active_game` or a
/// `.state` file in a game or profile folder. Folders that can't be listed
/// count as having no `.state` file.
pub(crate) fn is_v0(state_dir: &Path) -> bool {
    if state_dir.join(STATE_FILE).exists() {
        return false;
    }

    state_dir.join(V0_ACTIVE_GAME).exists()
        || subfolders(state_dir).any(|game| {
            game.join(V0_STATE_FILE).exists()
                || subfolders(&game).any(|profile| profile.join(V0_STATE_FILE).exists())
        })
}

/// Returns the paths of the folders in the folder at `path`, leaving out
/// hidden ones. Returns none if the folder can't be listed.
fn subfolders(path: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    (fs::read_folder(path).unwrap_or_default().into_iter())
        .filter(|item| item.is_folder)
        .map(|item| path.join(item.name))
}

/// The name of the load record, in the state directory.
pub(crate) const LOAD_RECORD: &str = ".last-load.json";

/// A save that was loaded, for the load record. The names and the path are
/// those described in the [module docs](self).
pub(crate) struct LoadedSave<'a> {
    pub game: &'a str,
    pub profile: &'a str,
    pub save: &'a str,
    pub id: Option<StoredEntryId>,
}

/// Replaces the load record of the state directory at `state_dir` with one
/// for `loaded`, and returns its sequence. Returns `None` if it can't be
/// written, which is otherwise ignored: the record is only a hint.
pub(crate) fn record_load(state_dir: &Path, loaded: &LoadedSave<'_>) -> Option<u64> {
    #[derive(Deserialize)]
    struct Previous {
        sequence: u64,
    }

    #[derive(Serialize)]
    struct Record<'a> {
        sequence: u64,
        game: &'a str,
        profile: &'a str,
        save: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<StoredEntryId>,
    }

    let path = state_dir.join(LOAD_RECORD);
    let previous = (std::fs::read(&path).ok())
        .and_then(|bytes| serde_json::from_slice::<Previous>(&bytes).ok())
        .map_or(0, |previous| previous.sequence);

    let record = Record {
        // Readers only check that it changed, so wrapping around is fine.
        sequence: previous.wrapping_add(1),
        game: loaded.game,
        profile: loaded.profile,
        save: loaded.save,
        id: loaded.id,
    };

    fs::write_unsynced(&path, &stamped(&record)).ok()?;
    Some(record.sequence)
}

/// A load record, read back. The fields are those described in the
/// [module docs](self).
#[derive(Deserialize)]
pub(crate) struct LoadRecord {
    pub sequence: u64,
    pub game: String,
    pub profile: String,
    pub save: String,
    pub id: Option<StoredEntryId>,
}

/// Reads the load record of the state directory at `state_dir`. Returns
/// `None` if there's none, or if it can't be read or has a newer major
/// version: the record is only a hint.
pub(crate) fn read_load_record(state_dir: &Path) -> Option<LoadRecord> {
    match read(&state_dir.join(LOAD_RECORD)) {
        Ok(ReadState::Known(record)) => Some(record),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{ProfileState, ReadState, read};
    use std::fs;
    use tempfile::TempDir;

    fn read_profile_state(contents: &str) -> ReadState<ProfileState> {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(super::STATE_FILE);
        fs::write(&path, contents).unwrap();

        read(&path).unwrap()
    }

    #[test]
    fn optional_fields_can_be_missing_or_null() {
        let ReadState::Known(state) = read_profile_state(
            r#"{
                "version": { "major": 1, "minor": 0 },
                "active_save": null,
                "entries": [{ "name": "a", "id": null, "entries": null }]
            }"#,
        ) else {
            panic!("a known version should be read");
        };

        let entry = &state.entries.unwrap()[0];
        assert!(entry.entries.is_none());

        let ReadState::Known(state) =
            read_profile_state(r#"{ "version": { "major": 1, "minor": 0 } }"#)
        else {
            panic!("a known version should be read");
        };

        assert!(state.active_save.is_none() && state.entries.is_none());
    }

    #[test]
    fn newer_major_version_is_read_where_possible() {
        let ReadState::Newer { major, state } = read_profile_state(
            r#"{ "version": { "major": 2, "minor": 0 }, "active_save": "a", "new": true }"#,
        ) else {
            panic!("a newer major version should be reported");
        };

        assert_eq!(major, 2);
        assert_eq!(state.unwrap().active_save.as_deref(), Some("a"));

        let ReadState::Newer { state, .. } = read_profile_state(
            r#"{ "version": { "major": 2, "minor": 0 }, "entries": { "changed": "shape" } }"#,
        ) else {
            panic!("a newer major version that doesn't parse should still be reported");
        };

        assert!(state.is_none());
    }
}
