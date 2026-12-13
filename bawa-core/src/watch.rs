//! Watching a state directory for changes other processes make.
//!
//! The watcher runs on a thread of its own. It turns each batch of events
//! into pending work, which says what to read again, and wakes the frontend,
//! which then calls [`SaveLibrary::catch_up`](crate::SaveLibrary::catch_up) to
//! do that work on the thread that owns the library.

use crate::{
    error::{Error, WatchSnafu},
    format::STATE_FILE,
    fs::is_hidden,
};
use notify_debouncer_full::{
    DebounceEventResult, DebouncedEvent, Debouncer, RecommendedCache, new_debouncer,
    notify::{self, RecommendedWatcher, RecursiveMode},
};
use snafu::IntoError;
use std::{
    collections::BTreeSet,
    ffi::OsString,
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

/// The most games and profiles the pending work names. Past that, it asks
/// to read everything again instead, so its memory stays bounded however
/// far the frontend falls behind.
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

/// What to read again to catch up with the changes the watcher reported.
#[derive(Debug, Default)]
pub(crate) struct Pending {
    /// Read everything again. The other targets are left empty while it's
    /// set.
    pub rescan: bool,
    /// Read the state directory's state and list its games again.
    pub root: bool,
    /// Read these games again, by name.
    pub games: BTreeSet<OsString>,
    /// Read these profiles again, by the names of their game and their own.
    pub profiles: BTreeSet<(OsString, OsString)>,
    /// Errors the watcher ran into, which caused a rescan.
    pub errors: Vec<Error>,
}

/// What a path in the state directory says to read again.
#[derive(Debug, PartialEq, Eq)]
enum Target {
    Rescan,
    Root,
    Game(OsString),
    Profile(OsString, OsString),
}

impl Pending {
    pub fn is_empty(&self) -> bool {
        !self.rescan
            && !self.root
            && self.games.is_empty()
            && self.profiles.is_empty()
            && self.errors.is_empty()
    }

    fn set_rescan(&mut self) {
        self.rescan = true;
        self.root = false;
        self.games.clear();
        self.profiles.clear();
    }

    /// Adds what the paths of `events`, in the state directory at `root`,
    /// say to read again. Asks for a rescan when the games and profiles to
    /// read would be more than `limit`.
    fn add_events(&mut self, root: &Path, events: &[DebouncedEvent], limit: usize) {
        for event in events {
            if event.need_rescan() {
                self.set_rescan();
                return;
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
        }

        if self.games.len() + self.profiles.len() > limit {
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

    /// Adds the work in `other`.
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

        let room = MAX_ERRORS.saturating_sub(self.errors.len());
        self.errors.extend(other.errors.into_iter().take(room));
    }
}

/// Returns what a change at `path` says to read again, or `None` if it
/// changed nothing the library shows: a hidden file or folder, or something
/// inside one.
fn target(root: &Path, path: &Path) -> Option<Target> {
    let Ok(relative) = path.strip_prefix(root) else {
        // The watcher only reports paths in the state directory, so the
        // path isn't understood. Reading everything again is always right.
        return Some(Target::Rescan);
    };

    let mut names = Vec::new();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Some(Target::Rescan);
        };
        names.push(name);
    }

    // The only hidden name that counts is the state file of the state
    // directory, a game or a profile.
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
    use std::{path::Path, time::Instant};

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

    #[test]
    fn writing_a_state_file_targets_its_folder() {
        // State files are written to a hidden temporary file first, then
        // renamed over the old one.
        let pending = pending(&[renamed("g/p/.tmp1234", "g/p/.state.json")]);

        assert_eq!(profiles(&pending), [("g", "p")]);
        assert!(!pending.root && pending.games.is_empty());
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
        ]);

        assert!(pending.is_empty());
    }

    #[test]
    fn a_rename_targets_both_ends() {
        let pending = pending(&[renamed("g/p/s", "g/q/f/s")]);

        assert_eq!(profiles(&pending), [("g", "p"), ("g", "q")]);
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
    fn a_rescan_replaces_the_other_targets() {
        let rescan = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        let rescan = DebouncedEvent::new(rescan, Instant::now());

        let pending = pending(&[created("g/p/s"), rescan, created("g/q/s"), created("h")]);

        assert!(pending.rescan);
        assert!(!pending.root && pending.games.is_empty() && pending.profiles.is_empty());
    }

    #[test]
    fn going_over_the_limit_asks_for_a_rescan() {
        let mut pending = Pending::default();
        let root = Path::new(ROOT);
        pending.add_events(root, &[created("g/p/s"), created("g/q")], 2);
        assert!(!pending.rescan);

        pending.add_events(root, &[created("g/r/s")], 2);
        assert!(pending.rescan);
        assert!(pending.games.is_empty() && pending.profiles.is_empty());
    }
}
