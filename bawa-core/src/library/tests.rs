//! Tests of catching up with [`SaveLibrary::catch_up`], given the work
//! the watcher would hand over, so they don't wait for a real watcher.

use super::SaveLibrary;
use crate::{change::Change, error::Error, id::ProfileId, lock::LockFile, watch::Pending};
use notify_debouncer_full::notify;
use std::{fs, io, path::Path, sync::Arc, time::Duration};
use tempfile::TempDir;

/// Creates the files at `paths`, relative to `dir`, with their folders.
fn files(dir: &Path, paths: &[&str]) {
    for path in paths {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    }
}

/// Opens the library in `dir`, reads the game `g`, then the profiles named
/// `profiles`, and starts tracking changes.
fn open(dir: &Path, profiles: &[&str]) -> (SaveLibrary, Vec<ProfileId>) {
    let mut library = SaveLibrary::open(dir).unwrap();
    let game = library.game_by_name("g").unwrap().id();
    library.read_game(game).unwrap();

    let ids = (profiles.iter())
        .map(|name| {
            let id = (library.game(game).unwrap().profile_by_name(name))
                .unwrap()
                .id();
            library.read_profile(id).unwrap();
            id
        })
        .collect();

    library.track_changes(true);
    (library, ids)
}

/// Adds the profile `g/<profile>` to what the library reads again.
fn pend_profile(library: &SaveLibrary, profile: &str) {
    let mut work = Pending::default();
    work.profiles.insert(("g".into(), profile.into()));
    library.shared.add(work);
}

/// Returns the names of the entries added since the last call.
fn entries_added(library: &mut SaveLibrary) -> Vec<String> {
    (library.drain_changes())
        .filter_map(|change| match change {
            Change::EntryAdded(entry) => Some(entry.name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

/// Lets the library wait only briefly for the lock, so a test of a held lock
/// is quick.
fn wait_briefly(library: &mut SaveLibrary) {
    (Arc::get_mut(&mut library.lock).unwrap()).set_timeout(Duration::from_millis(50));
}

#[test]
fn a_change_in_a_read_profile_is_reported() {
    let dir = TempDir::new().unwrap();
    files(dir.path(), &["g/p/a"]);
    let (mut library, _) = open(dir.path(), &["p"]);

    files(dir.path(), &["g/p/b"]);
    pend_profile(&library, "p");
    library.catch_up().unwrap();

    assert_eq!(entries_added(&mut library), ["b"]);
}

#[test]
fn a_profile_that_was_not_read_stays_unread() {
    let dir = TempDir::new().unwrap();
    files(dir.path(), &["g/p/a", "g/q/a"]);
    let (mut library, _) = open(dir.path(), &["p"]);
    let game = library.game_by_name("g").unwrap();
    let q = game.profile_by_name("q").unwrap().id();

    files(dir.path(), &["g/q/b"]);
    pend_profile(&library, "q");
    library.catch_up().unwrap();

    assert!(matches!(library.entries(q), Err(Error::NotRead { .. })));
}

#[test]
fn a_removed_profile_is_reported_without_failing_to_read_it() {
    let dir = TempDir::new().unwrap();
    files(dir.path(), &["g/p/a", "g/q/a"]);
    let (mut library, _) = open(dir.path(), &["p"]);

    // Removing a profile changes its game's folder, and the profile's own.
    fs::remove_dir_all(dir.path().join("g/p")).unwrap();
    let mut work = Pending::default();
    work.games.insert("g".into());
    work.profiles.insert(("g".into(), "p".into()));
    library.shared.add(work);
    library.catch_up().unwrap();

    let removed: Vec<_> = (library.drain_changes())
        .filter_map(|change| match change {
            Change::ProfileRemoved(profile) => Some(profile.name),
            _ => None,
        })
        .collect();
    assert_eq!(removed, ["p"]);
}

#[test]
fn nothing_to_catch_up_on_takes_no_lock() {
    let dir = TempDir::new().unwrap();
    let mut library = SaveLibrary::open(dir.path()).unwrap();
    wait_briefly(&mut library);

    let other = LockFile::open(dir.path()).unwrap();
    let guard = other.lock().unwrap();
    // Locking support depends on the file system the test runs on.
    if !guard.is_locked() {
        return;
    }

    library.catch_up().unwrap();
}

#[test]
fn changes_are_kept_while_another_process_holds_the_lock() {
    let dir = TempDir::new().unwrap();
    files(dir.path(), &["g/p/a"]);
    let (mut library, _) = open(dir.path(), &["p"]);
    wait_briefly(&mut library);

    let other = LockFile::open(dir.path()).unwrap();
    let guard = other.lock().unwrap();
    if !guard.is_locked() {
        return;
    }

    files(dir.path(), &["g/p/b"]);
    pend_profile(&library, "p");
    assert!(matches!(library.catch_up(), Err(Error::Busy)));

    drop(guard);
    library.catch_up().unwrap();
    assert_eq!(entries_added(&mut library), ["b"]);
}

#[cfg(unix)]
#[test]
fn a_profile_that_cannot_be_read_fails_alone_and_is_not_retried() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new().unwrap();
    files(dir.path(), &["g/p/a", "g/q/a"]);
    let (mut library, _) = open(dir.path(), &["p", "q"]);

    let p = dir.path().join("g/p");
    fs::set_permissions(&p, fs::Permissions::from_mode(0o000)).unwrap();
    let readable = fs::read_dir(&p).is_ok();
    // Restores the permissions, so the folder can be removed.
    let restore = || fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    // Permissions don't keep root from reading.
    if readable {
        restore();
        return;
    }

    files(dir.path(), &["g/q/b"]);
    pend_profile(&library, "p");
    pend_profile(&library, "q");
    let result = library.catch_up();
    restore();

    let Err(Error::CatchUpFailed { failed }) = result else {
        panic!("expected CatchUpFailed, got {result:?}");
    };
    assert!(
        matches!(&failed[..], [Error::ReadFolder { path, .. }] if path == &p),
        "{failed:?}"
    );
    assert_eq!(entries_added(&mut library), ["b"]);

    library.catch_up().unwrap();
}

#[test]
fn errors_of_the_watcher_are_returned_after_reading_everything_again() {
    let dir = TempDir::new().unwrap();
    files(dir.path(), &["g/p/a"]);
    let (mut library, _) = open(dir.path(), &["p"]);

    files(dir.path(), &["g/p/b"]);
    let error = notify::Error::new(notify::ErrorKind::MaxFilesWatch);
    library.shared.handle(dir.path(), Err(vec![error]));
    let result = library.catch_up();

    let Err(Error::CatchUpFailed { failed }) = result else {
        panic!("expected CatchUpFailed, got {result:?}");
    };
    assert!(
        matches!(
            &failed[..],
            [Error::Watch { source, .. }] if source.kind() == io::ErrorKind::QuotaExceeded
        ),
        "{failed:?}"
    );
    assert_eq!(entries_added(&mut library), ["b"]);
}
