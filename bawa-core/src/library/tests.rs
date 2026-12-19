//! Tests that need the library's private parts: catching up with
//! [`SaveLibrary::catch_up`], given the work the watcher would hand over, so
//! they don't wait for a real watcher, and converting a state directory
//! while another process holds the lock.

use super::SaveLibrary;
use crate::{
    change::Change, error::Error, format::LOAD_RECORD, id::ProfileId, lock::LockFile,
    watch::Pending,
};
use crate::{
    format::STATE_FILE,
    game::{Game, Profile},
    position::{Parent, Position},
};
use notify_debouncer_full::{
    DebouncedEvent,
    notify::{
        self, Event, EventKind,
        event::{ModifyKind, RenameMode},
    },
};
use serde_json::{Value, json};
use std::{
    fs, io,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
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

/// Writes the state file of the folder at `folder`, relative to `dir`, with
/// the fields of `state`.
fn state(dir: &Path, folder: &str, mut state: Value) {
    state["version"] = json!({ "major": 1, "minor": 0 });
    fs::write(dir.join(folder).join(STATE_FILE), state.to_string()).unwrap();
}

/// Renames `from` to `to`, relative to `dir`, and hands the library the
/// rename as its watcher reports it.
fn rename(library: &SaveLibrary, dir: &Path, from: &str, to: &str) {
    fs::rename(dir.join(from), dir.join(to)).unwrap();

    let kind = EventKind::Modify(ModifyKind::Name(RenameMode::Both));
    let event = Event::new(kind)
        .add_path(dir.join(from))
        .add_path(dir.join(to));
    let event = DebouncedEvent::new(event, Instant::now());
    library.shared.handle(dir, Ok(vec![event]));
}

#[test]
fn a_game_renamed_by_another_program_keeps_its_id_and_stays_active() {
    let dir = TempDir::new().unwrap();
    files(dir.path(), &["g/p/a"]);
    state(dir.path(), "", json!({ "active_game": "g" }));
    let (mut library, profiles) = open(dir.path(), &["p"]);
    let game = library.game_by_name("g").unwrap().id();

    rename(&library, dir.path(), "g", "h");
    library.catch_up().unwrap();

    assert_eq!(library.game_by_name("h").map(Game::id), Some(game));
    assert_eq!(library.active_game(), Some(game));
    assert!(library.entries(profiles[0]).is_ok());
    let changes = library.drain_changes().collect::<Vec<_>>();
    assert!(
        matches!(&changes[..], [Change::GameRenamed { game: renamed, .. }] if renamed.id == game),
        "{changes:?}"
    );
}

#[test]
fn a_profile_renamed_by_another_program_keeps_its_id_and_stays_active() {
    let dir = TempDir::new().unwrap();
    files(dir.path(), &["g/p/a"]);
    state(dir.path(), "g", json!({ "active_profile": "p" }));
    let (mut library, profiles) = open(dir.path(), &["p"]);
    let profile = profiles[0];

    rename(&library, dir.path(), "g/p", "g/q");
    library.catch_up().unwrap();

    let game = library.game_by_name("g").unwrap();
    assert_eq!(game.profile_by_name("q").map(Profile::id), Some(profile));
    assert_eq!(game.active_profile(), Some(profile));
    assert!(library.entries(profile).is_ok());
    let changes = library.drain_changes().collect::<Vec<_>>();
    assert!(
        matches!(&changes[..], [Change::ProfileRenamed { profile: renamed, .. }] if renamed.id == profile),
        "{changes:?}"
    );
}

#[test]
fn a_profile_moved_to_another_game_is_no_longer_active_in_its_old_game() {
    let dir = TempDir::new().unwrap();
    files(dir.path(), &["g/p/a", "h/q/a"]);
    state(dir.path(), "g", json!({ "active_profile": "p" }));
    let (mut library, _) = open(dir.path(), &["p"]);
    let game = library.game_by_name("g").unwrap().id();

    rename(&library, dir.path(), "g/p", "h/p");
    library.catch_up().unwrap();

    // A new profile with the old name isn't taken for the active one.
    fs::create_dir(dir.path().join("g/p")).unwrap();
    library.read_game(game).unwrap();
    assert_eq!(library.game(game).unwrap().active_profile(), None);
}

#[test]
fn an_operation_keeps_the_id_of_an_entry_renamed_before_catching_up() {
    let dir = TempDir::new().unwrap();
    files(dir.path(), &["g/p/a"]);
    let id = "00000000-0000-0000-0000-00000000000a";
    state(
        dir.path(),
        "g/p",
        json!({ "entries": [{ "name": "a", "id": id }] }),
    );
    let (mut library, profiles) = open(dir.path(), &["p"]);
    let profile = profiles[0];
    let entry = library.entries(profile).unwrap().entry_by_path("a");

    rename(&library, dir.path(), "g/p/a", "g/p/b");
    let at = Position::Last(Parent::Profile(profile));
    library.create_folder(at, "f").unwrap();

    assert_eq!(library.entries(profile).unwrap().entry_by_path("b"), entry);
}

#[cfg(unix)]
#[test]
fn a_state_file_that_cannot_be_updated_for_a_rename_fails_alone() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new().unwrap();
    files(dir.path(), &["g/p/a"]);
    let id = "00000000-0000-0000-0000-00000000000a";
    state(
        dir.path(),
        "g/p",
        json!({ "entries": [{ "name": "a", "id": id }] }),
    );
    let (mut library, _) = open(dir.path(), &["p"]);
    let game = library.game_by_name("g").unwrap().id();

    rename(&library, dir.path(), "g/p/a", "g/p/b");
    // State files are replaced through a temporary file in their folder.
    let p = dir.path().join("g/p");
    fs::set_permissions(&p, fs::Permissions::from_mode(0o555)).unwrap();
    let restore = || fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    // Permissions don't keep root from writing.
    if fs::write(p.join("probe"), "").is_ok() {
        restore();
        return;
    }

    // The operation doesn't fail for the rename, which is left to catch up
    // with.
    let created = library.create_profile(game, "q");
    let result = library.catch_up();
    restore();
    created.unwrap();

    let Err(Error::CatchUpFailed { failed }) = result else {
        panic!("expected CatchUpFailed, got {result:?}");
    };
    assert!(
        matches!(&failed[..], [Error::WriteStateFile { path, .. }] if path == &p.join(STATE_FILE)),
        "{failed:?}"
    );
    assert_eq!(entries_added(&mut library), ["b"]);
}

/// Creates the saves at `paths`, relative to `dir`, in profiles of the game
/// `g`, whose save file is in the folder `saves`.
fn loadable(dir: &Path, saves: &Path, paths: &[&str]) {
    files(dir, paths);
    let save_file = saves.join("save");
    state(
        dir,
        "g",
        json!({ "save_file_path": save_file.to_str().unwrap() }),
    );
}

/// Loads the save at `path` in the profile, and makes it active if
/// `mark_active`.
fn load(library: &mut SaveLibrary, profile: ProfileId, path: &str, mark_active: bool) {
    let save = (library.entries(profile).unwrap())
        .entry_by_path(path)
        .unwrap();
    library.load(save, mark_active).unwrap();
}

/// Adds the load record to what the library reads again.
fn pend_load(library: &SaveLibrary) {
    library.shared.add(Pending {
        load_record: true,
        ..Pending::default()
    });
}

/// Returns the active saves and the loads reported since the last call, in
/// order, by the names of the saves.
fn loads(library: &mut SaveLibrary) -> Vec<String> {
    (library.drain_changes())
        .filter_map(|change| match change {
            Change::ActiveSaveChanged {
                save: Some(save), ..
            } => Some(format!("active save {}", save.name.to_string_lossy())),
            Change::SaveLoaded { save, origin } => {
                Some(format!("{origin:?} load {}", save.name.to_string_lossy()))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_load_by_another_library_is_reported_once_after_what_it_changed() {
    let (dir, saves) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    loadable(dir.path(), saves.path(), &["g/p/s"]);
    let (mut library, _) = open(dir.path(), &["p"]);
    let (mut other, other_profiles) = open(dir.path(), &["p"]);

    load(&mut other, other_profiles[0], "s", true);
    // Making the save active changes the state of its profile.
    pend_profile(&library, "p");
    pend_load(&library);
    library.catch_up().unwrap();
    assert_eq!(loads(&mut library), ["active save s", "Observed load s"]);

    // Reading the record again finds the same load.
    pend_load(&library);
    library.catch_up().unwrap();
    assert_eq!(loads(&mut library), Vec::<String>::new());

    // A load that doesn't make the save active only changes the record.
    load(&mut other, other_profiles[0], "s", false);
    pend_load(&library);
    library.catch_up().unwrap();
    assert_eq!(loads(&mut library), ["Observed load s"]);
}

#[test]
fn a_library_does_not_report_its_own_load_again() {
    let (dir, saves) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    loadable(dir.path(), saves.path(), &["g/p/s"]);
    let (mut library, profiles) = open(dir.path(), &["p"]);

    load(&mut library, profiles[0], "s", true);
    // Making the save active changes the state of its profile.
    pend_profile(&library, "p");
    pend_load(&library);
    library.catch_up().unwrap();

    assert_eq!(loads(&mut library), ["active save s", "Local load s"]);
}

#[test]
fn only_loads_made_after_the_library_opened_are_reported() {
    let (dir, saves) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    loadable(dir.path(), saves.path(), &["g/p/s", "g/p/t"]);
    let (mut other, other_profiles) = open(dir.path(), &["p"]);
    load(&mut other, other_profiles[0], "s", true);
    let (mut library, _) = open(dir.path(), &["p"]);

    // Watching starts by reading everything again, the load record too.
    library.shared.rescan();
    library.catch_up().unwrap();
    assert_eq!(loads(&mut library), Vec::<String>::new());

    load(&mut other, other_profiles[0], "t", true);
    library.shared.rescan();
    library.catch_up().unwrap();
    assert_eq!(loads(&mut library), ["active save t", "Observed load t"]);
}

#[test]
fn a_load_record_that_cannot_be_read_or_is_newer_is_ignored() {
    let (dir, saves) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    loadable(dir.path(), saves.path(), &["g/p/s"]);
    let record = dir.path().join(LOAD_RECORD);
    fs::write(&record, "not a record").unwrap();
    let (mut library, _) = open(dir.path(), &["p"]);

    pend_load(&library);
    library.catch_up().unwrap();

    // A newer major version may mean something else by the same fields.
    let newer = json!({
        "version": { "major": 2, "minor": 0 },
        "sequence": 7,
        "game": "g",
        "profile": "p",
        "save": "s",
    });
    fs::write(&record, newer.to_string()).unwrap();
    pend_load(&library);
    library.catch_up().unwrap();

    assert_eq!(loads(&mut library), Vec::<String>::new());
    assert!(library.problems().is_empty(), "{:?}", library.problems());
}

#[test]
fn a_loaded_save_is_found_by_its_stored_id_not_its_path() {
    let (dir, saves) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    loadable(dir.path(), saves.path(), &["g/p/s", "g/p/t"]);
    let (mut library, _) = open(dir.path(), &["p"]);
    let (mut other, other_profiles) = open(dir.path(), &["p"]);
    let find = |library: &SaveLibrary, path| {
        (library.entries(other_profiles[0]).unwrap())
            .entry_by_path(path)
            .unwrap()
    };

    // Making `s` active writes the profile's state, which gives both saves
    // their ids. Renamed since it was loaded, `s` is still the save loaded.
    load(&mut other, other_profiles[0], "s", true);
    other.rename_entry(find(&other, "s"), "s2").unwrap();
    pend_profile(&library, "p");
    pend_load(&library);
    library.catch_up().unwrap();
    assert_eq!(loads(&mut library), ["active save s2", "Observed load s2"]);

    // `t` is gone, and `s2` took its path, but wasn't the save loaded.
    load(&mut other, other_profiles[0], "t", true);
    other.delete_entries([find(&other, "t")]).unwrap();
    other.rename_entry(find(&other, "s2"), "t").unwrap();
    pend_profile(&library, "p");
    pend_load(&library);
    library.catch_up().unwrap();
    assert_eq!(loads(&mut library), Vec::<String>::new());
}

#[test]
fn a_load_in_a_profile_that_was_not_read_is_not_reported_later() {
    let (dir, saves) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    loadable(dir.path(), saves.path(), &["g/p/s", "g/q/s"]);
    let (mut library, _) = open(dir.path(), &["p"]);
    let (mut other, other_profiles) = open(dir.path(), &["q"]);

    load(&mut other, other_profiles[0], "s", true);
    // Making the save active changes the state of its profile.
    pend_profile(&library, "q");
    pend_load(&library);
    library.catch_up().unwrap();

    let game = library.game_by_name("g").unwrap();
    let q = game.profile_by_name("q").unwrap().id();
    library.read_profile(q).unwrap();
    // Watching again reads everything again, the load record too.
    library.shared.rescan();
    library.catch_up().unwrap();

    assert_eq!(loads(&mut library), Vec::<String>::new());
}

#[test]
fn a_conversion_that_cant_take_the_lock_fails_with_busy_and_changes_nothing() {
    let dir = TempDir::new().unwrap();
    let mut library = SaveLibrary::open(dir.path()).unwrap();
    wait_briefly(&mut library);
    fs::write(dir.path().join("active_game"), "g\n").unwrap();

    let other = LockFile::open(dir.path()).unwrap();
    let guard = other.lock().unwrap();
    let result = library.convert_v0();
    drop(guard);

    assert!(matches!(result, Err(Error::Busy)), "{result:?}");
    assert!(dir.path().join("active_game").exists());
    assert!(!dir.path().join(STATE_FILE).exists());
}
