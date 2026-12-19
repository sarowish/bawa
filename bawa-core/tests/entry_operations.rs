mod common;

use bawa_core::{EntryId, Error, Parent, Position, ProfileId, SaveLibrary};
use common::{Fixture, entry, listing, open_profile, state_file};
use serde_json::{Value, json};

fn read_json(fixture: &Fixture, folder: &str) -> Value {
    serde_json::from_slice(&fixture.read_state(folder)).unwrap()
}

/// Reads the profile `profile` of the game `game`, which is listed.
fn read_profile(library: &mut SaveLibrary, game: &str, profile: &str) -> ProfileId {
    let game = library.game_by_name(game).unwrap().id();
    library.read_game(game).unwrap();

    let profile = (library.game(game).unwrap())
        .profile_by_name(profile)
        .unwrap()
        .id();
    library.read_profile(profile).unwrap();

    profile
}

#[test]
fn a_created_folder_is_put_where_asked_and_stored() {
    let fixture = Fixture::new();
    fixture.file("g/p/a").file("g/p/b");
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let a = entry(&library, profile, "a");

    let f = library.create_folder(Position::After(a), "f").unwrap();
    library
        .create_folder(Position::First(Parent::Folder(f)), "e")
        .unwrap();

    assert!(fixture.path().join("g/p/f/e").is_dir());
    assert_eq!(listing(&library, profile), ["a", "f", "f/e", "b"]);
    assert_eq!(entry(&library, profile, "f"), f);

    let error = library
        .create_folder(Position::First(Parent::Folder(a)), "x")
        .unwrap_err();
    assert!(matches!(error, Error::NotAFolder { .. }), "{error:?}");

    // Unlisted entries would be sorted by name: a, b, f.
    let (library, profile) = open_profile(&fixture, "g", "p");
    assert_eq!(listing(&library, profile), ["a", "f", "f/e", "b"]);
}

#[test]
fn moved_entries_keep_their_profile_order_and_take_their_contents_along() {
    let fixture = Fixture::new();
    fixture.file("g/p/a").file("g/p/b").file("g/p/f/x");
    fixture.file("g/p/c").folder("g/p/d");
    let names = ["a", "b", "f", "c", "d"].map(|name| json!({ "name": name }));
    fixture.state("g/p", json!({ "entries": names }));
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let [a, x, f, c] = ["a", "f/x", "f", "c"].map(|path| entry(&library, profile, path));

    // `a`, the entry the others go after, stays where it is.
    library
        .move_entries([c, x, f, a], Position::After(a))
        .unwrap();

    assert_eq!(listing(&library, profile), ["a", "f", "f/x", "c", "b", "d"]);
    assert_eq!(entry(&library, profile, "f/x"), x);
    assert!(fixture.path().join("g/p/f/x").exists());

    let (library, profile) = open_profile(&fixture, "g", "p");
    assert_eq!(listing(&library, profile), ["a", "f", "f/x", "c", "b", "d"]);
}

#[test]
fn moved_entries_gather_around_an_anchor_among_them_in_their_order() {
    let fixture = Fixture::new();
    for name in ["x", "a", "y", "b", "c", "z"] {
        fixture.file(&format!("g/p/{name}"));
    }
    let names = ["x", "a", "y", "b", "c", "z"].map(|name| json!({ "name": name }));
    fixture.state("g/p", json!({ "entries": names }));
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let [a, b, c] = ["a", "b", "c"].map(|path| entry(&library, profile, path));

    library
        .move_entries([c, a, b], Position::Before(b))
        .unwrap();
    assert_eq!(listing(&library, profile), ["x", "y", "a", "b", "c", "z"]);

    // The side doesn't matter when the anchor is moved too.
    library.move_entries([c, a, b], Position::After(b)).unwrap();
    assert_eq!(listing(&library, profile), ["x", "y", "a", "b", "c", "z"]);
}

#[test]
fn moving_into_a_folder_moves_on_disk_and_keeps_the_active_save() {
    let fixture = Fixture::new();
    fixture.file("g/p/s.sl2").folder("g/p/f");
    fixture.state("g/p", json!({ "active_save": "s.sl2" }));
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let [s, f] = ["s.sl2", "f"].map(|path| entry(&library, profile, path));

    library
        .move_entries([s], Position::Last(Parent::Folder(f)))
        .unwrap();

    assert!(fixture.path().join("g/p/f/s.sl2").exists());
    assert!(!fixture.path().join("g/p/s.sl2").exists());
    assert_eq!(entry(&library, profile, "f/s.sl2"), s);
    assert_eq!(library.entries(profile).unwrap().active_save(), Some(s));
    assert_eq!(read_json(&fixture, "g/p")["active_save"], "f/s.sl2");
}

#[test]
fn renaming_the_active_saves_folder_keeps_it_active() {
    let fixture = Fixture::new();
    fixture.file("g/p/f/s.sl2");
    fixture.state("g/p", json!({ "active_save": "f/s.sl2" }));
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let [f, s] = ["f", "f/s.sl2"].map(|path| entry(&library, profile, path));

    library.rename_entry(f, "h").unwrap();

    assert!(fixture.path().join("g/p/h/s.sl2").exists());
    assert_eq!(entry(&library, profile, "h"), f);
    assert_eq!(library.entries(profile).unwrap().active_save(), Some(s));
    assert_eq!(read_json(&fixture, "g/p")["active_save"], "h/s.sl2");
}

/// Names the reason an entry couldn't be changed.
fn reason(error: &Error) -> &'static str {
    match error {
        Error::NameTaken { .. } => "name taken",
        Error::MoveIntoItself { .. } => "into itself",
        Error::OtherProfile => "other profile",
        Error::StaleId { .. } => "stale",
        _ => panic!("unexpected error {error:?}"),
    }
}

#[test]
fn entries_that_cant_be_moved_are_skipped_and_the_others_moved() {
    let fixture = Fixture::new();
    fixture
        .file("g/p/a")
        .file("g/p/b")
        .file("g/p/f/a")
        .file("g/q/o");
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let other = read_profile(&mut library, "g", "q");
    let [a, b, f] = ["a", "b", "f"].map(|path| entry(&library, profile, path));
    let o = entry(&library, other, "o");

    let error = library
        .move_entries([a, b, f, o], Position::Last(Parent::Folder(f)))
        .unwrap_err();

    let Error::EntriesFailed { failed } = error else {
        panic!("{error:?}");
    };
    let mut failed = (failed.iter())
        .map(|(id, error)| (*id, reason(error)))
        .collect::<Vec<_>>();
    failed.sort_by_key(|(_, reason)| *reason);
    assert_eq!(
        failed,
        [(f, "into itself"), (a, "name taken"), (o, "other profile")]
    );

    assert!(fixture.path().join("g/p/f/b").exists());
    assert_eq!(listing(&library, profile), ["a", "f", "f/a", "f/b"]);
    assert_eq!(listing(&library, other), ["o"]);

    // What was moved is stored.
    let (library, profile) = open_profile(&fixture, "g", "p");
    assert_eq!(listing(&library, profile), ["a", "f", "f/a", "f/b"]);
}

#[test]
fn entries_of_several_profiles_are_deleted_together() {
    let fixture = Fixture::new();
    fixture
        .file("g/p/f/s")
        .file("g/p/t")
        .file("g/q/u")
        .file("h/r/v");
    fixture.state("g/p", json!({ "active_save": "f/s" }));
    let (mut library, p) = open_profile(&fixture, "g", "p");
    let q = read_profile(&mut library, "g", "q");
    let r = read_profile(&mut library, "h", "r");
    let ids: [EntryId; 3] = [
        entry(&library, p, "f"),
        entry(&library, q, "u"),
        entry(&library, r, "v"),
    ];

    library.delete_entries(ids).unwrap();

    for path in ["g/p/f", "g/q/u", "h/r/v"] {
        assert!(!fixture.path().join(path).exists(), "{path}");
    }
    assert!(fixture.path().join("g/p/t").exists());
    assert_eq!(listing(&library, p), ["t"]);
    assert_eq!(listing(&library, q), Vec::<String>::new());
    assert_eq!(listing(&library, r), Vec::<String>::new());

    // The deleted folder held the active save.
    assert_eq!(library.entries(p).unwrap().active_save(), None);
    assert_eq!(read_json(&fixture, "g/p").get("active_save"), None);
}

#[test]
fn a_problem_with_one_profiles_state_keeps_all_entries_from_being_deleted() {
    let fixture = Fixture::new();
    fixture.file("g/p/a").file("g/q/b");
    let (mut library, p) = open_profile(&fixture, "g", "p");
    let q = read_profile(&mut library, "g", "q");
    let ids = [entry(&library, p, "a"), entry(&library, q, "b")];
    fixture.write(&state_file("g/q"), "{");

    let error = library.delete_entries(ids).unwrap_err();

    assert!(matches!(error, Error::StateNotWritable { .. }), "{error:?}");
    assert!(fixture.path().join("g/p/a").exists());
    assert!(fixture.path().join("g/q/b").exists());
}

#[test]
fn only_a_save_can_be_made_active_and_its_path_is_stored_with_slashes() {
    let fixture = Fixture::new();
    fixture.file("g/p/f/s.sl2");
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let [f, s] = ["f", "f/s.sl2"].map(|path| entry(&library, profile, path));

    let error = library.set_active_save(f).unwrap_err();
    assert!(matches!(error, Error::NotASave { .. }), "{error:?}");

    library.set_active_save(s).unwrap();

    assert_eq!(library.entries(profile).unwrap().active_save(), Some(s));
    assert_eq!(read_json(&fixture, "g/p")["active_save"], "f/s.sl2");
}

#[cfg(unix)]
#[test]
fn a_save_in_a_folder_whose_name_isnt_utf8_cant_be_made_active() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let fixture = Fixture::new();
    let folder = fixture.path().join("g/p").join(OsStr::from_bytes(b"\xff"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("s"), "").unwrap();
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let s = {
        let entries = library.entries(profile).unwrap();
        let folder = entries.top_level().next().unwrap();
        entries.children(folder).next().unwrap()
    };

    let error = library.set_active_save(s).unwrap_err();

    assert!(
        matches!(&error, Error::NotUtf8 { name } if name.as_encoded_bytes() == b"\xff"),
        "{error:?}"
    );
    assert_eq!(library.entries(profile).unwrap().active_save(), None);
    assert!(!fixture.path().join(state_file("g/p")).exists());
}

#[cfg(unix)]
#[test]
fn an_entry_listed_by_another_library_after_a_failed_write_keeps_its_id() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let fixture = Fixture::new();
    fixture.file("g/p/s");
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let s = entry(&library, profile, "s");

    // State files are written through a temporary file in their folder.
    let folder = fixture.path().join("g/p");
    let set_mode = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    set_mode(0o555);
    if fs::write(folder.join("probe"), "").is_ok() {
        // Running as root, which ignores permissions.
        set_mode(0o755);
        return;
    }

    let result = library.set_active_save(s);
    set_mode(0o755);
    assert!(
        matches!(result, Err(Error::WriteStateFile { .. })),
        "{result:?}"
    );

    // The other library lists `s` with an id of its own.
    let (mut other, other_profile) = open_profile(&fixture, "g", "p");
    other
        .set_active_save(entry(&other, other_profile, "s"))
        .unwrap();
    library.read_profile(profile).unwrap();

    assert_eq!(entry(&library, profile, "s"), s);
}

/// Returns how many folders deep `entries`, a state file's listing, goes,
/// counting top-level entries as depth 1.
fn listed_depth(entries: &Value) -> usize {
    (entries.as_array().into_iter().flatten())
        .map(|entry| 1 + listed_depth(&entry["entries"]))
        .max()
        .unwrap_or(0)
}

#[test]
fn entries_more_than_32_folders_deep_are_shown_but_not_listed() {
    let fixture = Fixture::new();
    let chain = ["d"; 70].join("/");
    fixture.file(&format!("g/p/{chain}/s"));
    let (mut library, profile) = open_profile(&fixture, "g", "p");

    library
        .create_folder(Position::Last(Parent::Profile(profile)), "e")
        .unwrap();

    assert_eq!(listed_depth(&read_json(&fixture, "g/p")["entries"]), 32);
    let (library, profile) = open_profile(&fixture, "g", "p");
    assert!(library.problems().is_empty(), "{:?}", library.problems());
    assert_eq!(listing(&library, profile).len(), 72);
}

#[test]
fn a_state_file_too_deep_to_be_read_isnt_written() {
    let fixture = Fixture::new();
    let chain = ["d"; 30].join("/");
    fixture.file("g/p/a").folder(&format!("g/p/{chain}"));
    // Readable at the top level, nesting 103 levels deep, but not 30 folders
    // further down.
    let mut unknown = Value::Null;
    for _ in 0..100 {
        unknown = json!([unknown]);
    }
    fixture.state("g/p", json!({ "entries": [{ "name": "a", "x": unknown }] }));
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let [a, folder] = ["a", chain.as_str()].map(|path| entry(&library, profile, path));
    let before = fixture.read_state("g/p");

    let error = library
        .move_entries([a], Position::Last(Parent::Folder(folder)))
        .unwrap_err();

    assert!(matches!(error, Error::StateTooDeep { .. }), "{error:?}");
    assert_eq!(fixture.read_state("g/p"), before);
}
