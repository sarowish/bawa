use crate::{
    entry::{self, Entry},
    error::{Problem, Result},
    format::{self, GameState, ProfileState, STATE_FILE},
    fs,
    id::{GameId, ProfileId},
    tree::{NodeId, Tree},
};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

/// A game: a folder in the state directory, holding the game's profiles.
#[derive(Debug)]
pub struct Game {
    id: GameId,
    name: OsString,
    /// `None` until the game is read.
    contents: Option<GameContents>,
}

#[derive(Debug)]
struct GameContents {
    save_file_path: Option<PathBuf>,
    active_profile: Option<ProfileId>,
    profiles: Vec<Profile>,
}

impl Game {
    pub(crate) fn new(name: OsString) -> Self {
        Self {
            id: GameId::new(),
            name,
            contents: None,
        }
    }

    pub fn id(&self) -> GameId {
        self.id
    }

    /// The name of the game's folder.
    pub fn name(&self) -> &OsStr {
        &self.name
    }

    /// Where the game reads its save file from. `None` until the game is
    /// read, or if it was never set.
    pub fn save_file_path(&self) -> Option<&Path> {
        self.contents.as_ref()?.save_file_path.as_deref()
    }

    /// `None` until the game is read. or if no profile is active.
    pub fn active_profile(&self) -> Option<ProfileId> {
        self.contents.as_ref()?.active_profile
    }

    /// The game's profiles, sorted by name. `None` until the game is read.
    pub fn profiles(&self) -> Option<impl Iterator<Item = &Profile>> {
        Some(self.contents.as_ref()?.profiles.iter())
    }

    /// Returns the profile with the given name, or `None` if there's no such
    /// profile or the game wasn't read.
    pub fn profile_by_name(&self, name: impl AsRef<OsStr>) -> Option<&Profile> {
        self.profiles()?
            .find(|profile| profile.name == name.as_ref())
    }

    pub(crate) fn find_profile_mut(&mut self, id: ProfileId) -> Option<&mut Profile> {
        (self.contents.as_mut()?.profiles.iter_mut()).find(|profile| profile.id == id)
    }

    /// Reads the game's state and lists its profiles, or does both again.
    /// `path` is the game's folder.
    ///
    /// Reading again keeps the profiles that are still there as they were,
    /// read or not, and adds the new ones unread.
    ///
    /// Returns the problem found with the game's state file, if any, and the
    /// names of the profiles that are gone. Returns an error, and leaves the
    /// game as it was, if the folder can't be listed.
    pub(crate) fn read(&mut self, path: &Path) -> Result<(Option<Problem>, Vec<OsString>)> {
        let (state, problem) = format::read_or_problem::<GameState>(path.join(STATE_FILE));
        let mut folders = fs::read_folder(path)?;
        folders.retain(|item| item.is_folder);
        fs::sort_by_name(&mut folders, |item| &item.name);

        let previous = self.contents.take().map(|contents| contents.profiles);
        let (profiles, removed) = keep_by_name(
            previous.unwrap_or_default(),
            folders.into_iter().map(|item| item.name),
            Profile::name,
            |name| Profile::new(name, self.id),
        );

        let (active_profile, save_file_path) = state.map_or((None, None), |state| {
            (state.active_profile, state.save_file_path)
        });
        let active_profile = active_profile.and_then(|name| {
            (profiles.iter())
                .find(|profile| profile.name == *name)
                .map(|profile| profile.id)
        });

        self.contents = Some(GameContents {
            save_file_path,
            active_profile,
            profiles,
        });

        Ok((problem, removed))
    }
}

/// Returns a list with an item for each of `names`, in their order: the item
/// of `previous` with that name, or a new one made by `new`. Also returns the
/// names of the items of `previous` that aren't on the list.
///
/// This is how games and profiles are kept when read again: their folders
/// hold nothing else that identifies them.
pub(crate) fn keep_by_name<T>(
    previous: Vec<T>,
    names: impl IntoIterator<Item = OsString>,
    name: impl Fn(&T) -> &OsStr,
    mut new: impl FnMut(OsString) -> T,
) -> (Vec<T>, Vec<OsString>) {
    let mut previous = (previous.into_iter())
        .map(|item| (name(&item).to_owned(), item))
        .collect::<HashMap<_, _>>();

    let items = (names.into_iter())
        .map(|name| previous.remove(&name).unwrap_or_else(|| new(name)))
        .collect();

    (items, previous.into_keys().collect())
}

/// A profile: a folder in a game's folder, holding save files and folders
/// of them, called entries.
#[derive(Debug)]
pub struct Profile {
    id: ProfileId,
    game: GameId,
    name: OsString,
    /// `None` until the profile is read.
    contents: Option<ProfileContents>,
}

#[derive(Debug)]
pub(crate) struct ProfileContents {
    pub entries: Tree<Entry>,
    pub active_save: Option<NodeId>,
}

impl Profile {
    fn new(name: OsString, game: GameId) -> Self {
        Self {
            id: ProfileId::new(),
            game,
            name,
            contents: None,
        }
    }

    pub fn id(&self) -> ProfileId {
        self.id
    }

    /// The game the profile belongs to.
    pub fn game(&self) -> GameId {
        self.game
    }

    /// The name of the profile's folder.
    pub fn name(&self) -> &OsStr {
        &self.name
    }

    /// Returns `true` once the profile's entries are read.
    pub fn is_read(&self) -> bool {
        self.contents.is_some()
    }

    pub(crate) fn contents(&self) -> Option<&ProfileContents> {
        self.contents.as_ref()
    }

    /// Reads the profile's state and entries, or reads them again. `path` is
    /// the profile's folder.
    ///
    /// Reading again keeps the ids of the entries that are still there, as
    /// described by [`entry::merge`].
    ///
    /// If the state file can't be used, the entries are sorted by name, and
    /// no save is active. Returns the problem found with the state file, if
    /// any. Returns an error, and leaves the profile as it was, if a folder
    /// can't be read.
    pub(crate) fn read(&mut self, path: &Path) -> Result<Option<Problem>> {
        let (state, problem) = format::read_or_problem::<ProfileState>(path.join(STATE_FILE));
        let (active_save, listed) =
            state.map_or((None, None), |state| (state.active_save, state.entries));

        let fresh = entry::read_tree(path, listed.unwrap_or_default())?;

        let entries = match self.contents.take() {
            Some(ProfileContents { mut entries, .. }) => {
                entry::merge(&mut entries, fresh);
                entries
            }
            None => fresh,
        };
        let active_save = active_save.and_then(|path| entry::find_by_path(&entries, &path));

        self.contents = Some(ProfileContents {
            entries,
            active_save,
        });

        Ok(problem)
    }
}
