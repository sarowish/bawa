use crate::{
    entry::{self, Entry},
    error::{Problem, Result},
    format::{self, GameState, ProfileState, STATE_FILE, Unknown},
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
    /// The fields of the game's state file that this crate doesn't know.
    unknown: Unknown,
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

    /// Returns a game just created, with no profiles, as if it was read.
    pub(crate) fn created(name: OsString, save_file_path: PathBuf) -> Self {
        Self {
            contents: Some(GameContents {
                save_file_path: Some(save_file_path),
                active_profile: None,
                profiles: Vec::new(),
                unknown: Unknown::new(),
            }),
            ..Self::new(name)
        }
    }

    pub(crate) fn set_name(&mut self, name: OsString) {
        self.name = name;
    }

    /// The changes below are only for a game that was read.
    fn contents_mut(&mut self) -> &mut GameContents {
        self.contents.as_mut().expect("the game was read")
    }

    pub(crate) fn set_save_file_path(&mut self, path: Option<PathBuf>) {
        self.contents_mut().save_file_path = path;
    }

    pub(crate) fn set_active_profile(&mut self, id: Option<ProfileId>) {
        self.contents_mut().active_profile = id;
    }

    /// Adds `profile` in its place by name.
    pub(crate) fn add_profile(&mut self, profile: Profile) {
        let profiles = &mut self.contents_mut().profiles;
        profiles.push(profile);
        fs::sort_by_name(profiles, Profile::name);
    }

    /// Renames the profile `id` and moves it to its place by name.
    pub(crate) fn rename_profile(&mut self, id: ProfileId, name: OsString) {
        let profiles = &mut self.contents_mut().profiles;
        let profile = (profiles.iter_mut())
            .find(|profile| profile.id == id)
            .expect("the profile is in the game");
        profile.name = name;
        fs::sort_by_name(profiles, Profile::name);
    }

    /// Removes the profile `id`, which is no longer active if it was.
    pub(crate) fn remove_profile(&mut self, id: ProfileId) {
        let contents = self.contents_mut();
        let index = (contents.profiles.iter())
            .position(|profile| profile.id == id)
            .expect("the profile is in the game");
        contents.profiles.remove(index);

        if contents.active_profile == Some(id) {
            contents.active_profile = None;
        }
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

        let GameState {
            active_profile,
            save_file_path,
            unknown,
            ..
        } = state.unwrap_or_default();
        let active_profile = active_profile.and_then(|name| {
            (profiles.iter())
                .find(|profile| profile.name == *name)
                .map(|profile| profile.id)
        });

        self.contents = Some(GameContents {
            save_file_path: save_file_path.map(PathBuf::from),
            active_profile,
            profiles,
            unknown,
        });

        Ok((problem, removed))
    }

    /// Writes the game's state to its state file. `path` is the game's
    /// folder.
    pub(crate) fn write(&self, path: &Path) -> Result<()> {
        let contents = self
            .contents
            .as_ref()
            .expect("only a game that was read is written");

        // Names and paths that aren't valid UTF-8 can't be stored, and can't
        // be made active or set either.
        let active_profile = (contents.active_profile)
            .and_then(|id| contents.profiles.iter().find(|profile| profile.id == id))
            .and_then(|profile| profile.name.to_str())
            .map(str::to_owned);
        let save_file_path = (contents.save_file_path.as_deref())
            .and_then(Path::to_str)
            .map(str::to_owned);

        let state = GameState {
            active_profile,
            save_file_path,
            unknown: contents.unknown.clone(),
            ..GameState::default()
        };

        format::write(&path.join(STATE_FILE), &state)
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

    /// Returns a profile just created, with no entries, as if it was read.
    pub(crate) fn created(name: OsString, game: GameId) -> Self {
        Self {
            contents: Some(ProfileContents {
                entries: entry::empty_tree(),
                active_save: None,
            }),
            ..Self::new(name, game)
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
        let ProfileState {
            active_save,
            entries: listed,
        } = state.unwrap_or_default();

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
