mod common;

use bawa_core::{Error, IdKind};
use common::{Fixture, state_file};
use serde_json::{Value, json};
use std::path::PathBuf;

/// A save file path outside the fixture's state directory.
fn save_file(fixture: &Fixture) -> PathBuf {
    fixture.path().join("../ER0000.sl2")
}

fn read_json(fixture: &Fixture, folder: &str) -> Value {
    serde_json::from_slice(&fixture.read_state(folder)).unwrap()
}

#[test]
fn created_games_and_profiles_are_read_and_stored() {
    let fixture = Fixture::new();
    let mut library = fixture.open();

    let game = library.create_game("g", &save_file(&fixture)).unwrap();
    let profile = library.create_profile(game, "p").unwrap();

    assert_eq!(library.profile(profile).unwrap().game(), game);
    assert!(
        library
            .entries(profile)
            .unwrap()
            .top_level()
            .next()
            .is_none()
    );

    let mut library = fixture.open();
    let game = library.game_by_name("g").unwrap().id();
    library.read_game(game).unwrap();

    let game = library.game(game).unwrap();
    assert_eq!(game.save_file_path(), Some(save_file(&fixture).as_path()));
    assert!(game.profile_by_name("p").is_some());
}

#[test]
fn names_already_taken_are_refused() {
    let fixture = Fixture::new();
    fixture.file("g/p/s").folder("h");
    let mut library = fixture.open();
    let g = library.game_by_name("g").unwrap().id();

    let error = library.create_game("h", &save_file(&fixture)).unwrap_err();
    assert!(matches!(error, Error::NameTaken { .. }), "{error:?}");

    let error = library.rename_game(g, "h").unwrap_err();
    assert!(matches!(error, Error::NameTaken { .. }), "{error:?}");
    assert!(fixture.path().join("g/p/s").exists());
    assert!(!fixture.path().join("h/p").exists());
}

#[test]
fn renaming_the_active_game_keeps_it_active() {
    let fixture = Fixture::new();
    fixture.folder("g/p");
    fixture.state("", json!({ "active_game": "g" }));
    let mut library = fixture.open();
    let game = library.game_by_name("g").unwrap().id();

    library.rename_game(game, "h").unwrap();

    assert_eq!(library.active_game(), Some(game));
    assert_eq!(library.game(game).unwrap().name(), "h");

    let library = fixture.open();
    let active = library.active_game().unwrap();
    assert_eq!(library.game(active).unwrap().name(), "h");
}

#[test]
fn deleting_the_active_profile_leaves_none_active() {
    let fixture = Fixture::new();
    fixture.file("g/p/s").folder("g/q");
    fixture.state("g", json!({ "active_profile": "p" }));
    let mut library = fixture.open();
    let game = library.game_by_name("g").unwrap().id();
    library.read_game(game).unwrap();
    let profile = library.game(game).unwrap().active_profile().unwrap();

    library.delete_profile(profile).unwrap();

    assert!(!fixture.path().join("g/p").exists());
    assert_eq!(library.game(game).unwrap().active_profile(), None);
    assert_eq!(read_json(&fixture, "g").get("active_profile"), None);
}

#[test]
fn an_operation_on_something_another_process_removed_fails_and_recreates_nothing() {
    let fixture = Fixture::new();
    fixture.folder("g/p").folder("k/p");
    let mut other = fixture.open();
    let mut library = fixture.open();

    let g = library.game_by_name("g").unwrap().id();
    other
        .delete_game(other.game_by_name("g").unwrap().id())
        .unwrap();

    let error = library.rename_game(g, "h").unwrap_err();
    assert!(
        matches!(error, Error::StaleId { kind: IdKind::Game }),
        "{error:?}"
    );
    assert!(!fixture.path().join("g").exists() && !fixture.path().join("h").exists());

    // A profile renamed elsewhere is gone too: its new name is another
    // profile.
    let k = library.game_by_name("k").unwrap().id();
    library.read_game(k).unwrap();
    let p = library.game(k).unwrap().profile_by_name("p").unwrap().id();
    let other_k = other.game_by_name("k").unwrap().id();
    other.read_game(other_k).unwrap();
    let other_p = other
        .game(other_k)
        .unwrap()
        .profile_by_name("p")
        .unwrap()
        .id();
    other.rename_profile(other_p, "q").unwrap();

    let error = library.set_active_profile(p).unwrap_err();
    assert!(
        matches!(
            error,
            Error::StaleId {
                kind: IdKind::Profile
            }
        ),
        "{error:?}"
    );
    assert!(!fixture.path().join(state_file("k")).exists());
}

#[test]
fn a_state_file_with_a_problem_is_left_unchanged() {
    let fixture = Fixture::new();
    fixture.folder("g/p");
    fixture.write(&state_file("g"), "{");
    let mut library = fixture.open();
    let game = library.game_by_name("g").unwrap().id();
    library.read_game(game).unwrap();
    let profile = library
        .game(game)
        .unwrap()
        .profile_by_name("p")
        .unwrap()
        .id();

    let error = library.set_active_profile(profile).unwrap_err();

    assert!(matches!(error, Error::StateNotWritable { .. }), "{error:?}");
    assert_eq!(fixture.read_state("g"), b"{");
    assert_eq!(library.game(game).unwrap().active_profile(), None);
}

#[test]
fn unknown_fields_and_newer_minor_versions_survive_a_write() {
    let fixture = Fixture::new();
    fixture.folder("g");
    let root = json!({ "version": { "major": 1, "minor": 9 }, "added_later": [1, 2] });
    let game = json!({ "version": { "major": 1, "minor": 9 }, "added_later": true });
    fixture.write(&state_file(""), &root.to_string());
    fixture.write(&state_file("g"), &game.to_string());

    let mut library = fixture.open();
    let id = library.game_by_name("g").unwrap().id();
    library.set_active_game(id).unwrap();
    library
        .set_save_file_path(id, &save_file(&fixture))
        .unwrap();

    let version = json!({ "major": 1, "minor": 0 });
    assert_eq!(
        read_json(&fixture, ""),
        json!({ "version": version, "added_later": [1, 2], "active_game": "g" })
    );
    assert_eq!(
        read_json(&fixture, "g"),
        json!({
            "version": version,
            "added_later": true,
            "save_file_path": save_file(&fixture),
        })
    );
}

#[cfg(unix)]
#[test]
fn a_name_that_isnt_utf8_cant_be_made_active() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let fixture = Fixture::new();
    let name = OsStr::from_bytes(b"\xff");
    std::fs::create_dir(fixture.path().join(name)).unwrap();
    let mut library = fixture.open();
    let game = library.game_by_name(name).unwrap().id();

    let error = library.set_active_game(game).unwrap_err();

    assert!(matches!(error, Error::NotUtf8 { .. }), "{error:?}");
    assert_eq!(library.active_game(), None);
    assert!(!fixture.path().join(state_file("")).exists());
}
