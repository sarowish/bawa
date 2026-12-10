use crate::{
    entry::{self, Entry},
    error::{Problem, Result},
    format::{self, GameState, ProfileState, STATE_FILE},
    fs,
    id::{GameId, ProfileId},
    tree::{NodeId, Tree},
};
use std::{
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

    pub(crate) fn is_read(&self) -> bool {
        self.contents.is_some()
    }

    pub(crate) fn find_profile_mut(&mut self, id: ProfileId) -> Option<&mut Profile> {
        (self.contents.as_mut()?.profiles.iter_mut()).find(|profile| profile.id == id)
    }

    /// Reads the game's state and lists its profiles, unless it was read
    /// before. `path` is the game's folder.
    ///
    /// Returns the problem found with the game's state file, if any. Returns
    /// an error, and leaves the game unread, if the folder can't be listed.
    pub(crate) fn read(&mut self, path: &Path) -> Result<Option<Problem>> {
        if self.is_read() {
            return Ok(None);
        }

        let (state, problem) = format::read_or_problem::<GameState>(path.join(STATE_FILE));
        let mut folders = fs::read_folder(path)?;
        folders.retain(|item| item.is_folder);
        fs::sort_by_name(&mut folders, |item| &item.name);

        let profiles = (folders.into_iter())
            .map(|item| Profile::new(item.name, self.id))
            .collect::<Vec<_>>();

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

        Ok(problem)
    }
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

    /// Reads the profile's state and entries, unless it was read before.
    /// `path` is the profile's folder.
    ///
    /// If the state file can't be used, the entries come in the order they're
    /// found in, and no save is active. Returns the problem found with the
    /// state file, if any. Returns an error, and leaves the profile unread,
    /// if a folder can't be read.
    pub(crate) fn read(&mut self, path: &Path) -> Result<Option<Problem>> {
        if self.is_read() {
            return Ok(None);
        }

        let (state, problem) = format::read_or_problem::<ProfileState>(path.join(STATE_FILE));
        let (active_save, listed) =
            state.map_or((None, None), |state| (state.active_save, state.entries));

        let entries = entry::read_tree(path, listed.unwrap_or_default())?;
        let active_save = active_save.and_then(|path| entry::find_by_path(&entries, &path));

        self.contents = Some(ProfileContents {
            entries,
            active_save,
        });

        Ok(problem)
    }
}
