//! The format of the `.state.json` files.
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

use crate::{
    error::{
        ParseStateFileSnafu, Problem, ProblemKind, ReadStateFileSnafu, Result, WriteStateFileSnafu,
    },
    fs,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned, de::IgnoredAny};
use serde_json::{Map, Value};
use snafu::ResultExt;
use std::{io, path::Path, path::PathBuf, sync::Arc};
use uuid::Uuid;

/// The name of every state file.
pub(crate) const STATE_FILE: &str = ".state.json";

/// The newest major version of the format this crate reads and writes.
pub(crate) const MAJOR: u32 = 1;

/// The newest minor version of [`MAJOR`] this crate knows, which it writes
/// whatever minor version it read.
pub(crate) const MINOR: u32 = 0;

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
#[derive(Default, Deserialize)]
pub(crate) struct ProfileState {
    /// The path of the active save, relative to the profile's folder.
    pub active_save: Option<String>,
    /// The order of the profile's top-level entries.
    pub entries: Option<Vec<EntryState>>,
}

/// An entry listed in a profile's state file, which gives its place among
/// its siblings.
#[derive(Deserialize)]
pub(crate) struct EntryState {
    pub name: String,
    pub id: Option<Uuid>,
    /// The order of a folder's entries.
    pub entries: Option<Vec<EntryState>>,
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

/// Writes `state` to the state file at `path`, with the newest version this
/// crate knows. The file is replaced as a whole, so a crash leaves either
/// the old file or the new one.
///
/// Must not be called for a file with a problem: writing one that couldn't be
/// read would lose what couldn't be read, and writing one with a newer major
/// version would lose what this crate doesn't know.
pub(crate) fn write<T: Serialize>(path: &Path, state: &T) -> Result<()> {
    #[derive(Serialize)]
    struct Stamped<'a, T> {
        version: Version,
        #[serde(flatten)]
        state: &'a T,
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
        state,
    };

    // Every field is a string, an id or JSON already, and maps have string
    // keys, so this can't fail.
    let mut bytes = serde_json::to_vec_pretty(&stamped).expect("state is valid JSON");
    bytes.push(b'\n');

    fs::write_atomic(path, &bytes).context(WriteStateFileSnafu { path })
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
