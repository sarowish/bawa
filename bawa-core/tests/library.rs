mod common;

use bawa_core::{Error, IdKind, ProblemKind, SaveLibrary, default_state_dir};
use common::{Fixture, open_profile, state_file, top_level_names};
use serde_json::json;

#[test]
fn unreadable_profile_state_is_a_problem_and_left_unchanged() {
    let fixture = Fixture::new();
    fixture.file("g/p/b").file("g/p/a");
    fixture.state("", json!({ "active_game": "g" }));
    fixture.state("g", json!({ "active_profile": "p" }));
    fixture.state(
        "g/p",
        json!({ "active_save": "a", "entries": [{ "name": "b", "id": "not an id" }] }),
    );
    let before = fixture.read_state("g/p");

    let mut library = fixture.open();
    library.read_active().unwrap();

    let [problem] = library.problems() else {
        panic!("expected one problem, got {:?}", library.problems());
    };
    assert_eq!(problem.file, fixture.path().join(state_file("g/p")));
    assert!(matches!(problem.kind, ProblemKind::Unreadable(_)));

    let profile = library.game_by_name("g").unwrap().active_profile().unwrap();
    let entries = library.entries(profile).unwrap();
    assert_eq!(top_level_names(&entries), ["a", "b"]);
    assert_eq!(entries.active_save(), None);

    assert_eq!(fixture.read_state("g/p"), before);
}

#[test]
fn newer_major_version_is_used_and_reported() {
    let fixture = Fixture::new();
    fixture.file("g/p/a").file("g/p/b");
    fixture.write(
        &state_file("g/p"),
        &json!({
            "version": { "major": 2, "minor": 0 },
            "active_save": "b",
            "entries": [{ "name": "b" }, { "name": "a" }],
        })
        .to_string(),
    );

    let (library, profile) = open_profile(&fixture, "g", "p");

    let [problem] = library.problems() else {
        panic!("expected one problem, got {:?}", library.problems());
    };
    assert!(matches!(
        problem.kind,
        ProblemKind::NewerVersion { major: 2 }
    ));

    let entries = library.entries(profile).unwrap();
    assert_eq!(top_level_names(&entries), ["b", "a"]);
    assert_eq!(entries.active_save(), entries.entry_by_path("b"));
}

#[test]
fn reading_a_profile_leaves_the_game_state_unchanged() {
    let fixture = Fixture::new();
    fixture.folder("g/p1").folder("g/p2");
    fixture.state("g", json!({ "active_profile": "p1" }));
    let before = fixture.read_state("g");

    let (library, _) = open_profile(&fixture, "g", "p2");

    let game = library.game_by_name("g").unwrap();
    assert_eq!(
        game.active_profile(),
        game.profile_by_name("p1").map(|profile| profile.id())
    );
    assert_eq!(fixture.read_state("g"), before);
}

#[test]
fn nested_active_save_is_found() {
    let fixture = Fixture::new();
    fixture.file("g/p/f/s.sl2").file("g/p/s.sl2");
    fixture.state("g/p", json!({ "active_save": "f/s.sl2" }));

    let (library, profile) = open_profile(&fixture, "g", "p");
    let entries = library.entries(profile).unwrap();

    let active = entries.active_save().unwrap();
    assert_eq!(entries.relative_path(active).as_deref(), Some("f/s.sl2"));
    assert_eq!(
        entries.parent(active),
        entries.entry_by_path("f"),
        "the top-level save with the same name isn't the active one"
    );
}

#[test]
fn names_starting_with_a_dot_are_left_out() {
    let fixture = Fixture::new();
    fixture
        .file(".g/p/e")
        .file("g/.p/e")
        .file("g/p/.e")
        .file("g/p/e");

    let (library, profile) = open_profile(&fixture, "g", "p");

    let games = library.games().map(|game| game.name()).collect::<Vec<_>>();
    assert_eq!(games, ["g"]);

    let game = library.game_by_name("g").unwrap();
    let profiles = (game.profiles().unwrap())
        .map(|profile| profile.name())
        .collect::<Vec<_>>();
    assert_eq!(profiles, ["p"]);

    let entries = library.entries(profile).unwrap();
    assert_eq!(top_level_names(&entries), ["e"]);
}

#[test]
fn games_are_sorted_by_name() {
    let fixture = Fixture::new();
    fixture.folder("b").folder("C").folder("a");

    let library = fixture.open();

    let games = library.games().map(|game| game.name()).collect::<Vec<_>>();
    assert_eq!(games, ["a", "b", "C"]);
}

#[test]
fn ids_from_another_library_are_stale() {
    let fixture = Fixture::new();
    fixture.file("g/p/e");

    let (library, profile) = open_profile(&fixture, "g", "p");
    let (other, other_profile) = open_profile(&fixture, "g", "p");

    let other_game = other.game_by_name("g").unwrap().id();
    assert!(matches!(
        library.game(other_game),
        Err(Error::StaleId { kind: IdKind::Game })
    ));
    assert!(matches!(
        library.entries(other_profile),
        Err(Error::StaleId {
            kind: IdKind::Profile
        })
    ));

    let other_entries = other.entries(other_profile).unwrap();
    let other_entry = other_entries.entry_by_path("e").unwrap();
    assert!(library.entries(profile).unwrap().get(other_entry).is_none());
}

#[test]
fn reading_a_profile_again_keeps_its_entry_ids() {
    let fixture = Fixture::new();
    fixture.file("g/p/e");

    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let entry = library
        .entries(profile)
        .unwrap()
        .entry_by_path("e")
        .unwrap();

    library.read_profile(profile).unwrap();

    assert!(library.entries(profile).unwrap().get(entry).is_some());
}

#[test]
fn walk_yields_each_entry_it_reaches_with_its_depth() {
    let fixture = Fixture::new();
    fixture.file("g/p/f/x").file("g/p/y");

    let (library, profile) = open_profile(&fixture, "g", "p");
    let entries = library.entries(profile).unwrap();
    let [f, x, y] = ["f", "f/x", "y"].map(|path| entries.entry_by_path(path).unwrap());

    let walk = |descend: &dyn Fn(_) -> bool| {
        (entries.walk(descend))
            .map(|item| (item.id, item.depth))
            .collect::<Vec<_>>()
    };

    assert_eq!(walk(&|_| false), [(f, 0), (y, 0)]);
    assert_eq!(walk(&|id| id == f), [(f, 0), (x, 1), (y, 0)]);

    // `descend` is only asked about folders.
    walk(&|id| {
        assert_eq!(id, f);
        true
    });
}

#[test]
fn the_profile_folder_is_not_an_entry() {
    let fixture = Fixture::new();
    fixture.file("g/p/f/s");

    let (library, profile) = open_profile(&fixture, "g", "p");
    let entries = library.entries(profile).unwrap();
    let f = entries.entry_by_path("f").unwrap();
    let s = entries.entry_by_path("f/s").unwrap();

    assert_eq!(entries.parent(f), None);
    assert_eq!(entries.ancestors(s).collect::<Vec<_>>(), [f]);
    assert_eq!(entries.top_level().collect::<Vec<_>>(), [f]);
}

#[test]
fn default_state_dir_is_shared_with_bawa() {
    assert!(default_state_dir().unwrap().ends_with("bawa"));
}

#[test]
fn open_creates_the_state_dir() {
    let fixture = Fixture::new();
    let path = fixture.path().join("new");

    let library = SaveLibrary::open(&path).unwrap();

    assert!(path.is_dir());
    assert_eq!(library.games().count(), 0);
}

#[cfg(unix)]
mod unix {
    use super::common::{Fixture, open_profile, top_level_names};
    use bawa_core::Error;
    use serde_json::json;
    use std::{
        ffi::OsStr,
        fs::{self, Permissions},
        os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    };

    #[test]
    fn failed_profile_read_can_be_retried() {
        let fixture = Fixture::new();
        fixture.file("g/p/f/s");
        fixture.state("", json!({ "active_game": "g" }));
        fixture.state("g", json!({ "active_profile": "p" }));

        let folder = fixture.path().join("g/p/f");
        fs::set_permissions(&folder, Permissions::from_mode(0o000)).unwrap();

        if fs::read_dir(&folder).is_ok() {
            // Running as root, which ignores permissions.
            fs::set_permissions(&folder, Permissions::from_mode(0o755)).unwrap();
            return;
        }

        let mut library = fixture.open();
        let result = library.read_active();
        fs::set_permissions(&folder, Permissions::from_mode(0o755)).unwrap();

        assert!(matches!(result, Err(Error::ReadFolder { .. })));

        let game = library.game_by_name("g").unwrap();
        let profile = game.active_profile().unwrap();
        assert!(matches!(
            library.entries(profile),
            Err(Error::NotRead { .. })
        ));

        library.read_profile(profile).unwrap();
        let entries = library.entries(profile).unwrap();
        assert!(entries.entry_by_path("f/s").is_some());
    }

    #[test]
    fn names_that_arent_utf8_come_after_listed_ones() {
        let fixture = Fixture::new();
        fixture.file("g/p/b").file("g/p/a");
        fixture.state("g/p", json!({ "entries": [{ "name": "b" }] }));

        let name = OsStr::from_bytes(b"\xff");
        fs::write(fixture.path().join("g/p").join(name), "").unwrap();

        let (library, profile) = open_profile(&fixture, "g", "p");
        let entries = library.entries(profile).unwrap();

        assert_eq!(top_level_names(&entries), ["b", "a", "\u{fffd}"]);

        let entry = entries.top_level().last().unwrap();
        assert_eq!(entries.relative_path(entry), None);
        assert_eq!(
            entries.path(entry).unwrap(),
            fixture.path().join("g/p").join(name)
        );
    }
}
