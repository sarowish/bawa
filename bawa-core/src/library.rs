use crate::{
    change::{Change, Changes, Snapshot},
    entries::Entries,
    error::{
        CreateFolderSnafu, CreateStateDirSnafu, IdKind, NameTakenSnafu, NotReadSnafu, NotUtf8Snafu,
        Problem, ProblemKind, RemoveSnafu, RenameSnafu, Result, StaleIdSnafu,
        StateNotWritableSnafu,
    },
    format::{self, RootState, STATE_FILE, Unknown},
    fs,
    game::{self, Game, Profile},
    id::{GameId, ProfileId},
    lock::{Guard, LockFile},
    validate::{validate_name, validate_save_file_path},
};
use snafu::{IntoError, OptionExt, ResultExt, ensure};
use std::{
    ffi::OsStr,
    io, mem,
    path::{Path, PathBuf},
    sync::Arc,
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
/// Operations, like [`create_game`](Self::create_game), first read again what
/// they change, so they work on what other processes left, and fail with
/// [`Error::StaleId`](crate::Error::StaleId) if it's gone. Processes using
/// this crate take turns: each reads and changes the state directory while
/// holding a lock, so none overwrites what another just wrote.
///
/// Frontends can follow every change to the library with
/// [`track_changes`](Self::track_changes).
///
/// Names starting with a dot are left out at every level.
#[derive(Debug)]
pub struct SaveLibrary {
    path: PathBuf,
    /// Shared with the guard that holds the lock while a method reads or
    /// changes the library.
    lock: Arc<LockFile>,
    games: Vec<Game>,
    active_game: Option<GameId>,
    /// The fields of the state directory's state file that this crate doesn't
    /// know.
    unknown: Unknown,
    problems: Vec<Problem>,
    changes: Changes,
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
            lock: Arc::new(LockFile::open(&path)?),
            path,
            games: Vec::new(),
            active_game: None,
            unknown: Unknown::new(),
            problems: Vec::new(),
            changes: Changes::default(),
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

    fn game_mut(&mut self, id: GameId) -> Result<&mut Game> {
        (self.games.iter_mut())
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

    /// The problems that keep the library from working as usual: most often,
    /// state files it can't use as they are, and won't write.
    pub fn problems(&self) -> &[Problem] {
        &self.problems
    }

    /// Starts or stops collecting the [`Change`]s to the library, which is off
    /// when it's opened. Stopping drops the changes not drained.
    pub fn track_changes(&mut self, track: bool) {
        self.changes.track(track);
    }

    /// Returns the changes collected since they were last drained, oldest
    /// first, and forgets them.
    pub fn drain_changes(&mut self) -> impl Iterator<Item = Change> + '_ {
        self.changes.drain()
    }

    /// Reads the state directory's state and lists its games again. Games
    /// that are still there stay as they were, read or not; new ones are
    /// added unread.
    ///
    /// Problems with the directory's state file don't keep it from being
    /// read; they're listed by [`problems`](Self::problems). Returns an error,
    /// and leaves the library as it was, if the directory can't be listed.
    pub fn read_games(&mut self) -> Result<()> {
        self.reading(Self::read_games_unlocked)
    }

    /// Reads the game's state and lists its profiles, or does both again.
    /// When read again, profiles that are still there stay as they were,
    /// read or not; new ones are added unread.
    ///
    /// Problems with the game's state file don't keep it from being read;
    /// they're listed by [`problems`](Self::problems). Returns an error, and
    /// leaves the game as it was, if its folder can't be listed.
    pub fn read_game(&mut self, id: GameId) -> Result<()> {
        self.reading(|library| library.read_game_unlocked(id))
    }

    /// Reads the profile's state and entries, or reads them again. When read
    /// again, the entries that are still there keep their ids.
    ///
    /// Problems with the profile's state file don't keep it from being read;
    /// they're listed by [`problems`](Self::problems). Returns an error, and
    /// leaves the profile as it was, if one of its folders can't be read.
    pub fn read_profile(&mut self, id: ProfileId) -> Result<()> {
        self.reading(|library| library.read_profile_unlocked(id))
    }

    /// Reads the active game, then that game's active profile, like
    /// [`read_game`](Self::read_game) and [`read_profile`](Self::read_profile).
    /// Does nothing for either if none is active.
    ///
    /// Stops at the first error and returns it. If the profile can't be read,
    /// the game stays read.
    pub fn read_active(&mut self) -> Result<()> {
        self.reading(|library| {
            let Some(game) = library.active_game else {
                return Ok(());
            };

            library.read_game_unlocked(game)?;

            if let Some(profile) = library.game(game)?.active_profile() {
                library.read_profile_unlocked(profile)?;
            }

            Ok(())
        })
    }

    /// Creates a game named `name`, whose save file is at `save_file_path`,
    /// and returns its id. The game is read, with no profiles.
    ///
    /// The path must be absolute and valid UTF-8, and can't be inside the
    /// state directory or be a folder. The file doesn't have to exist yet.
    pub fn create_game(&mut self, name: &str, save_file_path: &Path) -> Result<GameId> {
        validate_name(name)?;
        validate_save_file_path(save_file_path, &self.path)?;

        self.changing(Self::read_games_unlocked, |library| {
            let path = library.path.join(name);
            create_folder(&path)?;

            let game = Game::created(name.into(), save_file_path.to_owned());
            if let Err(error) = game.write(&path) {
                // A game without its state would keep it from being created
                // again. Only an empty folder is removed, so nothing put in it
                // meanwhile is lost.
                let _ = std::fs::remove_dir(&path);
                return Err(error);
            }

            let id = game.id();
            library.games.push(game);
            fs::sort_by_name(&mut library.games, Game::name);

            Ok(id)
        })
    }

    /// Renames the game's folder. The game keeps its id, and stays active if
    /// it was.
    pub fn rename_game(&mut self, id: GameId, name: &str) -> Result<()> {
        validate_name(name)?;

        self.changing(Self::read_games_unlocked, |library| {
            let old_name = library.game(id)?.name().to_owned();
            if old_name == name {
                return Ok(());
            }

            let is_active = library.active_game == Some(id);
            if is_active {
                library.ensure_writable(&library.path.join(STATE_FILE))?;
            }

            let (from, to) = (library.path.join(&old_name), library.path.join(name));
            rename(&from, &to)?;

            library.game_mut(id)?.set_name(name.into());
            fs::sort_by_name(&mut library.games, Game::name);
            library.move_problems(&from, &to);

            if is_active {
                library.write_root()?;
            }

            Ok(())
        })
    }

    /// Deletes the game's folder, with everything in it. If the game was
    /// active, no game is active anymore.
    ///
    /// If the folder can't be deleted completely, what's left stays, and the
    /// game is read again if it was read.
    pub fn delete_game(&mut self, id: GameId) -> Result<()> {
        self.changing(Self::read_games_unlocked, |library| {
            let game = library.game(id)?;
            let path = library.path.join(game.name());
            let was_read = game.profiles().is_some();

            let is_active = library.active_game == Some(id);
            if is_active {
                library.ensure_writable(&library.path.join(STATE_FILE))?;
            }

            if let Err(source) = std::fs::remove_dir_all(&path) {
                if was_read {
                    let _ = library.read_game_unlocked(id);
                }

                return Err(RemoveSnafu { path }.into_error(source));
            }

            let index = (library.games.iter())
                .position(|game| game.id() == id)
                .expect("the game is in the library");
            library.games.remove(index);
            library.forget_problems_in(&path);

            if is_active {
                library.active_game = None;
                library.write_root()?;
            }

            Ok(())
        })
    }

    /// Makes the game the active one.
    ///
    /// Fails with [`Error::NotUtf8`](crate::Error::NotUtf8) if the game's name
    /// isn't valid UTF-8, since it can't be stored.
    pub fn set_active_game(&mut self, id: GameId) -> Result<()> {
        self.changing(Self::read_games_unlocked, |library| {
            let name = library.game(id)?.name();
            ensure!(name.to_str().is_some(), NotUtf8Snafu { name });

            if library.active_game == Some(id) {
                return Ok(());
            }

            library.ensure_writable(&library.path.join(STATE_FILE))?;

            let previous = library.active_game.replace(id);
            library
                .write_root()
                .inspect_err(|_| library.active_game = previous)
        })
    }

    /// Sets where the game reads its save file from. The game is read if it
    /// wasn't.
    ///
    /// The path must be absolute and valid UTF-8, and can't be inside the
    /// state directory or be a folder. The file doesn't have to exist yet.
    pub fn set_save_file_path(&mut self, id: GameId, path: &Path) -> Result<()> {
        validate_save_file_path(path, &self.path)?;

        self.changing(
            |library| library.read_game_again(id),
            |library| {
                let previous = library.game(id)?.save_file_path().map(Path::to_owned);
                if previous.as_deref() == Some(path) {
                    return Ok(());
                }

                let game_path = library.path.join(library.game(id)?.name());
                library.ensure_writable(&game_path.join(STATE_FILE))?;

                let game = library.game_mut(id)?;
                game.set_save_file_path(Some(path.to_owned()));
                game.write(&game_path)
                    .inspect_err(|_| game.set_save_file_path(previous))
            },
        )
    }

    /// Creates a profile named `name` in the game, and returns its id. The
    /// game is read if it wasn't, and the profile is read, with no entries.
    pub fn create_profile(&mut self, game: GameId, name: &str) -> Result<ProfileId> {
        validate_name(name)?;

        self.changing(
            |library| library.read_game_again(game),
            |library| {
                let path = library.path.join(library.game(game)?.name()).join(name);
                create_folder(&path)?;

                let profile = Profile::created(name.into(), game);
                let id = profile.id();
                library.game_mut(game)?.add_profile(profile);

                Ok(id)
            },
        )
    }

    /// Renames the profile's folder. The profile keeps its id, and stays
    /// active if it was.
    pub fn rename_profile(&mut self, id: ProfileId, name: &str) -> Result<()> {
        validate_name(name)?;
        let game = self.profile(id)?.game();

        self.changing(
            |library| library.read_game_again(game),
            |library| {
                let old_name = library.profile(id)?.name().to_owned();
                if old_name == name {
                    return Ok(());
                }

                let game_path = library.path.join(library.game(game)?.name());
                let is_active = library.game(game)?.active_profile() == Some(id);
                if is_active {
                    library.ensure_writable(&game_path.join(STATE_FILE))?;
                }

                let (from, to) = (game_path.join(&old_name), game_path.join(name));
                rename(&from, &to)?;

                library.game_mut(game)?.rename_profile(id, name.into());
                library.move_problems(&from, &to);

                if is_active {
                    library.game(game)?.write(&game_path)?;
                }

                Ok(())
            },
        )
    }

    /// Deletes the profile's folder, with everything in it. If the profile was
    /// its game's active one, the game has no active profile anymore.
    ///
    /// If the folder can't be deleted completely, what's left stays, and the
    /// profile is read again if it was read.
    pub fn delete_profile(&mut self, id: ProfileId) -> Result<()> {
        let game = self.profile(id)?.game();

        self.changing(
            |library| library.read_game_again(game),
            |library| {
                let profile = library.profile(id)?;
                let was_read = profile.is_read();
                let game_path = library.path.join(library.game(game)?.name());
                let path = game_path.join(profile.name());

                let is_active = library.game(game)?.active_profile() == Some(id);
                if is_active {
                    library.ensure_writable(&game_path.join(STATE_FILE))?;
                }

                if let Err(source) = std::fs::remove_dir_all(&path) {
                    if was_read {
                        let _ = library.read_profile_unlocked(id);
                    }

                    return Err(RemoveSnafu { path }.into_error(source));
                }

                library.game_mut(game)?.remove_profile(id);
                library.forget_problems_in(&path);

                if is_active {
                    library.game(game)?.write(&game_path)?;
                }

                Ok(())
            },
        )
    }

    /// Makes the profile its game's active one. The game's active profile
    /// doesn't depend on which game is active.
    ///
    /// Fails with [`Error::NotUtf8`](crate::Error::NotUtf8) if the profile's
    /// name isn't valid UTF-8, since it can't be stored.
    pub fn set_active_profile(&mut self, id: ProfileId) -> Result<()> {
        let game = self.profile(id)?.game();

        self.changing(
            |library| library.read_game_again(game),
            |library| {
                let name = library.profile(id)?.name();
                ensure!(name.to_str().is_some(), NotUtf8Snafu { name });

                let previous = library.game(game)?.active_profile();
                if previous == Some(id) {
                    return Ok(());
                }

                let game_path = library.path.join(library.game(game)?.name());
                library.ensure_writable(&game_path.join(STATE_FILE))?;

                let game = library.game_mut(game)?;
                game.set_active_profile(Some(id));
                game.write(&game_path)
                    .inspect_err(|_| game.set_active_profile(previous))
            },
        )
    }

    /// Runs `read` while holding the lock for reading, and records the changes
    /// it makes.
    fn reading(&mut self, read: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let lock = Arc::clone(&self.lock);
        let guard = lock.lock_shared()?;

        let before = self.snapshot();
        self.note_locking(&guard);
        let result = read(self);
        self.record(before);

        result
    }

    /// Runs an operation while holding the lock for changing the state
    /// directory, and records the changes it makes:
    /// 1. `refresh` reads again what the operation works on, so it works on
    ///    what other processes left. The changes those processes made are
    ///    recorded first.
    /// 2. `apply` finds what it changes, failing if it's gone, and checks that
    ///    the state files it writes have no problem. Then it changes the files
    ///    and folders, the library to match, and the state files.
    fn changing<T>(
        &mut self,
        refresh: impl FnOnce(&mut Self) -> Result<()>,
        apply: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let lock = Arc::clone(&self.lock);
        let guard = lock.lock()?;

        let before = self.snapshot();
        self.note_locking(&guard);
        let refreshed = refresh(self);
        self.record(before);
        refreshed?;

        let before = self.snapshot();
        let result = apply(self);
        self.record(before);

        result
    }

    /// Returns what the library holds now, if changes are tracked.
    fn snapshot(&self) -> Option<Snapshot> {
        self.changes.is_tracking().then(|| Snapshot::take(self))
    }

    /// Records the changes made since `before`, taken by
    /// [`snapshot`](Self::snapshot).
    fn record(&mut self, before: Option<Snapshot>) {
        if let Some(before) = before {
            let after = Snapshot::take(self);
            self.changes.record(&before, &after);
        }
    }

    /// Lists a problem while the system can't lock the lock file.
    fn note_locking(&mut self, guard: &Guard<'_>) {
        let lock = Arc::clone(&self.lock);
        let problem = (!guard.is_locked()).then(|| Problem {
            file: lock.path().to_owned(),
            kind: ProblemKind::LockingUnavailable,
        });

        self.set_problem(lock.path(), problem);
    }

    fn read_games_unlocked(&mut self) -> Result<()> {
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

        let RootState {
            active_game,
            unknown,
            ..
        } = state.unwrap_or_default();
        self.unknown = unknown;
        self.active_game = active_game.and_then(|name| {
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

    fn read_game_unlocked(&mut self, id: GameId) -> Result<()> {
        let path = self.path.join(self.game(id)?.name());
        let (problem, removed) = self.game_mut(id)?.read(&path)?;

        self.set_problem(&path.join(STATE_FILE), problem);
        for name in removed {
            self.forget_problems_in(&path.join(name));
        }

        Ok(())
    }

    fn read_profile_unlocked(&mut self, id: ProfileId) -> Result<()> {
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

    /// Lists the games again, then reads the game `id` again, for an
    /// operation on the game or its profiles.
    fn read_game_again(&mut self, id: GameId) -> Result<()> {
        self.read_games_unlocked()?;
        self.read_game_unlocked(id)
    }

    /// Writes the state directory's state to its state file.
    fn write_root(&self) -> Result<()> {
        // A name that isn't valid UTF-8 can't be stored, and can't be made
        // active either.
        let active_game = (self.active_game)
            .and_then(|id| self.game(id).ok())
            .and_then(|game| game.name().to_str())
            .map(str::to_owned);

        let state = RootState {
            active_game,
            unknown: self.unknown.clone(),
            ..RootState::default()
        };

        format::write(&self.path.join(STATE_FILE), &state)
    }

    /// Fails if the state file at `file` has a problem, so it can't be
    /// written.
    fn ensure_writable(&self, file: &Path) -> Result<()> {
        ensure!(
            !self.problems.iter().any(|problem| problem.file == file),
            StateNotWritableSnafu { file }
        );

        Ok(())
    }

    /// Replaces the problem listed for the file at `file`, if any, with
    /// `problem`.
    fn set_problem(&mut self, file: &Path, problem: Option<Problem>) {
        self.problems.retain(|problem| problem.file != file);
        self.problems.extend(problem);
    }

    /// Moves the problems with the state files in the folder at `from` and its
    /// subfolders to the same places under `to`, where the folder was moved.
    fn move_problems(&mut self, from: &Path, to: &Path) {
        for problem in &mut self.problems {
            if let Ok(rest) = problem.file.strip_prefix(from) {
                problem.file = to.join(rest);
            }
        }
    }

    /// Forgets the problems with the state files in the folder at `path` and
    /// its subfolders, which are gone.
    fn forget_problems_in(&mut self, path: &Path) {
        self.problems
            .retain(|problem| !problem.file.starts_with(path));
    }
}

/// Creates a folder at `path`, failing with
/// [`Error::NameTaken`](crate::Error::NameTaken) if something is there.
fn create_folder(path: &Path) -> Result<()> {
    std::fs::create_dir(path).map_err(|source| match source.kind() {
        io::ErrorKind::AlreadyExists => NameTakenSnafu { path }.build(),
        _ => CreateFolderSnafu { path }.into_error(source),
    })
}

/// Renames the file or folder at `from` to `to`, failing with
/// [`Error::NameTaken`](crate::Error::NameTaken) if something is at `to`.
fn rename(from: &Path, to: &Path) -> Result<()> {
    fs::rename_no_replace(from, to).map_err(|source| match source.kind() {
        io::ErrorKind::AlreadyExists => NameTakenSnafu { path: to }.build(),
        _ => RenameSnafu { from, to }.into_error(source),
    })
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
