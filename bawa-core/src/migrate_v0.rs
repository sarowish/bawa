//! Converts a state directory written by bawa 0.1 to the current format.
//!
//! bawa 0.1 stored the state of each game and profile folder in a `.state`
//! file, encoded with bincode 1's default options: lengths as 8-byte
//! little-endian integers, an option as a byte that's 0 or 1 followed by the
//! value if it's 1, a string as its length followed by its UTF-8 bytes, and a
//! struct as its fields in order. Readers ignored bytes after the value. A
//! game's file holds:
//!
//! ```text
//! active_profile: Option<String>, savefile_path: Option<String>
//! ```
//!
//! and a profile's file:
//!
//! ```text
//! active_save_file: Option<String>, entries: Vec<Entry>
//! Entry = name: String, entries: Option<Vec<Entry>>
//! ```
//!
//! where `active_save_file` is the absolute path of the active save. The
//! name of the active game was a line in the text file `active_game`.
//!
//! Folders are converted from the bottom up, and the state directory's own
//! state file is written last, so a conversion that stops partway continues
//! where it stopped the next time the directory is opened. Each folder's
//! `.state` file is removed once its `.state.json` is written.

use crate::{
    entry::{self, Entry},
    error::{ReadStateFileSnafu, RemoveSnafu, RenameSnafu, Result},
    format::{
        self, EntryState, GameState, ProfileState, RootState, STATE_FILE, V0_ACTIVE_GAME,
        V0_STATE_FILE,
    },
    fs,
    tree::Tree,
};
use snafu::ResultExt;
use std::{
    io,
    path::{Component, Path, PathBuf},
};

/// The name an unreadable `.state` file is renamed to.
const UNREADABLE: &str = ".state.unreadable-v0";

/// How deeply the folders of a profile's `.state` file may nest before the
/// file counts as unreadable, so a damaged file can't make decoding use up
/// the stack. Far more than the current format lists.
const MAX_DEPTH: usize = 1000;

/// Converts the state directory at `state_dir`, which must be in bawa 0.1's
/// format, while holding the lock for changing it.
///
/// Returns the paths unreadable `.state` files were renamed to.
pub(crate) fn convert(state_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut renamed = Vec::new();

    for game in folders(state_dir)? {
        for profile in folders(&game)? {
            convert_profile(&profile, &mut renamed)?;
        }

        convert_game(&game, &mut renamed)?;
    }

    convert_root(state_dir)?;

    Ok(renamed)
}

/// Returns the paths of the folders in the folder at `path`, leaving out
/// hidden ones.
fn folders(path: &Path) -> Result<Vec<PathBuf>> {
    let items = fs::read_folder(path)?;

    Ok((items.into_iter())
        .filter(|item| item.is_folder)
        .map(|item| path.join(item.name))
        .collect())
}

/// Writes the state file of the profile folder at `path`, listing its entries
/// in the order of its `.state` file, if any, then the others, every entry
/// with a new id.
fn convert_profile(path: &Path, renamed: &mut Vec<PathBuf>) -> Result<()> {
    let old = match read_old(path, renamed, |decoder| decoder.profile())? {
        Old::Converted => return Ok(()),
        Old::Missing => OldProfile::default(),
        Old::Found(old) => old,
    };

    let mut tree = entry::read_tree(path, old.entries)?;
    let active_save = (old.active_save_file).and_then(|stored| active_save(path, &stored, &tree));
    let entries = entry::to_states(&mut tree);

    let state = ProfileState {
        active_save,
        entries: (!entries.is_empty()).then_some(entries),
        ..ProfileState::default()
    };
    format::write(&path.join(STATE_FILE), &state)?;

    remove_old(path)
}

/// Returns the path of the save at `stored`, an absolute path, relative to
/// the profile's folder at `profile` and joined with `/`, if it's a save in
/// the profile's `tree`.
///
/// bawa 0.1 didn't update the stored path when a game or profile was renamed,
/// so it may point to the profile's old folder, and the save is then left
/// inactive.
fn active_save(profile: &Path, stored: &str, tree: &Tree<Entry>) -> Option<String> {
    let names = (Path::new(stored).strip_prefix(profile).ok()?.components())
        .map(|component| match component {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;

    let path = names.join("/");
    let node = entry::find_by_path(tree, &path)?;
    tree[node].is_file().then_some(path)
}

/// Writes the state file of the game folder at `path`, with what its `.state`
/// file holds, if it has one.
fn convert_game(path: &Path, renamed: &mut Vec<PathBuf>) -> Result<()> {
    let Old::Found(old) = read_old(path, renamed, |decoder| decoder.game())? else {
        return Ok(());
    };

    let state = GameState {
        active_profile: old.active_profile,
        save_file_path: old.savefile_path,
        ..GameState::default()
    };
    format::write(&path.join(STATE_FILE), &state)?;

    remove_old(path)
}

/// Writes the state directory's state file, with the active game named in
/// `active_game`, which is then removed. An `active_game` file that's missing
/// or can't be read as text names no game.
fn convert_root(state_dir: &Path) -> Result<()> {
    let file = state_dir.join(V0_ACTIVE_GAME);
    let active_game = (std::fs::read_to_string(&file).ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty());

    let state = RootState {
        active_game,
        ..RootState::default()
    };
    format::write(&state_dir.join(STATE_FILE), &state)?;

    remove(&file)
}

/// What a folder's `.state` file holds, for converting the folder.
enum Old<T> {
    /// The folder has a `.state.json` already, so it was converted before.
    Converted,
    /// There's no `.state` file, or it couldn't be decoded.
    Missing,
    Found(T),
}

/// Reads and decodes the `.state` file in the folder at `folder` with
/// `decode`.
///
/// A folder converted before, by a conversion that stopped before removing
/// its `.state` file, keeps its `.state.json`, and the `.state` file is
/// removed. A file that can't be decoded is renamed to
/// `.state.unreadable-v0`, replacing an older one, and the new path is added
/// to `renamed`.
fn read_old<T>(
    folder: &Path,
    renamed: &mut Vec<PathBuf>,
    decode: impl FnOnce(&mut Decoder<'_>) -> Option<T>,
) -> Result<Old<T>> {
    if folder.join(STATE_FILE).exists() {
        remove_old(folder)?;
        return Ok(Old::Converted);
    }

    let path = folder.join(V0_STATE_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Old::Missing),
        Err(error) => return Err(error).context(ReadStateFileSnafu { path }),
    };

    if let Some(old) = decode(&mut Decoder::new(&bytes)) {
        return Ok(Old::Found(old));
    }

    let to = folder.join(UNREADABLE);
    std::fs::rename(&path, &to).context(RenameSnafu {
        from: path,
        to: &to,
    })?;
    renamed.push(to);

    Ok(Old::Missing)
}

/// Removes the `.state` file in the folder at `folder`, if there's one.
fn remove_old(folder: &Path) -> Result<()> {
    remove(&folder.join(V0_STATE_FILE))
}

/// Removes the file at `path`, if there's one.
fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(error).context(RemoveSnafu { path })
        }
        _ => Ok(()),
    }
}

/// A game's `.state` file.
struct OldGame {
    active_profile: Option<String>,
    savefile_path: Option<String>,
}

/// A profile's `.state` file.
#[derive(Default)]
struct OldProfile {
    active_save_file: Option<String>,
    entries: Vec<EntryState>,
}

/// Decodes the bincode bytes of a `.state` file. Each method returns `None`
/// if the bytes left don't hold what it decodes.
struct Decoder<'a> {
    /// The bytes not decoded yet.
    bytes: &'a [u8],
    /// How many lists of entries the one being decoded is in.
    depth: usize,
}

impl<'a> Decoder<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, depth: 0 }
    }

    fn game(&mut self) -> Option<OldGame> {
        Some(OldGame {
            active_profile: self.option(Self::string)?,
            savefile_path: self.option(Self::string)?,
        })
    }

    fn profile(&mut self) -> Option<OldProfile> {
        Some(OldProfile {
            active_save_file: self.option(Self::string)?,
            entries: self.entries()?,
        })
    }

    /// Decodes a list of entries, each with the entries listed in it.
    fn entries(&mut self) -> Option<Vec<EntryState>> {
        // An entry takes at least its name's length and its entries' option.
        const SMALLEST_ENTRY: usize = 8 + 1;

        if self.depth == MAX_DEPTH {
            return None;
        }
        self.depth += 1;

        let len = self.len(SMALLEST_ENTRY)?;
        let mut entries = Vec::with_capacity(len);
        for _ in 0..len {
            entries.push(EntryState {
                name: self.string()?,
                entries: self.option(Self::entries)?,
                ..EntryState::default()
            });
        }

        self.depth -= 1;
        Some(entries)
    }

    fn option<T>(&mut self, decode: fn(&mut Self) -> Option<T>) -> Option<Option<T>> {
        match self.take(1)? {
            [0] => Some(None),
            [1] => decode(self).map(Some),
            _ => None,
        }
    }

    fn string(&mut self) -> Option<String> {
        let len = self.len(1)?;
        String::from_utf8(self.take(len)?.to_vec()).ok()
    }

    /// Decodes the length of a sequence whose items take at least
    /// `smallest_item` bytes each, which must fit in the bytes left, so a
    /// damaged length can't make the decoder allocate more than the file's
    /// size.
    fn len(&mut self, smallest_item: usize) -> Option<usize> {
        let bytes = self.take(8)?.try_into().ok()?;
        let len = usize::try_from(u64::from_le_bytes(bytes)).ok()?;

        (len <= self.bytes.len() / smallest_item).then_some(len)
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.bytes.split_at_checked(len)?;
        self.bytes = rest;
        Some(taken)
    }
}

#[cfg(test)]
mod tests {
    use super::{Decoder, MAX_DEPTH};
    use serde::Serialize;

    #[derive(Serialize)]
    struct Profile {
        active_save_file: Option<String>,
        entries: Vec<Entry>,
    }

    #[derive(Serialize)]
    struct Entry {
        name: String,
        entries: Option<Vec<Entry>>,
    }

    fn entry(name: &str, entries: Option<Vec<Entry>>) -> Entry {
        Entry {
            name: name.to_owned(),
            entries,
        }
    }

    #[test]
    fn bytes_after_the_state_are_ignored_as_bawa_0_1_did() {
        let mut bytes = bincode::serialize(&Profile {
            active_save_file: Some("/s/g/p/f/a".to_owned()),
            entries: vec![entry("f", Some(vec![entry("a", None)])), entry("b", None)],
        })
        .unwrap();
        bytes.extend_from_slice(b"left over");

        let profile = Decoder::new(&bytes).profile().unwrap();

        assert_eq!(profile.active_save_file.as_deref(), Some("/s/g/p/f/a"));
        let names = |entries: &[super::EntryState]| {
            (entries.iter())
                .map(|entry| entry.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&profile.entries), ["f", "b"]);
        assert_eq!(names(profile.entries[0].entries.as_ref().unwrap()), ["a"]);
        assert!(profile.entries[1].entries.is_none());
    }

    #[test]
    fn a_length_longer_than_the_file_is_unreadable() {
        // No active save, then a list claiming `u64::MAX` entries, which
        // would overflow the capacity of a `Vec` if it were allocated.
        let mut bytes = vec![0];
        bytes.extend_from_slice(&u64::MAX.to_le_bytes());
        bytes.extend_from_slice(&[0; 64]);

        assert!(Decoder::new(&bytes).profile().is_none());
    }

    #[test]
    fn folders_nested_too_deeply_are_unreadable() {
        let nested = |depth: usize| {
            let mut entries = vec![entry("s", None)];
            for _ in 1..depth {
                entries = vec![entry("d", Some(entries))];
            }
            bincode::serialize(&Profile {
                active_save_file: None,
                entries,
            })
            .unwrap()
        };

        assert!(Decoder::new(&nested(MAX_DEPTH)).profile().is_some());
        assert!(Decoder::new(&nested(MAX_DEPTH + 1)).profile().is_none());
    }
}
