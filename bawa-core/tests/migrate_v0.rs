//! Tests of opening a state directory written by bawa 0.1, whose state files
//! are encoded here with bincode as bawa 0.1 encoded them.

mod common;

use bawa_core::ProblemKind;
use common::{Fixture, entry, listing, open_profile, state_file};
use serde::Serialize;
use serde_json::{Value, json};
use std::fs;

#[derive(Serialize)]
struct OldGame {
    active_profile: Option<String>,
    savefile_path: Option<String>,
}

#[derive(Serialize)]
struct OldProfile {
    active_save_file: Option<String>,
    entries: Vec<OldEntry>,
}

#[derive(Serialize)]
struct OldEntry {
    name: String,
    entries: Option<Vec<OldEntry>>,
}

/// Returns entries listed in a profile's `.state` file: each item is a name
/// or a folder's name with its entries.
fn old_entries(entries: Value) -> Vec<OldEntry> {
    (entries.as_array().unwrap().iter())
        .map(|entry| match entry {
            Value::String(name) => OldEntry {
                name: name.clone(),
                entries: None,
            },
            Value::Array(folder) => OldEntry {
                name: folder[0].as_str().unwrap().to_owned(),
                entries: Some(old_entries(folder[1].clone())),
            },
            _ => panic!("not an entry: {entry}"),
        })
        .collect()
}

/// Writes the `.state` file of the folder at `folder`, relative to the state
/// directory.
fn old_state(fixture: &Fixture, folder: &str, state: &impl Serialize) {
    let path = fixture.path().join(folder).join(".state");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bincode::serialize(state).unwrap()).unwrap();
}

/// Writes the `.state` file of the profile at `profile`, listing `entries`
/// as [`old_entries`] reads them.
fn old_profile(fixture: &Fixture, profile: &str, active_save: Option<&str>, entries: Value) {
    let active_save_file =
        active_save.map(|path| fixture.path().join(path).to_str().unwrap().to_owned());
    let state = OldProfile {
        active_save_file,
        entries: old_entries(entries),
    };
    old_state(fixture, profile, &state);
}

fn read_json(fixture: &Fixture, folder: &str) -> Value {
    serde_json::from_slice(&fixture.read_state(folder)).unwrap()
}

fn exists(fixture: &Fixture, path: &str) -> bool {
    fixture.path().join(path).exists()
}

#[test]
fn a_directory_of_bawa_0_1_keeps_its_order_and_what_is_active() {
    let fixture = Fixture::new();
    fixture.file("g/p/a").file("g/p/b").file("g/p/f/s.sl2");
    fixture.write("active_game", "g\n");
    let game = OldGame {
        active_profile: Some("p".to_owned()),
        savefile_path: Some("/saves/ER0000.sl2".to_owned()),
    };
    old_state(&fixture, "g", &game);
    old_profile(
        &fixture,
        "g/p",
        Some("g/p/f/s.sl2"),
        json!(["b", ["f", ["s.sl2"]], "a"]),
    );

    let mut library = fixture.open();
    library.read_active().unwrap();

    assert!(library.problems().is_empty(), "{:?}", library.problems());
    let game = library.game(library.active_game().unwrap()).unwrap();
    assert_eq!(game.name(), "g");
    assert_eq!(
        game.save_file_path().unwrap().to_str(),
        Some("/saves/ER0000.sl2")
    );
    let profile = game.active_profile().unwrap();
    assert_eq!(library.profile(profile).unwrap().name(), "p");
    assert_eq!(listing(&library, profile), ["b", "f", "f/s.sl2", "a"]);
    let entries = library.entries(profile).unwrap();
    assert_eq!(
        entries.active_save(),
        Some(entry(&library, profile, "f/s.sl2"))
    );

    for old in ["active_game", "g/.state", "g/p/.state"] {
        assert!(!exists(&fixture, old), "{old} is left");
    }
    let state = read_json(&fixture, "g/p");
    assert_eq!(state["active_save"], "f/s.sl2");
    let ids = [&state["entries"][0], &state["entries"][1]["entries"][0]];
    assert!(ids.iter().all(|entry| entry["id"].is_string()), "{state}");
}

#[test]
fn a_profile_state_without_an_active_game_is_converted() {
    let fixture = Fixture::new();
    fixture.file("g/p/a").file("g/p/b");
    old_profile(&fixture, "g/p", None, json!(["b", "a"]));

    let library = fixture.open();

    assert_eq!(library.active_game(), None);
    assert!(exists(&fixture, &state_file("")));
    let (library, profile) = open_profile(&fixture, "g", "p");
    assert_eq!(listing(&library, profile), ["b", "a"]);
}

#[test]
fn a_profile_without_a_state_file_gets_ids() {
    let fixture = Fixture::new();
    fixture.file("g/p/a").file("g/q/b");
    old_profile(&fixture, "g/p", None, json!(["a"]));

    fixture.open();

    assert!(read_json(&fixture, "g/q")["entries"][0]["id"].is_string());
}

#[test]
fn listed_names_that_are_gone_are_left_out_and_others_follow_sorted() {
    let fixture = Fixture::new();
    fixture.file("g/p/a").file("g/p/b").file("g/p/c");
    old_profile(&fixture, "g/p", None, json!(["gone", "b"]));

    let (library, profile) = open_profile(&fixture, "g", "p");

    assert_eq!(listing(&library, profile), ["b", "a", "c"]);
    let names = read_json(&fixture, "g/p")["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].clone())
        .collect::<Vec<_>>();
    assert_eq!(names, ["b", "a", "c"]);
}

#[test]
fn an_unreadable_state_is_renamed_and_listed_as_a_problem() {
    let fixture = Fixture::new();
    fixture
        .file("g/p/b")
        .file("g/p/a")
        .file("g/q/b")
        .file("g/q/a");
    fixture.write("g/p/.state", "\u{1}\u{2}\u{3}");
    old_profile(&fixture, "g/q", None, json!(["b", "a"]));

    let (mut library, p) = open_profile(&fixture, "g", "p");
    let q = (library.game_by_name("g").unwrap().profile_by_name("q"))
        .unwrap()
        .id();
    library.read_profile(q).unwrap();

    let renamed = fixture.path().join("g/p/.state.unreadable-v0");
    assert_eq!(fs::read(&renamed).unwrap(), b"\x01\x02\x03");
    assert!(!exists(&fixture, "g/p/.state"));
    // Still listed after the profile's state was read again.
    assert!(
        matches!(
            library.problems(),
            [problem] if problem.file == renamed
                && matches!(problem.kind, ProblemKind::MigrationSkipped)
        ),
        "{:?}",
        library.problems()
    );
    assert_eq!(listing(&library, p), ["a", "b"]);
    assert_eq!(listing(&library, q), ["b", "a"]);
}

#[test]
fn a_folder_converted_before_keeps_its_new_state() {
    let fixture = Fixture::new();
    fixture.file("g/p/a").file("g/p/b");
    fixture.write("active_game", "g\n");
    old_profile(&fixture, "g/p", None, json!(["a", "b"]));
    // Written by a conversion that stopped before removing `.state`.
    fixture.state(
        "g/p",
        json!({ "entries": [{ "name": "b" }, { "name": "a" }] }),
    );
    let converted = fixture.read_state("g/p");

    fixture.open();

    assert_eq!(fixture.read_state("g/p"), converted);
    assert!(!exists(&fixture, "g/p/.state"));
}

#[test]
fn an_active_save_stored_under_an_old_profile_name_is_dropped() {
    let fixture = Fixture::new();
    fixture.file("g/p/s");
    // bawa 0.1 didn't update the stored path when the profile was renamed.
    old_profile(&fixture, "g/p", Some("g/old/s"), json!(["s"]));

    let (library, profile) = open_profile(&fixture, "g", "p");

    assert_eq!(library.entries(profile).unwrap().active_save(), None);
    assert_eq!(read_json(&fixture, "g/p").get("active_save"), None);
}

#[test]
fn a_directory_with_a_state_file_is_not_converted_again() {
    let fixture = Fixture::new();
    fixture.file("g/p/a");
    fixture.state("", json!({}));
    fixture.write("active_game", "g\n");
    old_profile(&fixture, "g/p", None, json!(["a"]));

    fixture.open();

    assert!(exists(&fixture, "active_game"));
    assert!(exists(&fixture, "g/p/.state"));
    assert!(!exists(&fixture, &state_file("g/p")));
}

#[cfg(unix)]
#[test]
fn a_conversion_that_fails_is_continued_the_next_time() {
    use bawa_core::{Error, SaveLibrary};
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    fixture.file("g/p/a").file("g/p/b");
    fixture.write("active_game", "g\n");
    old_profile(&fixture, "g/p", None, json!(["b", "a"]));
    // State files are written through a temporary file in their folder.
    let folder = fixture.path().join("g/p");
    let set_mode = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    set_mode(0o555);
    if fs::write(folder.join("probe"), "").is_ok() {
        // Running as root, which ignores permissions.
        set_mode(0o755);
        return;
    }

    let result = SaveLibrary::open(fixture.path());
    set_mode(0o755);

    let Err(Error::Migrate { source }) = result else {
        panic!("expected Migrate, got {:?}", result.err());
    };
    assert!(
        matches!(*source, Error::WriteStateFile { ref path, .. } if path == &folder.join(".state.json")),
        "{source:?}"
    );
    assert!(!exists(&fixture, &state_file("")));
    assert!(exists(&fixture, "active_game"));

    let (library, profile) = open_profile(&fixture, "g", "p");
    assert_eq!(listing(&library, profile), ["b", "a"]);
}
