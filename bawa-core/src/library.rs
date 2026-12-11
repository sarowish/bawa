use crate::{
    entries::Entries,
    error::{CreateStateDirSnafu, IdKind, NotReadSnafu, Problem, Result, StaleIdSnafu},
    format::{self, RootState, STATE_FILE},
    fs,
    game::{self, Game, Profile},
    id::{GameId, ProfileId},
};
use snafu::{OptionExt, ResultExt};
use std::{
    ffi::OsStr,
    mem,
    path::{Path, PathBuf},
};

/// The saves bawa manages: a state directory holding a folder for each game,
/// each game's folder holding a folder for each profile, and each profile's
/// folder holding save files and folders of them, called entries.
///
/// Opening a library only lists its games, and
/// [`read_games`](Self::read_games) lists them again. A game's profiles are
/// read with [`read_game`](Self::read_game), and a profile's entries with
/// [`read_profile`](Self::read_profile), or both for the active game and
/// profile with [`read_active`](Self::read_active).
///
/// Each of these methods reads again what was read before, so the library
/// can follow changes made by other processes, and what's still there keeps
/// its id. Games and profiles are recognized by name, so a renamed one gets a
/// new id. Entries are recognized by the id stored for them in the profile's
/// state, or else by their name and folder, so an entry renamed or moved
/// without updating the profile's state, as a file manager does, gets a new
/// id too.
///
/// Names starting with a dot are left out at every level.
#[derive(Debug)]
pub struct SaveLibrary {
    path: PathBuf,
    games: Vec<Game>,
    active_game: Option<GameId>,
    problems: Vec<Problem>,
}

// A frontend may hand the library to a worker thread.
const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<SaveLibrary>();
};

impl SaveLibrary {
    /// Opens the state directory at `path`, creating it if it doesn't exist,
    /// and lists its games.
    ///
    /// Problems with the directory's state file don't keep it from opening;
    /// they're listed by [`problems`](Self::problems).
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        std::fs::create_dir_all(&path).context(CreateStateDirSnafu { path: &path })?;

        let mut library = Self {
            path,
            games: Vec::new(),
            active_game: None,
            problems: Vec::new(),
        };
        library.read_games()?;

        Ok(library)
    }

    /// The games, sorted by name.
    pub fn games(&self) -> impl Iterator<Item = &Game> {
        self.games.iter()
    }

    pub fn game(&self, id: GameId) -> Result<&Game> {
        (self.games.iter())
            .find(|game| game.id() == id)
            .context(StaleIdSnafu { kind: IdKind::Game })
    }

    pub fn game_by_name(&self, name: impl AsRef<OsStr>) -> Option<&Game> {
        self.games.iter().find(|game| game.name() == name.as_ref())
    }

    pub fn active_game(&self) -> Option<GameId> {
        self.active_game
    }

    /// Returns the profile with the given id. Only games that were read have
    /// profiles.
    pub fn profile(&self, id: ProfileId) -> Result<&Profile> {
        (self.games.iter())
            .filter_map(Game::profiles)
            .flatten()
            .find(|profile| profile.id() == id)
            .context(StaleIdSnafu {
                kind: IdKind::Profile,
            })
    }

    /// Returns the entries of a profile that was read.
    pub fn entries(&self, id: ProfileId) -> Result<Entries<'_>> {
        let profile = self.profile(id)?;
        let contents = profile.contents().context(NotReadSnafu {
            profile: profile.name(),
        })?;
        let game = self.game(profile.game())?;

        let path = self.path.join(game.name()).join(profile.name());
        Ok(Entries::new(path, profile, contents))
    }

    /// The state files the library can't use as they are, and won't write.
    pub fn problems(&self) -> &[Problem] {
        &self.problems
    }

    /// Reads the state directory's state and lists its games again. Games
    /// that are still there stay as they were, read or not; new ones are
    /// added unread.
    ///
    /// Problems with the directory's state file don't keep it from being
    /// read; they're listed by [`problems`](Self::problems). Returns an error,
    /// and leaves the library as it was, if the directory can't be listed.
    pub fn read_games(&mut self) -> Result<()> {
        let file = self.path.join(STATE_FILE);
        let (state, problem) = format::read_or_problem::<RootState>(file.clone());

        let mut folders = fs::read_folder(&self.path)?;
        folders.retain(|item| item.is_folder);
        fs::sort_by_name(&mut folders, |item| &item.name);

        let (games, removed) = game::keep_by_name(
            mem::take(&mut self.games),
            folders.into_iter().map(|item| item.name),
            Game::name,
            Game::new,
        );
        self.games = games;

        self.active_game = state.and_then(|state| state.active_game).and_then(|name| {
            (self.games.iter())
                .find(|game| game.name() == OsStr::new(&name))
                .map(Game::id)
        });

        self.set_problem(&file, problem);
        for name in removed {
            let path = self.path.join(name);
            self.forget_problems_in(&path);
        }

        Ok(())
    }

    /// Reads the game's state and lists its profiles, or does both again.
    /// When read again, profiles that are still there stay as they were,
    /// read or not; new ones are added unread.
    ///
    /// Problems with the game's state file don't keep it from being read;
    /// they're listed by [`problems`](Self::problems). Returns an error, and
    /// leaves the game as it was, if its folder can't be listed.
    pub fn read_game(&mut self, id: GameId) -> Result<()> {
        let game = (self.games.iter_mut())
            .find(|game| game.id() == id)
            .context(StaleIdSnafu { kind: IdKind::Game })?;

        let path = self.path.join(game.name());
        let (problem, removed) = game.read(&path)?;

        self.set_problem(&path.join(STATE_FILE), problem);
        for name in removed {
            self.forget_problems_in(&path.join(name));
        }

        Ok(())
    }

    /// Reads the profile's state and entries, or reads them again. When read
    /// again, the entries that are still there keep their ids.
    ///
    /// Problems with the profile's state file don't keep it from being read;
    /// they're listed by [`problems`](Self::problems). Returns an error, and
    /// leaves the profile as it was, if one of its folders can't be read.
    pub fn read_profile(&mut self, id: ProfileId) -> Result<()> {
        let (game_path, profile) = (self.games.iter_mut())
            .find_map(|game| {
                let path = self.path.join(game.name());
                game.find_profile_mut(id).map(|profile| (path, profile))
            })
            .context(StaleIdSnafu {
                kind: IdKind::Profile,
            })?;

        let path = game_path.join(profile.name());
        let problem = profile.read(&path)?;
        self.set_problem(&path.join(STATE_FILE), problem);

        Ok(())
    }

    /// Replaces the problem listed for the state file at `file`, if any, with
    /// `problem`.
    fn set_problem(&mut self, file: &Path, problem: Option<Problem>) {
        self.problems.retain(|problem| problem.file != file);
        self.problems.extend(problem);
    }

    /// Forgets the problems with the state files in the folder at `path` and
    /// its subfolders, which are gone.
    fn forget_problems_in(&mut self, path: &Path) {
        self.problems
            .retain(|problem| !problem.file.starts_with(path));
    }

    /// Reads the active game, then that game's active profile, like
    /// [`read_game`](Self::read_game) and [`read_profile`](Self::read_profile).
    /// Does nothing for either if none is active.
    ///
    /// Stops at the first error and returns it. If the profile can't be read,
    /// the game stays read.
    pub fn read_active(&mut self) -> Result<()> {
        let Some(game) = self.active_game else {
            return Ok(());
        };

        self.read_game(game)?;

        if let Some(profile) = self.game(game)?.active_profile() {
            self.read_profile(profile)?;
        }

        Ok(())
    }
}

/// Returns the state directory bawa uses unless told otherwise, or `None` if
/// the system doesn't say where it would be. The directory may not exist
/// yet; [`SaveLibrary::open`] creates it.
///
/// | System  | Directory                                                          |
/// | ------- | ------------------------------------------------------------------ |
/// | Linux   | `$XDG_STATE_HOME/bawa` or `~/.local/state/bawa`, else the data dir |
/// | macOS   | `~/Library/Application Support/bawa`                               |
/// | Windows | `%APPDATA%\bawa`                                                   |
/// | Others  | `$XDG_DATA_HOME/bawa` or `~/.local/share/bawa`                     |
pub fn default_state_dir() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    let dir = dirs::state_dir().or_else(dirs::data_dir);

    #[cfg(not(target_os = "linux"))]
    let dir = dirs::data_dir();

    // Not the crate's name: bawa and every app using this crate share the
    // same directory.
    dir.map(|dir| dir.join("bawa"))
}
