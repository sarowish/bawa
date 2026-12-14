//! Watching a state directory for changes other processes make.
//!
//! The watcher runs on a thread of its own. It turns each batch of events
//! into pending work, which says what was renamed and what to read again,
//! and wakes the frontend, which then calls
//! [`SaveLibrary::catch_up`](crate::SaveLibrary::catch_up) to do that work on
//! the thread that owns the library.

use crate::{
    error::{Error, WatchSnafu},
    format::{LOAD_RECORD, STATE_FILE},
    fs::is_hidden,
};
use notify_debouncer_full::{
    DebounceEventResult, DebouncedEvent, Debouncer, RecommendedCache, new_debouncer,
    notify::{
        self, EventKind, RecommendedWatcher, RecursiveMode,
        event::{ModifyKind, RenameMode},
    },
};
use snafu::IntoError;
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fmt, io, mem,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

/// How long the watcher waits for events to stop coming before handing them
/// over, so a burst of changes is read once. Outside changes reach the
/// frontend after about this long; the library's own changes are applied at
/// once.
const DEBOUNCE: Duration = Duration::from_millis(200);

/// The most games, profiles and renames the pending work names. Past that,
/// it asks to read everything again instead, and drops the renames that
/// don't fit, so its memory stays bounded however far the frontend falls
/// behind.
const MAX_PENDING: usize = 10_000;

/// How many errors from the watcher the pending work keeps. A flood of them
/// usually has one cause.
const MAX_ERRORS: usize = 16;

/// The watcher of a state directory, stopped when dropped.
pub(crate) type Watcher = Debouncer<RecommendedWatcher, RecommendedCache>;

/// Starts watching the state directory at `root` and everything in it,
/// handing each batch of events to `shared`.
///
/// `root` should be canonical: some systems report canonical paths, and
/// events are matched against `root`.
pub(crate) fn watch(root: &Path, shared: &Arc<Shared>) -> Result<Watcher, Error> {
    let handler_root = root.to_owned();
    let handler_shared = Arc::clone(shared);

    // `new_debouncer` leaves out access events, which reading files causes.
    // A custom `notify::Config` would have to leave them out too, with
    // `EventKindMask::CORE`.
    let mut watcher = new_debouncer(DEBOUNCE, None, move |result| {
        handler_shared.handle(&handler_root, result);
    })
    .map_err(|error| watch_error(error, root))?;

    watcher
        .watch(root, RecursiveMode::Recursive)
        .map_err(|error| watch_error(error, root))?;

    Ok(watcher)
}

/// What a library shares with the thread of its watcher.
pub(crate) struct Shared {
    queue: Mutex<Queue>,
    /// Called when work becomes pending. It has a lock of its own, so the
    /// queue is never locked while it runs.
    wake: Mutex<Option<Box<dyn FnMut() + Send>>>,
}

#[derive(Debug)]
struct Queue {
    pending: Pending,
    /// `wake` was called, and the work hasn't been taken since. Until it is,
    /// more work doesn't call `wake` again.
    notified: bool,
}

impl Shared {
    pub fn new() -> Self {
        Self {
            queue: Mutex::new(Queue {
                pending: Pending::default(),
                notified: false,
            }),
            wake: Mutex::new(None),
        }
    }

    /// Replaces the function called when work becomes pending.
    /// The next work added calls the new function, even if the old one was
    /// called for work that's still pending: the old one may never have run,
    /// or may belong to a frontend that stopped listening.
    pub fn set_wake(&self, wake: Box<dyn FnMut() + Send>) {
        *lock(&self.wake) = Some(wake);
        lock(&self.queue).notified = false;
    }

    /// Adds a batch of events, or of errors, from the watcher.
    pub fn handle(&self, root: &Path, result: DebounceEventResult) {
        let mut work = Pending::default();
        match result {
            Ok(events) => work.add_events(root, &events, MAX_PENDING),
            Err(errors) => work.add_errors(root, errors),
        }

        self.add(work);
    }

    /// Asks for everything to be read again.
    pub fn rescan(&self) {
        self.add(Pending {
            rescan: true,
            ..Pending::default()
        });
    }

    /// Adds `work` to the pending work, then calls `wake` if work is pending
    /// and no call is outstanding.
    pub fn add(&self, work: Pending) {
        let wake = {
            let mut queue = lock(&self.queue);
            queue.pending.merge(work, MAX_PENDING);

            let wake = !queue.notified && !queue.pending.is_empty();
            queue.notified |= wake;
            wake
        };

        if wake && let Some(wake) = lock(&self.wake).as_mut() {
            wake();
        }
    }

    /// Takes the pending work, so that work added after it calls `wake`
    /// again.
    pub fn take(&self) -> Pending {
        let mut queue = lock(&self.queue);
        queue.notified = false;
        mem::take(&mut queue.pending)
    }

    /// Takes the pending renames, and leaves the rest of the work pending.
    /// A call to `wake` for that work stays outstanding.
    pub fn take_renames(&self) -> Vec<Rename> {
        mem::take(&mut lock(&self.queue).pending.renames)
    }

    /// Puts back work that was taken but couldn't be done. Unlike
    /// [`add`](Self::add), doesn't call `wake`: the work is done with the
    /// next work added, or by the next call to
    /// [`SaveLibrary::catch_up`](crate::SaveLibrary::catch_up).
    pub fn put_back(&self, work: Pending) {
        lock(&self.queue).pending.merge(work, MAX_PENDING);
    }
}

impl fmt::Debug for Shared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shared")
            .field("queue", &self.queue)
            .finish_non_exhaustive()
    }
}

/// Locks `mutex`, even if a thread panicked while holding it: the pending
/// work is valid after any of its changes, and `wake` is the frontend's.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What to do to catch up with the changes the watcher reported: the renames
/// to apply, then what to read again.
#[derive(Debug, Default)]
pub(crate) struct Pending {
    /// Read everything again, and the load record. The other targets are
    /// left empty while it's set.
    pub rescan: bool,
    /// Read the state directory's state and list its games again.
    pub root: bool,
    /// Read these games again, by name.
    pub games: BTreeSet<OsString>,
    /// Read these profiles again, by the names of their game and their own.
    pub profiles: BTreeSet<(OsString, OsString)>,
    /// Read the load record again, to report a load another library made.
    pub load_record: bool,
    /// Renames to apply to the state files and the library, in the order
    /// they happened, so what was renamed keeps its id. They're kept while
    /// `rescan` is set.
    pub renames: Vec<Rename>,
    /// Errors the watcher ran into, which caused a rescan.
    pub errors: Vec<Error>,
}

/// A game, a profile or an entry that was renamed or moved, as the watcher
/// reported it: the names on its path in the state directory, before and
/// after.
///
/// Both paths are at the same level: two games, two profiles, or two entries,
/// which may be in different folders or profiles. No name on them is hidden.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Rename {
    pub from: Vec<OsString>,
    pub to: Vec<OsString>,
}

/// What a path in the state directory says to read again.
#[derive(Debug, PartialEq, Eq)]
enum Target {
    Rescan,
    Root,
    Game(OsString),
    Profile(OsString, OsString),
    LoadRecord,
}

impl Pending {
    pub fn is_empty(&self) -> bool {
        !self.rescan
            && !self.root
            && self.games.is_empty()
            && self.profiles.is_empty()
            && !self.load_record
            && self.renames.is_empty()
            && self.errors.is_empty()
    }

    fn set_rescan(&mut self) {
        self.rescan = true;
        self.root = false;
        self.games.clear();
        self.profiles.clear();
        self.load_record = false;
    }

    /// Adds the renames in `events`, and what their paths, in the state
    /// directory at `root`, say to read again. Asks for a rescan when the
    /// games, profiles and renames would be more than `limit`.
    fn add_events(&mut self, root: &Path, events: &[DebouncedEvent], limit: usize) {
        for event in events {
            // The renames that come after still count: a rescan reads
            // everything again, but can't tell what was renamed.
            if event.need_rescan() {
                self.set_rescan();
            }

            if let Some(rename) = rename(root, event) {
                self.add_rename(rename, limit);
            }

            // A rename has two paths, and either one may be the one that
            // counts: renaming a temporary file to `.state.json` changes a
            // state file.
            for path in &event.paths {
                if let Some(target) = target(root, path) {
                    self.add_target(target, limit);
                }
            }
        }
    }

    fn add_target(&mut self, target: Target, limit: usize) {
        if self.rescan {
            return;
        }

        match target {
            Target::Rescan => self.set_rescan(),
            Target::Root => self.root = true,
            Target::Game(name) => {
                self.games.insert(name);
            }
            Target::Profile(game, profile) => {
                self.profiles.insert((game, profile));
            }
            Target::LoadRecord => self.load_record = true,
        }

        self.check_limit(limit);
    }

    /// Adds `rename`, unless `limit` renames are pending already.
    fn add_rename(&mut self, rename: Rename, limit: usize) {
        if self.renames.len() < limit {
            self.renames.push(rename);
        }

        self.check_limit(limit);
    }

    /// Asks for a rescan if the games, profiles and renames are more than
    /// `limit`. The renames are kept, and the rescan leaves only them.
    fn check_limit(&mut self, limit: usize) {
        if self.games.len() + self.profiles.len() + self.renames.len() > limit {
            self.set_rescan();
        }
    }

    /// Adds errors the watcher ran into, for the frontend to hear about, and
    /// asks for a rescan, since events may have been lost.
    fn add_errors(&mut self, root: &Path, errors: Vec<notify::Error>) {
        self.set_rescan();

        let room = MAX_ERRORS.saturating_sub(self.errors.len());
        (self.errors).extend(
            errors
                .into_iter()
                .take(room)
                .map(|error| watch_error(error, root)),
        );
    }

    /// Adds the work in `other`, which came after this work.
    fn merge(&mut self, other: Self, limit: usize) {
        if other.rescan {
            self.set_rescan();
        }
        if other.root {
            self.add_target(Target::Root, limit);
        }
        for name in other.games {
            self.add_target(Target::Game(name), limit);
        }
        for (game, profile) in other.profiles {
            self.add_target(Target::Profile(game, profile), limit);
        }
        if other.load_record {
            self.add_target(Target::LoadRecord, limit);
        }
        for rename in other.renames {
            self.add_rename(rename, limit);
        }

        let room = MAX_ERRORS.saturating_sub(self.errors.len());
        self.errors.extend(other.errors.into_iter().take(room));
    }
}

/// Returns the rename `event` reports, if it's one whose ends the library can
/// match: a game, a profile or an entry renamed or moved to the same level.
///
/// Other renames only say what to read again, and what they renamed gets a
/// new id: a hidden file renamed over a state file, a profile moved into
/// another profile as an entry, or a rename whose other end is outside the
/// state directory, which the watcher reports as a creation or a removal.
fn rename(root: &Path, event: &DebouncedEvent) -> Option<Rename> {
    let EventKind::Modify(ModifyKind::Name(RenameMode::Both)) = event.kind else {
        return None;
    };
    let [from, to] = &event.paths[..] else {
        return None;
    };

    let visible_names = |path| {
        let names = names(root, path)?;
        let visible = !names.is_empty() && !names.iter().any(|name| is_hidden(name));
        visible.then(|| names.into_iter().map(OsStr::to_owned).collect::<Vec<_>>())
    };
    let (from, to) = (visible_names(from)?, visible_names(to)?);

    // One name is a game, two a profile, and more an entry.
    let level = |names: &[OsString]| names.len().min(3);
    (level(&from) == level(&to)).then_some(Rename { from, to })
}

/// Returns what a change at `path` says to read again, or `None` if it
/// changed nothing the library shows: a hidden file or folder, or something
/// inside one.
fn target(root: &Path, path: &Path) -> Option<Target> {
    let Some(names) = names(root, path) else {
        // The watcher only reports paths in the state directory, so the
        // path isn't understood. Reading everything again is always right.
        return Some(Target::Rescan);
    };

    if names == [OsStr::new(LOAD_RECORD)] {
        return Some(Target::LoadRecord);
    }

    // Besides the load record, the only hidden name that counts is the state
    // file of the state directory, a game or a profile.
    if let Some(i) = names.iter().position(|name| is_hidden(name)) {
        let is_state_file = i == names.len() - 1 && i < 3 && names[i] == STATE_FILE;
        if !is_state_file {
            return None;
        }
    }

    // A state file is read again with the folder it's in, and any other name
    // with the folder that lists it. Either way, the level depends only on
    // the path's length: `.state.json` and `g` belong to the state
    // directory, `g/.state.json` and `g/p` to the game `g`, and longer paths
    // to the profile `g/p`.
    Some(match names[..] {
        // The state directory itself was removed or replaced.
        [] => Target::Rescan,
        [_] => Target::Root,
        [game, _] => Target::Game(game.to_owned()),
        [game, profile, ..] => Target::Profile(game.to_owned(), profile.to_owned()),
    })
}

/// Returns the names on `path` after the state directory at `root`, or `None`
/// if `path` isn't in it, or holds something other than names, like `..`.
fn names<'a>(root: &Path, path: &'a Path) -> Option<Vec<&'a OsStr>> {
    let relative = path.strip_prefix(root).ok()?;

    (relative.components())
        .map(|component| match component {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect()
}

/// Turns an error of the watcher into one of this crate, keeping the
/// watcher's types out of the public API.
fn watch_error(error: notify::Error, root: &Path) -> Error {
    let path = (error.paths.first())
        .cloned()
        .unwrap_or_else(|| root.to_owned());

    let source = match error.kind {
        notify::ErrorKind::Io(error) => error,
        notify::ErrorKind::MaxFilesWatch => io::Error::new(
            io::ErrorKind::QuotaExceeded,
            "the system's limit on watched folders was reached",
        ),
        notify::ErrorKind::PathNotFound => io::ErrorKind::NotFound.into(),
        kind => io::Error::other(notify::Error::new(kind).to_string()),
    };

    WatchSnafu { path }.into_error(source)
}

/// Returns the canonical form of the state directory at `path`, which
/// watching needs.
pub(crate) fn canonical_root(path: &Path) -> Result<PathBuf, Error> {
    std::fs::canonicalize(path).map_err(|source| WatchSnafu { path }.into_error(source))
}

#[cfg(test)]
mod tests {
    use super::{Pending, Target, target};
    use notify_debouncer_full::{
        DebouncedEvent,
        notify::{
            Event, EventKind,
            event::{CreateKind, Flag, ModifyKind, RenameMode},
        },
    };
    use std::{
        ffi::{OsStr, OsString},
        path::Path,
        time::Instant,
    };

    const ROOT: &str = "/state";

    fn event(kind: EventKind, paths: &[&str]) -> DebouncedEvent {
        let event = (paths.iter()).fold(Event::new(kind), |event, path| {
            event.add_path(Path::new(ROOT).join(path))
        });
        DebouncedEvent::new(event, Instant::now())
    }

    fn created(path: &str) -> DebouncedEvent {
        event(EventKind::Create(CreateKind::Any), &[path])
    }

    fn renamed(from: &str, to: &str) -> DebouncedEvent {
        event(
            EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
            &[from, to],
        )
    }

    fn pending(events: &[DebouncedEvent]) -> Pending {
        let mut pending = Pending::default();
        pending.add_events(Path::new(ROOT), events, 100);
        pending
    }

    fn profiles(pending: &Pending) -> Vec<(&str, &str)> {
        (pending.profiles.iter())
            .map(|(game, profile)| (game.to_str().unwrap(), profile.to_str().unwrap()))
            .collect()
    }

    #[test]
    fn each_path_targets_the_level_that_lists_or_stores_it() {
        let target = |path: &str| target(Path::new(ROOT), &Path::new(ROOT).join(path));
        let game = || Target::Game("g".into());
        let profile = || Target::Profile("g".into(), "p".into());

        assert_eq!(target(".state.json"), Some(Target::Root));
        assert_eq!(target("g"), Some(Target::Root));
        assert_eq!(target("g/.state.json"), Some(game()));
        assert_eq!(target("g/p"), Some(game()));
        assert_eq!(target("g/p/.state.json"), Some(profile()));
        assert_eq!(target("g/p/s"), Some(profile()));
        assert_eq!(target("g/p/f/s"), Some(profile()));
    }

    /// Returns the renames in `pending`, as paths joined with `/`.
    fn renames(pending: &Pending) -> Vec<(String, String)> {
        let path = |names: &[OsString]| {
            (names.iter().map(|name| name.to_str().unwrap()))
                .collect::<Vec<_>>()
                .join("/")
        };

        (pending.renames.iter())
            .map(|rename| (path(&rename.from), path(&rename.to)))
            .collect()
    }

    fn pair(from: &str, to: &str) -> (String, String) {
        (from.to_owned(), to.to_owned())
    }

    #[test]
    fn writing_a_state_file_targets_its_folder() {
        // State files are written to a hidden temporary file first, then
        // renamed over the old one.
        let pending = pending(&[renamed("g/p/.tmp1234", "g/p/.state.json")]);

        assert_eq!(profiles(&pending), [("g", "p")]);
        assert!(!pending.root && pending.games.is_empty());
        assert_eq!(renames(&pending), []);
    }

    #[test]
    fn writing_the_load_record_targets_only_it() {
        // The load record is written like a state file.
        let pending = pending(&[renamed(".tmp1234", ".last-load.json")]);

        assert!(pending.load_record);
        assert!(!pending.root && pending.games.is_empty() && pending.profiles.is_empty());
    }

    #[test]
    fn hidden_files_and_what_is_inside_hidden_folders_target_nothing() {
        let pending = pending(&[
            created(".lock"),
            created(".tmp1234"),
            created(".hidden/g"),
            created("g/.tmp1234"),
            created("g/.hidden/p"),
            created("g/p/.tmp1234"),
            created("g/p/.hidden/s"),
            created("g/p/f/.state.json"),
            // Only the state directory has a load record.
            created("g/.last-load.json"),
            created("g/p/.last-load.json"),
        ]);

        assert!(pending.is_empty());
    }

    #[test]
    fn a_rename_at_one_level_is_kept_and_targets_both_ends() {
        let pending = pending(&[renamed("g/p/s", "g/q/f/s")]);

        assert_eq!(renames(&pending), [pair("g/p/s", "g/q/f/s")]);
        assert_eq!(profiles(&pending), [("g", "p"), ("g", "q")]);
    }

    #[test]
    fn a_rename_between_levels_only_targets_both_ends() {
        // A profile moved into another profile, where it's an entry.
        let pending = pending(&[renamed("g/q", "g/p/q")]);

        assert_eq!(renames(&pending), []);
        assert!(pending.games.contains(OsStr::new("g")));
        assert_eq!(profiles(&pending), [("g", "p")]);
    }

    #[test]
    fn paths_the_state_directory_does_not_explain_ask_for_a_rescan() {
        // The state directory itself, a path outside it, and one that leaves
        // it.
        for path in ["", "/elsewhere/g", "../elsewhere"] {
            assert!(pending(&[created(path)]).rescan, "{path:?}");
        }
    }

    #[test]
    fn a_rescan_replaces_the_other_targets_and_keeps_renames() {
        let rescan = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        let rescan = DebouncedEvent::new(rescan, Instant::now());

        let pending = pending(&[
            created("g/p/s"),
            rescan,
            created("g/q/s"),
            created("h"),
            renamed("g/p/a", "g/p/b"),
        ]);

        assert!(pending.rescan);
        assert!(!pending.root && pending.games.is_empty() && pending.profiles.is_empty());
        assert_eq!(renames(&pending), [pair("g/p/a", "g/p/b")]);
    }

    #[test]
    fn going_over_the_limit_asks_for_a_rescan_and_drops_the_renames_that_do_not_fit() {
        let mut pending = Pending::default();
        let root = Path::new(ROOT);
        // A rename, and the profile it targets.
        pending.add_events(root, &[renamed("g/p/a", "g/p/b")], 2);
        assert!(!pending.rescan);

        pending.add_events(root, &[created("g/q")], 2);
        assert!(pending.rescan);
        assert!(pending.games.is_empty() && pending.profiles.is_empty());
        assert_eq!(renames(&pending), [pair("g/p/a", "g/p/b")]);

        let more = [renamed("g/p/b", "g/p/c"), renamed("g/p/c", "g/p/d")];
        pending.add_events(root, &more, 2);
        assert_eq!(
            renames(&pending),
            [pair("g/p/a", "g/p/b"), pair("g/p/b", "g/p/c")]
        );
    }
}
