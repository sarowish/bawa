use crate::{
    change::{self, Change, Changes, EntryRef, LoadOrigin, Snapshot},
    entries::Entries,
    entry::{self, Entry},
    error::{
        CatchUpFailedSnafu, CopySnafu, CreateFolderSnafu, CreateStateDirSnafu, EntriesFailedSnafu,
        Error, IdKind, InvalidSaveFilePathReason, InvalidSaveFilePathSnafu, LoadNotRecordedSnafu,
        LoadSnafu, MigrateSnafu, MoveIntoItselfSnafu, NameTakenSnafu, NoSaveFilePathSnafu,
        NotAFolderSnafu, NotASaveSnafu, NotReadSnafu, NotUtf8Snafu, OtherProfileSnafu, Problem,
        ProblemKind, RemoveSnafu, RenameSnafu, Result, StaleIdSnafu, StateNotWritableSnafu,
    },
    format::{self, LoadedSave, RootState, STATE_FILE, Unknown},
    fs,
    game::{self, Game, Profile, ProfileContents},
    id::{EntryId, GameId, ProfileId, StoredEntryId},
    import::ImportOptions,
    lock::{Guard, LockFile},
    migrate_v0, patch,
    position::{Parent, Place, Position},
    tree::NodeId,
    validate::{ensure_outside_state_dir, validate_name, validate_save_file_path},
    watch::{self, Pending, Rename, Shared, Watcher},
};
use serde_json::{Map, Value};
use snafu::{IntoError, OptionExt, ResultExt, ensure};
use std::{
    collections::HashSet,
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
/// can catch up with changes made by other processes, and what's still there
/// keeps its id. Games and profiles are recognized by name, so a renamed one
/// gets a new id. Entries are recognized by the id stored for them in the
/// profile's state, or else by their name and folder, so an entry renamed or
/// moved without updating the profile's state, as a file manager does, gets a
/// new id too. Reading never writes anything.
///
/// To catch up with the changes other processes make as they happen, a
/// frontend [`watch`](Self::watch)es the library, and calls
/// [`catch_up`](Self::catch_up) when the watch says changes are waiting.
/// While it watches, what other programs rename or move keeps its id, and
/// the saves other libraries load are reported.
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
    /// The sequence of the last load record this library wrote or saw, so it
    /// reports each load another library makes once, and none of its own.
    last_load: Option<u64>,
    /// Shared with the thread of the watcher, which adds what changed.
    shared: Arc<Shared>,
    watcher: Option<Watcher>,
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
    ///
    /// A state directory written by bawa 0.1 is converted to the current
    /// format first, while holding the lock. The order of each profile's
    /// entries and the active game, profile and save are kept, and every
    /// entry gets an id. bawa 0.1 can't read the converted directory. A state
    /// file of bawa 0.1 that can't be read is renamed and listed as a
    /// [`MigrationSkipped`](ProblemKind::MigrationSkipped) problem. Fails with
    /// [`Error::Migrate`] if the conversion fails, and continues it the next
    /// time the directory is opened.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        std::fs::create_dir_all(&path).context(CreateStateDirSnafu { path: &path })?;
        // The load already recorded was made before the library opened, so
        // catching up doesn't report it.
        let last_load = format::read_load_record(&path).map(|record| record.sequence);

        let mut library = Self {
            lock: Arc::new(LockFile::open(&path)?),
            path,
            games: Vec::new(),
            active_game: None,
            unknown: Unknown::new(),
            problems: Vec::new(),
            changes: Changes::default(),
            last_load,
            shared: Arc::new(Shared::new()),
            watcher: None,
        };
        library.convert_v0()?;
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
        find_profile(self.profile_game(id)?, id)
    }

    /// Returns the game of the profile `id`, failing as if the profile were
    /// gone if the game is.
    fn profile_game(&self, id: ProfileId) -> Result<&Game> {
        (self.games.iter())
            .find(|game| game.id() == id.game())
            .context(StaleIdSnafu {
                kind: IdKind::Profile,
            })
    }

    /// Returns the entries of a profile that was read.
    pub fn entries(&self, id: ProfileId) -> Result<Entries<'_>> {
        let game = self.profile_game(id)?;
        let profile = find_profile(game, id)?;
        let contents = profile.contents().context(NotReadSnafu {
            profile: profile.name(),
        })?;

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

    /// Starts watching the state directory, so the library can catch up with
    /// the changes other processes make to it. Replaces the watch started
    /// before, if any; if the new one can't start, the old one keeps running.
    ///
    /// The watch runs on a thread of its own. When changes are waiting, it
    /// calls `wake`, and the frontend then calls [`catch_up`](Self::catch_up)
    /// on the thread that owns the library. `wake` isn't called again until
    /// `catch_up` takes the changes. It runs on the watch's thread, so it
    /// should only send a message or set a flag, and must not block. It may
    /// be called once more after the watch is replaced or the library is
    /// dropped.
    ///
    /// Changes made before the watch started are caught up with too: `wake`
    /// is called right away, and the first `catch_up` reads again everything
    /// that was read. But what was renamed or moved before it started gets a
    /// new id.
    pub fn watch(&mut self, wake: impl FnMut() + Send + 'static) -> Result<()> {
        let root = watch::canonical_root(&self.path)?;
        let watcher = watch::watch(&root, &self.shared)?;

        self.shared.set_wake(Box::new(wake));
        // Dropping the old watcher stops it, without waiting for its thread.
        self.watcher = Some(watcher);
        self.shared.rescan();

        Ok(())
    }

    /// Catches up with the changes the watch found since the last call: reads
    /// again what changed, among what was read, and reports the changes like
    /// reading does. Does nothing if no changes are waiting.
    ///
    /// A game, profile or entry another program renamed or moved keeps its
    /// id, and stays active if it was, as when the library renames it. For
    /// that, the state files that list it or name it active are updated to
    /// its new path first. An entry moved to another profile gets a new id in
    /// the library, but keeps what its old profile's state stored for it, and
    /// is no longer active there. Nothing else is written, and each update is
    /// written once, so catching up doesn't keep causing changes to catch up
    /// with.
    ///
    /// Some renames still give what was renamed a new id, as reading again
    /// does: all of them on BSDs other than macOS, where the watch can't tell
    /// where something was renamed to, and possibly an entry renamed together
    /// with its profile or game, before the watch reported either.
    ///
    /// A save another library loaded, in this process or another one, is
    /// reported after the changes found by reading again, as
    /// [`Change::SaveLoaded`](crate::Change::SaveLoaded) with
    /// [`LoadOrigin::Observed`](crate::LoadOrigin::Observed). The state
    /// directory only records the last load, so only the last one since the
    /// last call is reported, and only if its profile was read and the save
    /// is still there: found by its stored id, or, if it had none, at the path
    /// it was loaded from. Loads made before the library was opened aren't
    /// reported. In the rare case that the record was removed,
    /// and the loads made since brought its count back to where this library
    /// last saw it, the last of them isn't reported either.
    ///
    /// If something can't be read, or a state file can't be updated, the rest
    /// is still caught up with, and the errors are returned together in
    /// [`Error::CatchUpFailed`](crate::Error::CatchUpFailed). What couldn't be
    /// read is read again when it changes next; what was renamed but couldn't
    /// be updated gets a new id. Errors the watch ran into are returned there
    /// too, after everything was read again in case it missed changes. If
    /// another process keeps the state directory locked for too long, fails
    /// with [`Error::Busy`](crate::Error::Busy) and keeps the changes for the
    /// next call.
    pub fn catch_up(&mut self) -> Result<()> {
        let pending = self.shared.take();
        if pending.is_empty() {
            return Ok(());
        }

        // Updating state files for renames needs the lock for changing the
        // state directory; reading again only needs it for reading.
        let exclusive = !pending.renames.is_empty();
        let check_load = pending.rescan || pending.load_record;

        // Taken only once the state directory's lock is held. If the lock
        // can't be taken, the work is still here to be put back.
        let mut pending = Some(pending);
        let mut loaded = None;
        let result = self.locked(exclusive, |library| {
            let result = library.catch_up_unlocked(pending.take().expect("taken once"));
            if check_load {
                loaded = library.observed_load();
            }
            result
        });

        if let Some(pending) = pending {
            self.shared.put_back(pending);
        }

        // Reported after the changes reading again found, which the load may
        // have made, like making the save active.
        if let Some(save) = loaded {
            self.changes.push(Change::SaveLoaded {
                save,
                origin: LoadOrigin::Observed,
            });
        }

        result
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

                let game_path = library.game_path(id)?;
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
                let path = library.game_path(game)?.join(name);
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

                let game_path = library.game_path(game)?;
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
                let game_path = library.game_path(game)?;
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

                let game_path = library.game_path(game)?;
                library.ensure_writable(&game_path.join(STATE_FILE))?;

                let game = library.game_mut(game)?;
                game.set_active_profile(Some(id));
                game.write(&game_path)
                    .inspect_err(|_| game.set_active_profile(previous))
            },
        )
    }

    /// Creates a folder named `name` at `at`, and returns its id. The profile
    /// is read if it wasn't.
    pub fn create_folder(&mut self, at: Position, name: &str) -> Result<EntryId> {
        validate_name(name)?;
        let profile = at.profile();
        let game = self.profile(profile)?.game();

        self.changing(
            |library| library.read_profile_again(profile, game),
            |library| {
                let path = library.profile_path(profile)?;
                let place = find_place(library.contents(profile)?, &path, at)?;
                library.ensure_writable(&path.join(STATE_FILE))?;

                let contents = library.contents_mut(profile)?;
                let entries = &mut contents.entries;
                let parent = place.parent(entries);
                create_folder(&entry::path(entries, parent, &path).join(name))?;

                let node = entries.append_value(parent, Entry::new(name.into(), true));
                place.put(entries, node);
                contents.write(&path)?;

                Ok(EntryId::new(profile, node))
            },
        )
    }

    /// Renames the entry. It keeps its id, and the profile's active save stays
    /// active, whether it's the entry or inside it.
    pub fn rename_entry(&mut self, id: EntryId, name: &str) -> Result<()> {
        validate_name(name)?;
        let profile = id.profile();
        let game = self.profile(profile)?.game();

        self.changing(
            |library| library.read_profile_again(profile, game),
            |library| {
                let path = library.profile_path(profile)?;
                let contents = library.contents(profile)?;
                let node = find_entry(contents, id)?;
                if contents.entries[node].name() == name {
                    return Ok(());
                }

                library.ensure_writable(&path.join(STATE_FILE))?;

                let from = entry::path(&contents.entries, node, &path);
                rename(&from, &from.with_file_name(name))?;

                let contents = library.contents_mut(profile)?;
                let entry = (contents.entries.get_mut(node)).expect("the entry is in the profile");
                entry.set_name(name.into());
                contents.write(&path)
            },
        )
    }

    /// Moves the entries to `to`, in the order they have in their profile,
    /// whatever their order here. They keep their ids, and the profile's
    /// active save stays active.
    ///
    /// An entry inside a folder that's also moved goes with the folder. If
    /// `to` is before or after one of the entries, that entry stays where it
    /// is, and the others gather around it in their order: the ones that come
    /// before it go right before it, and the others right after it.
    ///
    /// Fails before moving anything if the entry or folder `to` names is gone,
    /// or if it names a save as the folder to move into. Otherwise, an entry
    /// that can't be moved is skipped, and the others are moved; then the
    /// method fails with [`Error::EntriesFailed`](crate::Error::EntriesFailed),
    /// listing why each entry skipped couldn't be moved. Entries can only be
    /// moved inside their profile.
    pub fn move_entries(
        &mut self,
        ids: impl IntoIterator<Item = EntryId>,
        to: Position,
    ) -> Result<()> {
        let ids = unique(ids);
        if ids.is_empty() {
            return Ok(());
        }

        let profile = to.profile();
        let game = self.profile(profile)?.game();

        self.changing(
            |library| library.read_profile_again(profile, game),
            |library| {
                let path = library.profile_path(profile)?;
                let contents = library.contents(profile)?;
                let mut place = find_place(contents, &path, to)?;
                library.ensure_writable(&path.join(STATE_FILE))?;

                let (ours, others) =
                    (ids.into_iter()).partition::<Vec<_>, _>(|id| id.profile() == profile);
                let mut failed = (others.into_iter())
                    .map(|id| (id, OtherProfileSnafu.build()))
                    .collect::<Vec<_>>();
                let nodes = select_entries(contents, ours, &mut failed);

                let contents = library.contents_mut(profile)?;
                let entries = &mut contents.entries;
                let parent = place.parent(entries);
                let parent_path = entry::path(entries, parent, &path);
                let mut moved = false;

                // An anchor that's moved too stays put: the entries before it
                // go before it, and the ones after it, after it.
                let anchor = place.anchor().filter(|anchor| nodes.contains(anchor));
                if let Some(anchor) = anchor {
                    place = Place::Before(anchor);
                }

                for node in nodes {
                    if Some(node) == anchor {
                        place = Place::After(node);
                        continue;
                    }

                    let id = EntryId::new(profile, node);
                    if node == parent || entries.ancestors(parent).any(|folder| folder == node) {
                        let path = entry::path(entries, node, &path);
                        failed.push((id, MoveIntoItselfSnafu { path }.build()));
                        continue;
                    }

                    if entries[node].parent() != Some(parent) {
                        let from = entry::path(entries, node, &path);
                        if let Err(error) = rename(&from, &parent_path.join(entries[node].name())) {
                            failed.push((id, error));
                            continue;
                        }
                    }

                    place = place.put(entries, node);
                    moved = true;
                }

                if moved {
                    contents.write(&path)?;
                }

                entries_failed(failed)
            },
        )
    }

    /// Deletes the entries, with everything in the folders among them. If the
    /// active save of their profile is deleted, the profile has no active save
    /// anymore. The entries can be in different profiles.
    ///
    /// Fails before deleting anything if the state file of one of the profiles
    /// has a problem. Otherwise, an entry that can't be deleted is skipped,
    /// and the others are deleted; then the method fails with
    /// [`Error::EntriesFailed`](crate::Error::EntriesFailed), listing why
    /// each entry skipped couldn't be deleted. What's left of a folder that
    /// couldn't be deleted completely stays.
    pub fn delete_entries(&mut self, ids: impl IntoIterator<Item = EntryId>) -> Result<()> {
        let ids = unique(ids);
        if ids.is_empty() {
            return Ok(());
        }

        // The profiles of the entries, and their games. The entries of a
        // profile that's already gone fail as stale.
        let (mut profiles, mut games) = (Vec::new(), Vec::new());
        for id in &ids {
            let Ok(profile) = self.profile(id.profile()) else {
                continue;
            };

            if !profiles.contains(&profile.id()) {
                profiles.push(profile.id());
            }
            if !games.contains(&profile.game()) {
                games.push(profile.game());
            }
        }

        self.changing(
            |library| {
                library.read_games_unlocked()?;
                for &game in &games {
                    if library.game(game).is_ok() {
                        library.read_game_unlocked(game)?;
                    }
                }
                for &profile in &profiles {
                    if library.profile(profile).is_ok() {
                        library.read_profile_unlocked(profile)?;
                    }
                }

                Ok(())
            },
            |library| {
                let profiles = (profiles.iter().copied())
                    .filter(|profile| library.profile(*profile).is_ok())
                    .collect::<Vec<_>>();
                for &profile in &profiles {
                    library.ensure_writable(&library.profile_path(profile)?.join(STATE_FILE))?;
                }

                let (ours, gone) =
                    (ids.into_iter()).partition::<Vec<_>, _>(|id| profiles.contains(&id.profile()));
                let stale = || StaleIdSnafu {
                    kind: IdKind::Entry,
                };
                let mut failed = (gone.into_iter())
                    .map(|id| (id, stale().build()))
                    .collect::<Vec<_>>();

                for profile in profiles {
                    let ids = (ours.iter().copied()).filter(|id| id.profile() == profile);
                    library.delete_in_profile(profile, ids, &mut failed)?;
                }

                entries_failed(failed)
            },
        )
    }

    /// Deletes the entries `ids` of the profile, for
    /// [`delete_entries`](Self::delete_entries), adding the ids of the
    /// entries that can't be deleted to `failed`.
    fn delete_in_profile(
        &mut self,
        profile: ProfileId,
        ids: impl IntoIterator<Item = EntryId>,
        failed: &mut Vec<(EntryId, Error)>,
    ) -> Result<()> {
        let path = self.profile_path(profile)?;
        let contents = self.contents_mut(profile)?;
        let nodes = select_entries(contents, ids, failed);
        let (mut changed, mut partly) = (false, false);

        for node in nodes {
            let entry_path = entry::path(&contents.entries, node, &path);
            let is_folder = contents.entries[node].is_folder();
            let removed = if is_folder {
                std::fs::remove_dir_all(&entry_path)
            } else {
                std::fs::remove_file(&entry_path)
            };

            match removed {
                // Already gone is as good as deleted.
                Err(source) if source.kind() != io::ErrorKind::NotFound => {
                    partly |= is_folder;
                    let error = RemoveSnafu { path: entry_path }.into_error(source);
                    failed.push((EntryId::new(profile, node), error));
                }
                _ => {
                    contents.entries.remove(node);
                    changed = true;
                }
            }
        }

        let entries = &contents.entries;
        if contents
            .active_save
            .is_some_and(|save| !entries.contains(save))
        {
            contents.active_save = None;
        }

        if changed || partly {
            contents.write(&path)?;
        }

        // The state just written still lists what was deleted from a folder
        // that couldn't be deleted completely, with ids, so reading again
        // keeps the ids of what's left.
        if partly {
            let _ = self.read_profile_unlocked(profile);
        }

        Ok(())
    }

    /// Makes the save its profile's active one, without loading it.
    ///
    /// Fails with [`Error::NotUtf8`](crate::Error::NotUtf8) if a name on the
    /// save's path isn't valid UTF-8, since it can't be stored.
    pub fn set_active_save(&mut self, id: EntryId) -> Result<()> {
        let profile = id.profile();
        let game = self.profile(profile)?.game();

        self.changing(
            |library| library.read_profile_again(profile, game),
            |library| {
                let path = library.profile_path(profile)?;
                let node = find_save(library.contents(profile)?, id, &path)?;
                library.mark_active_save(profile, node, &path)
            },
        )
    }

    /// Makes the save `node` its profile's active one, and writes the
    /// profile's state. `path` is the profile's folder.
    fn mark_active_save(&mut self, profile: ProfileId, node: NodeId, path: &Path) -> Result<()> {
        let contents = self.contents(profile)?;
        if let Some(name) = entry::non_utf8_name(&contents.entries, node) {
            return NotUtf8Snafu { name }.fail();
        }

        if contents.active_save == Some(node) {
            return Ok(());
        }

        self.ensure_writable(&path.join(STATE_FILE))?;

        let contents = self.contents_mut(profile)?;
        let previous = contents.active_save.replace(node);
        contents
            .write(path)
            .inspect_err(|_| contents.active_save = previous)
    }

    /// Changes the entry's metadata with `f`, and returns the entry's stored
    /// id, which it has from then on. See
    /// [`Entry::metadata`](crate::Entry::metadata).
    ///
    /// `f` is given the metadata as it's stored when it runs, so changes
    /// other libraries made since this one last read the profile are kept,
    /// and a change that depends on what's there, like a count, doesn't lose
    /// another library's change. It changes any number of keys in one write.
    /// It runs while the state directory is locked, so it should be quick:
    /// other libraries wait for it, and fail with
    /// [`Error::Busy`](crate::Error::Busy) if it takes too long. For the same
    /// reason, using another library inside `f` fails.
    ///
    /// Nothing is written if `f` leaves the metadata as it was and the entry
    /// already has a stored id. If `f` panics, or the state can't be written,
    /// the metadata stays as it was.
    ///
    /// Fails with [`Error::NotUtf8`](crate::Error::NotUtf8) if a name on the
    /// entry's path isn't valid UTF-8, or with
    /// [`Error::TooDeepToList`](crate::Error::TooDeepToList) if the entry is
    /// more than 32 folders deep, since the profile's state can't list it.
    pub fn update_metadata(
        &mut self,
        id: EntryId,
        f: impl FnOnce(&mut Map<String, Value>),
    ) -> Result<StoredEntryId> {
        let profile = id.profile();
        let game = self.profile(profile)?.game();

        self.changing(
            |library| library.read_profile_again(profile, game),
            |library| {
                let path = library.profile_path(profile)?;
                let contents = library.contents(profile)?;
                let node = find_entry(contents, id)?;
                entry::ensure_listable(&contents.entries, node, &path)?;

                let entry = &contents.entries[node];
                let mut metadata = entry.metadata().clone();
                f(&mut metadata);

                if let Some(stored_id) = entry.stored_id()
                    && metadata == *entry.metadata()
                {
                    return Ok(stored_id);
                }

                library.ensure_writable(&path.join(STATE_FILE))?;

                let contents = library.contents_mut(profile)?;
                let entry = (contents.entries.get_mut(node)).expect("the entry is in the profile");
                let previous = entry.replace_metadata(metadata);

                if let Err(error) = contents.write(&path) {
                    let entry =
                        (contents.entries.get_mut(node)).expect("the entry is in the profile");
                    entry.replace_metadata(previous);
                    return Err(error);
                }

                let stored_id = contents.entries[node].stored_id();
                Ok(stored_id.expect("writing the profile's state gave the entry an id"))
            },
        )
    }

    /// Copies the game's save file into the profile at `at`, and returns the
    /// new save's id. The profile is read if it wasn't. This is
    /// [`import_save_with`](Self::import_save_with) without options.
    pub fn import_save(&mut self, at: Position) -> Result<EntryId> {
        self.import_save_with(at, ImportOptions::new())
    }

    /// Copies the game's save file into the profile at `at`, as `options`
    /// say, and returns the new save's id. The profile is read if it wasn't.
    ///
    /// The save gets the name of the game's save file, or, if something in
    /// the folder has that name, the first free number before the last
    /// extension, like `ER0000 (2).sl2`. Nothing is replaced, even if another
    /// program creates a file meanwhile.
    ///
    /// If the profile's state can't be written, the copy is removed again, so
    /// an error means nothing was imported. Only if removing it fails too, or
    /// the program stops before the state is written, does the save stay, like
    /// a file another program added.
    ///
    /// With metadata, fails before copying anything if the save couldn't be
    /// listed in the profile's state, which would lose the metadata: with
    /// [`Error::NotUtf8`](crate::Error::NotUtf8) if a name on the folder's
    /// path isn't valid UTF-8, or with
    /// [`Error::TooDeepToList`](crate::Error::TooDeepToList) if the folder is
    /// 32 folders deep.
    pub fn import_save_with(&mut self, at: Position, options: ImportOptions) -> Result<EntryId> {
        let profile = at.profile();
        let game = self.profile(profile)?.game();

        self.changing(
            |library| library.read_profile_again(profile, game),
            |library| {
                let save_file = library.save_file_path(game)?;
                let Some(name) = save_file.file_name().and_then(OsStr::to_str) else {
                    let reason = InvalidSaveFilePathReason::NoFileName;
                    return InvalidSaveFilePathSnafu {
                        path: save_file,
                        reason,
                    }
                    .fail();
                };
                validate_name(name)?;

                let path = library.profile_path(profile)?;
                let place = find_place(library.contents(profile)?, &path, at)?;
                library.ensure_writable(&path.join(STATE_FILE))?;

                let contents = library.contents_mut(profile)?;
                let entries = &mut contents.entries;
                let parent = place.parent(entries);
                if !options.metadata.is_empty() {
                    entry::ensure_listable_in(entries, parent, &path)?;
                }
                let folder = entry::path(entries, parent, &path);

                let copy_failed = |error| {
                    let (from, to) = (&save_file, folder.join(name));
                    CopySnafu { from, to }.into_error(error)
                };
                let temp = fs::stage_copy(&save_file, &folder).map_err(copy_failed)?;
                let name = fs::persist_under_free_name(temp, &folder, fs::numbered_names(name))
                    .map_err(copy_failed)?;

                let mut save = Entry::new(name.clone().into(), false);
                save.replace_metadata(options.metadata);
                let node = entries.append_value(parent, save);
                place.put(entries, node);

                if let Err(error) = contents.write(&path) {
                    if std::fs::remove_file(folder.join(&name)).is_ok() {
                        contents.entries.remove(node);
                    }
                    return Err(error);
                }

                Ok(EntryId::new(profile, node))
            },
        )
    }

    /// Replaces the save's contents with the game's save file. The save keeps
    /// its id, and stays active if it was.
    ///
    /// The save is replaced as a whole: if copying fails, even in a crash, it
    /// stays as it was.
    pub fn replace_save(&mut self, id: EntryId) -> Result<()> {
        let profile = id.profile();
        let game = self.profile(profile)?.game();

        let save = self.changing(
            |library| library.read_profile_again(profile, game),
            |library| {
                let path = library.profile_path(profile)?;
                let contents = library.contents(profile)?;
                let node = find_save(contents, id, &path)?;
                let save_file = library.save_file_path(game)?;

                let target = entry::path(&contents.entries, node, &path);
                let folder = target.parent().expect("a save is in a folder");
                let copy_failed = |error| {
                    let (from, to) = (&save_file, &target);
                    CopySnafu { from, to }.into_error(error)
                };
                let temp = fs::stage_copy(&save_file, folder).map_err(copy_failed)?;
                fs::persist(temp, &target).map_err(copy_failed)?;

                Ok(change::entry_ref(&contents.entries, profile, node))
            },
        )?;

        self.changes.push(Change::SaveReplaced { save });
        Ok(())
    }

    /// Copies the save to its game's save file and, if `mark_active`, makes it
    /// its profile's active save. Then records the load in the state
    /// directory, so other libraries can report it; see
    /// [`LoadOrigin::Observed`](crate::LoadOrigin::Observed).
    ///
    /// The game's save file is written in place, so it stays the same file
    /// for the game. If writing it fails, it may be left incomplete, and the
    /// method fails with [`Error::Load`](crate::Error::Load); loading again
    /// fixes it. The game's save file path is checked again first: it can't
    /// be inside the state directory, even through symbolic links made since
    /// it was set.
    ///
    /// If the save is loaded but can't be made active, because its profile's
    /// state file has a problem or a name on its path isn't valid UTF-8, the
    /// method fails with
    /// [`Error::LoadNotRecorded`](crate::Error::LoadNotRecorded).
    pub fn load(&mut self, id: EntryId, mark_active: bool) -> Result<()> {
        let profile = id.profile();
        let game = self.profile(profile)?.game();

        let (save, marked) = self.changing(
            |library| library.read_profile_again(profile, game),
            |library| {
                let path = library.profile_path(profile)?;
                let contents = library.contents(profile)?;
                let node = find_save(contents, id, &path)?;
                let save_file = library.save_file_path(game)?;
                ensure_outside_state_dir(&save_file, &library.path)?;

                let source = entry::path(&contents.entries, node, &path);
                std::fs::copy(&source, &save_file).context(LoadSnafu { path: &save_file })?;

                let marked = if mark_active {
                    (library.mark_active_save(profile, node, &path)).context(LoadNotRecordedSnafu)
                } else {
                    Ok(())
                };
                library.record_load(profile, node);

                let entries = &library.contents(profile)?.entries;
                Ok((change::entry_ref(entries, profile, node), marked))
            },
        )?;

        self.changes.push(Change::SaveLoaded {
            save,
            origin: LoadOrigin::Local,
        });
        marked
    }

    /// Returns the path of the game's save file, failing if none is set.
    fn save_file_path(&self, id: GameId) -> Result<PathBuf> {
        let game = self.game(id)?;
        let path = game
            .save_file_path()
            .context(NoSaveFilePathSnafu { game: game.name() })?;

        Ok(path.to_owned())
    }

    /// Writes the load record for the save `node` of the profile, unless a
    /// name it holds isn't valid UTF-8, and remembers it, so catching up
    /// doesn't report it.
    fn record_load(&mut self, profile: ProfileId, node: NodeId) {
        let Ok(profile) = self.profile(profile) else {
            return;
        };
        let Ok(game) = self.game(profile.game()) else {
            return;
        };
        let entries = &(profile.contents())
            .expect("a save was loaded from the profile")
            .entries;

        let (Some(game), Some(profile), Some(save)) = (
            game.name().to_str(),
            profile.name().to_str(),
            entry::relative_path(entries, node),
        ) else {
            return;
        };
        let loaded = LoadedSave {
            game,
            profile,
            save: &save,
            id: entries[node].stored_id(),
        };

        if let Some(sequence) = format::record_load(&self.path, &loaded) {
            self.last_load = Some(sequence);
        }
    }

    /// Reads the load record, and returns the save it names if the record
    /// changed since this library last wrote or saw it, and the save is in a
    /// profile that was read. Remembers the record either way.
    ///
    /// The save is found by its stored id if the record has one, so it's
    /// found even if it was renamed or moved since it was loaded, and never
    /// confused with another save that took its place. Otherwise it's found
    /// by its path.
    fn observed_load(&mut self) -> Option<EntryRef> {
        let record = format::read_load_record(&self.path)?;
        if self.last_load == Some(record.sequence) {
            return None;
        }
        self.last_load = Some(record.sequence);

        let profile = (self.game_by_name(&record.game)?).profile_by_name(&record.profile)?;
        let entries = &profile.contents()?.entries;
        let node = match record.id {
            Some(id) => entry::find_by_stored_id(entries, id)?,
            None => entry::find_by_path(entries, &record.save)?,
        };

        entries[node]
            .is_file()
            .then(|| change::entry_ref(entries, profile.id(), node))
    }

    /// Runs `read` while holding the lock for reading, and records the changes
    /// it makes.
    fn reading(&mut self, read: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        self.locked(false, read)
    }

    /// Runs `run` while holding the lock, for changing the state directory if
    /// `exclusive`, or else for reading it, and records the changes it makes.
    fn locked(&mut self, exclusive: bool, run: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let lock = Arc::clone(&self.lock);
        let guard = if exclusive {
            lock.lock()?
        } else {
            lock.lock_shared()?
        };

        let before = self.snapshot();
        self.note_locking(&guard);
        let result = run(self);
        self.record(before);

        result
    }

    /// Runs an operation while holding the lock for changing the state
    /// directory, and records the changes it makes:
    /// 1. The renames the watch found are applied, as
    ///    [`catch_up`](Self::catch_up) does, so what the operation works on
    ///    keeps its id. Those that fail are left for `catch_up` to try again
    ///    and report.
    /// 2. `refresh` reads again what the operation works on, so it works on
    ///    what other processes left. The changes those processes made are
    ///    recorded first.
    /// 3. `apply` finds what it changes, failing if it's gone, and checks that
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
        self.apply_pending_renames();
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

    /// Converts the state directory if it's in bawa 0.1's format, as
    /// [`open`](Self::open) describes.
    fn convert_v0(&mut self) -> Result<()> {
        if !format::is_v0(&self.path) {
            return Ok(());
        }

        let lock = Arc::clone(&self.lock);
        let guard = lock.lock()?;
        self.note_locking(&guard);

        // Another process may have converted it while this one waited.
        if !format::is_v0(&self.path) {
            return Ok(());
        }

        let renamed = migrate_v0::convert(&self.path).context(MigrateSnafu)?;
        self.problems
            .extend(renamed.into_iter().map(|file| Problem {
                file,
                kind: ProblemKind::MigrationSkipped,
            }));

        Ok(())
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
        let path = self.game_path(id)?;
        let (problem, removed) = self.game_mut(id)?.read(&path)?;

        self.set_problem(&path.join(STATE_FILE), problem);
        for name in removed {
            self.forget_problems_in(&path.join(name));
        }

        Ok(())
    }

    fn read_profile_unlocked(&mut self, id: ProfileId) -> Result<()> {
        let stale = || StaleIdSnafu {
            kind: IdKind::Profile,
        };

        // Builds the profile's folder while finding it: the folder can't be
        // looked up while the profile is borrowed to be read.
        let game = (self.games.iter_mut())
            .find(|game| game.id() == id.game())
            .context(stale())?;
        let mut path = self.path.join(game.name());
        let profile = game.find_profile_mut(id).context(stale())?;
        path.push(profile.name());

        let problem = profile.read(&path)?;
        self.set_problem(&path.join(STATE_FILE), problem);

        Ok(())
    }

    /// Applies the renames in `pending`, then reads again what it names,
    /// among what was read, from the top down: a profile is looked up after
    /// its game was read again, so one that's gone is skipped instead of
    /// failing to read.
    fn catch_up_unlocked(&mut self, pending: Pending) -> Result<()> {
        let Pending {
            rescan,
            root,
            games,
            profiles,
            // Checked by `catch_up`, which reports the load last.
            load_record: _,
            renames,
            errors,
        } = pending;

        let mut failed = (self.apply_renames(renames).into_iter())
            .map(|(_, error)| error)
            .collect::<Vec<_>>();
        let mut note = |result: Result<()>| failed.extend(result.err());

        if rescan || root {
            note(self.read_games_unlocked());
        }

        let read_games: Vec<GameId> = if rescan {
            (self.games.iter())
                .filter(|game| game.is_read())
                .map(Game::id)
                .collect()
        } else {
            (games.iter())
                .filter_map(|name| self.game_by_name(name))
                .filter(|game| game.is_read())
                .map(Game::id)
                .collect()
        };
        for id in read_games {
            note(self.read_game_unlocked(id));
        }

        let read_profiles: Vec<ProfileId> = if rescan {
            (self.games.iter())
                .flat_map(|game| game.profiles().into_iter().flatten())
                .filter(|profile| profile.is_read())
                .map(Profile::id)
                .collect()
        } else {
            (profiles.iter())
                .filter_map(|(game, profile)| self.game_by_name(game)?.profile_by_name(profile))
                .filter(|profile| profile.is_read())
                .map(Profile::id)
                .collect()
        };
        for id in read_profiles {
            note(self.read_profile_unlocked(id));
        }

        failed.extend(errors);
        if failed.is_empty() {
            Ok(())
        } else {
            CatchUpFailedSnafu { failed }.fail()
        }
    }

    /// Applies the renames the watch found, for an operation, and puts back
    /// those that fail.
    fn apply_pending_renames(&mut self) {
        let renames = self.shared.take_renames();
        let failed = (self.apply_renames(renames).into_iter())
            .map(|(rename, _)| rename)
            .collect::<Vec<_>>();

        if !failed.is_empty() {
            self.shared.put_back(Pending {
                renames: failed,
                ..Pending::default()
            });
        }
    }

    /// Applies `renames` in order, so what was renamed keeps its id and stays
    /// active. Returns the renames that failed, with their errors.
    fn apply_renames(&mut self, renames: Vec<Rename>) -> Vec<(Rename, Error)> {
        let mut failed = Vec::new();
        for rename in renames {
            if let Err(error) = self.apply_rename(&rename) {
                failed.push((rename, error));
            }
        }

        failed
    }

    fn apply_rename(&mut self, rename: &Rename) -> Result<()> {
        match (&rename.from[..], &rename.to[..]) {
            ([from], [to]) => self.game_renamed(from, to),
            ([from_game, from], [to_game, to]) => {
                self.profile_renamed(from_game, from, to_game, to)
            }
            (from, to) => patch::relist_entry(&self.path, from, to),
        }
    }

    /// Renames the game `from` to `to`, keeping its id, for a rename another
    /// program made, and updates the active game if it was `from`.
    fn game_renamed(&mut self, from: &OsStr, to: &OsStr) -> Result<()> {
        let (from_path, to_path) = (self.path.join(from), self.path.join(to));
        if !patch::disk_shows_rename(&from_path, &to_path) || !to_path.is_dir() {
            return Ok(());
        }

        // A library that already has `to` renamed the game itself.
        if self.game_by_name(to).is_none()
            && let Some(game) = self.games.iter_mut().find(|game| game.name() == from)
        {
            game.set_name(to.to_owned());
            fs::sort_by_name(&mut self.games, Game::name);
            self.move_problems(&from_path, &to_path);
        }

        patch::rename_active_game(&self.path, from, Some(to))
    }

    /// Renames the profile `from` to `to`, keeping its id, for a rename
    /// another program made, and updates its game's active profile if it was
    /// `from`.
    ///
    /// A profile moved to another game gets a new id, since its id holds the
    /// id of its game, and is no longer its old game's active profile.
    fn profile_renamed(
        &mut self,
        from_game: &OsStr,
        from: &OsStr,
        to_game: &OsStr,
        to: &OsStr,
    ) -> Result<()> {
        let game_path = self.path.join(from_game);
        let (from_path, to_path) = (game_path.join(from), self.path.join(to_game).join(to));
        if !patch::disk_shows_rename(&from_path, &to_path) || !to_path.is_dir() {
            return Ok(());
        }

        if from_game != to_game {
            return patch::rename_active_profile(&game_path, from, None);
        }

        // A library that already has `to` renamed the profile itself.
        if let Some(game) = self.games.iter_mut().find(|game| game.name() == from_game)
            && game.profile_by_name(to).is_none()
            && let Some(id) = game.profile_by_name(from).map(Profile::id)
        {
            game.rename_profile(id, to.to_owned());
            self.move_problems(&from_path, &to_path);
        }

        patch::rename_active_profile(&game_path, from, Some(to))
    }

    /// Lists the games again, then reads the game `id` again, for an
    /// operation on the game or its profiles.
    fn read_game_again(&mut self, id: GameId) -> Result<()> {
        self.read_games_unlocked()?;
        self.read_game_unlocked(id)
    }

    /// Lists the games again, then reads the game `game` and its profile `id`
    /// again, for an operation on the profile's entries.
    fn read_profile_again(&mut self, id: ProfileId, game: GameId) -> Result<()> {
        self.read_game_again(game)?;
        self.read_profile_unlocked(id)
    }

    fn profile_mut(&mut self, id: ProfileId) -> Result<&mut Profile> {
        (self.games.iter_mut())
            .find(|game| game.id() == id.game())
            .and_then(|game| game.find_profile_mut(id))
            .context(StaleIdSnafu {
                kind: IdKind::Profile,
            })
    }

    /// Returns the game's folder.
    fn game_path(&self, id: GameId) -> Result<PathBuf> {
        Ok(self.path.join(self.game(id)?.name()))
    }

    /// Returns the profile's folder.
    fn profile_path(&self, id: ProfileId) -> Result<PathBuf> {
        let game = self.profile_game(id)?;
        let profile = find_profile(game, id)?;

        Ok(self.path.join(game.name()).join(profile.name()))
    }

    /// Returns the entries of a profile an operation read again.
    fn contents(&self, id: ProfileId) -> Result<&ProfileContents> {
        let profile = self.profile(id)?;
        Ok((profile.contents()).expect("the operation read the profile"))
    }

    fn contents_mut(&mut self, id: ProfileId) -> Result<&mut ProfileContents> {
        let profile = self.profile_mut(id)?;
        Ok((profile.contents_mut()).expect("the operation read the profile"))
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

/// Returns the profile `id` of its `game`, failing if it's gone or the game
/// wasn't read.
fn find_profile(game: &Game, id: ProfileId) -> Result<&Profile> {
    game.find_profile(id).context(StaleIdSnafu {
        kind: IdKind::Profile,
    })
}

/// Returns `ids` without repeats, in their order.
fn unique(ids: impl IntoIterator<Item = EntryId>) -> Vec<EntryId> {
    let mut seen = HashSet::new();
    ids.into_iter().filter(|id| seen.insert(*id)).collect()
}

/// Returns the node of the entry `id` in a profile's `contents`, failing if
/// the entry is gone.
fn find_entry(contents: &ProfileContents, id: EntryId) -> Result<NodeId> {
    let node = id.node();
    let entries = &contents.entries;
    ensure!(
        entries.contains(node) && entries.root() != Some(node),
        StaleIdSnafu {
            kind: IdKind::Entry
        }
    );

    Ok(node)
}

/// Returns the node of the save `id` in a profile's `contents`, failing if
/// it's gone or is a folder. `path` is the profile's folder.
fn find_save(contents: &ProfileContents, id: EntryId, path: &Path) -> Result<NodeId> {
    let node = find_entry(contents, id)?;
    let entries = &contents.entries;
    ensure!(
        entries[node].is_file(),
        NotASaveSnafu {
            path: entry::path(entries, node, path)
        }
    );

    Ok(node)
}

/// Finds `at` in a profile's `contents`, failing if the entry it names is
/// gone, or if it names a save as a folder. `path` is the profile's folder.
fn find_place(contents: &ProfileContents, path: &Path, at: Position) -> Result<Place> {
    let entries = &contents.entries;
    let folder = |parent| -> Result<NodeId> {
        let Parent::Folder(id) = parent else {
            return Ok(entries.root().expect("a profile's tree has a root"));
        };

        let node = find_entry(contents, id)?;
        ensure!(
            entries[node].is_folder(),
            NotAFolderSnafu {
                path: entry::path(entries, node, path)
            }
        );

        Ok(node)
    };

    Ok(match at {
        Position::First(parent) => Place::First(folder(parent)?),
        Position::Last(parent) => Place::Last(folder(parent)?),
        Position::Before(id) => Place::Before(find_entry(contents, id)?),
        Position::After(id) => Place::After(find_entry(contents, id)?),
    })
}

/// Returns the nodes of the entries `ids` in a profile's `contents`, in the
/// profile's order, leaving out the entries inside a folder that's also
/// among them. Adds the ids of the entries that are gone to `failed`.
fn select_entries(
    contents: &ProfileContents,
    ids: impl IntoIterator<Item = EntryId>,
    failed: &mut Vec<(EntryId, Error)>,
) -> Vec<NodeId> {
    let mut nodes = HashSet::new();
    for id in ids {
        match find_entry(contents, id) {
            Ok(node) => {
                nodes.insert(node);
            }
            Err(error) => failed.push((id, error)),
        }
    }

    let entries = &contents.entries;
    (entries.iter_ids())
        .filter(|node| nodes.contains(node))
        .filter(|node| {
            !entries
                .ancestors(*node)
                .any(|folder| nodes.contains(&folder))
        })
        .collect()
}

/// Returns the result of an operation on several entries: an error listing
/// the entries that `failed`, if any.
fn entries_failed(failed: Vec<(EntryId, Error)>) -> Result<()> {
    ensure!(failed.is_empty(), EntriesFailedSnafu { failed });
    Ok(())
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

#[cfg(test)]
mod tests;
