use crate::{
    entries::Entries,
    error::{CreateStateDirSnafu, IdKind, NotReadSnafu, Problem, Result, StaleIdSnafu},
    format::{self, RootState, STATE_FILE},
    fs,
    game::{Game, Profile},
    id::{GameId, ProfileId},
};
use snafu::{OptionExt, ResultExt};
use std::{ffi::OsStr, path::PathBuf};

/// The saves bawa manages: a state directory holding a folder for each game,
/// each game's folder holding a folder for each profile, and each profile's
/// folder holding save files and folders of them, called entries.
///
/// Opening a library only lists its games. A game's profiles are read with
/// [`read_game`](Self::read_game), and a profile's entries with
/// [`read_profile`](Self::read_profile), or both for the active game and
/// profile with [`read_active`](Self::read_active).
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

        let (state, problem) = format::read_or_problem::<RootState>(path.join(STATE_FILE));

        let mut folders = fs::read_folder(&path)?;
        folders.retain(|item| item.is_folder);
        fs::sort_by_name(&mut folders, |item| &item.name);

        let games = (folders.into_iter())
            .map(|item| Game::new(item.name))
            .collect::<Vec<_>>();

        let active_game = state.and_then(|state| state.active_game).and_then(|name| {
            (games.iter())
                .find(|game| game.name() == OsStr::new(&name))
                .map(Game::id)
        });

        Ok(Self {
            path,
            games,
            active_game,
            problems: problem.into_iter().collect(),
        })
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

    /// Reads the game's state and lists its profiles. Does nothing if the
    /// game was read before.
    ///
    /// Problems with the game's state file don't keep it from being read;
    /// they're listed by [`problems`](Self::problems). Returns an error, and
    /// leaves the game unread, if its folder can't be listed.
    pub fn read_game(&mut self, id: GameId) -> Result<()> {
        let game = (self.games.iter_mut())
            .find(|game| game.id() == id)
            .context(StaleIdSnafu { kind: IdKind::Game })?;

        let problem = game.read(&self.path.join(game.name()))?;
        self.problems.extend(problem);

        Ok(())
    }

    /// Reads the profile's state and entries. Does nothing if the profile was
    /// read before.
    ///
    /// Problems with the profile's state file don't keep it from being read;
    /// they're listed by [`problems`](Self::problems). Returns an error, and
    /// leaves the profile unread, if one of its folders can't be read.
    pub fn read_profile(&mut self, id: ProfileId) -> Result<()> {
        let (game_path, profile) = (self.games.iter_mut())
            .find_map(|game| {
                let path = self.path.join(game.name());
                game.find_profile_mut(id).map(|profile| (path, profile))
            })
            .context(StaleIdSnafu {
                kind: IdKind::Profile,
            })?;

        let problem = profile.read(&game_path.join(profile.name()))?;
        self.problems.extend(problem);

        Ok(())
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
