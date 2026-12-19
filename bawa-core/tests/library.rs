mod common;

use bawa_core::{
    EntryId, Error, GameId, IdKind, ProblemKind, ProfileId, SaveLibrary, StoredEntryId,
    default_state_dir,
};
use common::{Fixture, open_profile, state_file, top_level_names};
use serde_json::json;
use std::fs;
use uuid::Uuid;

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
    let entries = library.entries(profile).unwrap();
    assert!(entries.get(other_entry).is_none());
    assert_eq!(entries.next_sibling(other_entry), None);
    assert_eq!(entries.previous_sibling(other_entry), None);
}

/// The stored id `n`, as another process would have written it.
fn uuid(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

/// Returns the id of the game named `name`, which must exist.
fn game_id(library: &SaveLibrary, name: &str) -> GameId {
    library.game_by_name(name).unwrap().id()
}

/// Returns the ids of the entries at `paths`, which must exist.
fn entry_ids<const N: usize>(
    library: &SaveLibrary,
    profile: ProfileId,
    paths: [&str; N],
) -> [EntryId; N] {
    let entries = library.entries(profile).unwrap();
    paths.map(|path| entries.entry_by_path(path).unwrap())
}

#[test]
fn reading_a_profile_again_keeps_its_entry_ids() {
    let fixture = Fixture::new();
    fixture.file("g/p/a").file("g/p/b").file("g/p/c");
    fixture.state(
        "g/p",
        json!({ "active_save": "a", "entries": [{ "name": "a" }, { "name": "b" }] }),
    );

    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let [a, b, c] = entry_ids(&library, profile, ["a", "b", "c"]);

    fixture.remove("g/p/b").file("g/p/d");
    fixture.state(
        "g/p",
        json!({ "active_save": "c", "entries": [{ "name": "c" }, { "name": "a" }] }),
    );
    library.read_profile(profile).unwrap();

    let entries = library.entries(profile).unwrap();
    assert_eq!(top_level_names(&entries), ["c", "a", "d"]);
    assert_eq!(entries.entry_by_path("a"), Some(a));
    assert_eq!(entries.entry_by_path("c"), Some(c));
    assert!(entries.get(b).is_none());
    assert_eq!(entries.active_save(), Some(c));
}

#[test]
fn entries_renamed_and_moved_with_their_stored_ids_keep_their_ids() {
    let fixture = Fixture::new();
    fixture.file("g/p/f/s").folder("g/p/h");
    fixture.state(
        "g/p",
        json!({ "entries": [
            { "name": "f", "id": uuid(1), "entries": [{ "name": "s", "id": uuid(2) }] },
            { "name": "h", "id": uuid(3) },
        ] }),
    );

    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let [f, s] = entry_ids(&library, profile, ["f", "f/s"]);

    fs::rename(
        fixture.path().join("g/p/f"),
        fixture.path().join("g/p/h/f2"),
    )
    .unwrap();
    fixture.state(
        "g/p",
        json!({ "entries": [
            { "name": "h", "id": uuid(3), "entries": [
                { "name": "f2", "id": uuid(1), "entries": [{ "name": "s", "id": uuid(2) }] },
            ] },
        ] }),
    );
    library.read_profile(profile).unwrap();

    assert_eq!(entry_ids(&library, profile, ["h/f2", "h/f2/s"]), [f, s]);
}

#[test]
fn an_entry_gets_a_stored_id_when_its_profile_is_written_and_is_found_by_it() {
    let fixture = Fixture::new();
    fixture.file("g/p/f/a").file("g/p/b");
    fixture.state(
        "g/p",
        json!({ "entries": [{ "name": "f", "entries": [{ "name": "a", "id": uuid(1) }] }] }),
    );
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let [a, b] = entry_ids(&library, profile, ["f/a", "b"]);
    let stored = |n: u128| uuid(n).to_string().parse::<StoredEntryId>().unwrap();

    let entries = library.entries(profile).unwrap();
    assert_eq!(entries.get(a).unwrap().stored_id(), Some(stored(1)));
    assert_eq!(entries.entry_by_stored_id(stored(1)), Some(a));
    assert_eq!(entries.get(b).unwrap().stored_id(), None);
    assert_eq!(entries.entry_by_stored_id(stored(2)), None);

    library.set_active_save(b).unwrap();
    let entries = library.entries(profile).unwrap();
    let b_id = entries.get(b).unwrap().stored_id().unwrap();
    assert_eq!(entries.entry_by_stored_id(b_id), Some(b));

    let (library, profile) = open_profile(&fixture, "g", "p");
    let [b] = entry_ids(&library, profile, ["b"]);
    let entries = library.entries(profile).unwrap();
    assert_eq!(entries.entry_by_stored_id(b_id), Some(b));
}

#[test]
fn a_different_entry_with_the_same_name_gets_a_new_id() {
    let fixture = Fixture::new();
    fixture.file("g/p/x").file("g/p/y");
    fixture.state(
        "g/p",
        json!({ "entries": [{ "name": "x", "id": uuid(1) }] }),
    );

    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let [x, y] = entry_ids(&library, profile, ["x", "y"]);

    // `x` was replaced by a save with another id, and the file `y` by a
    // folder.
    fixture.remove("g/p/y").file("g/p/y/z");
    fixture.state(
        "g/p",
        json!({ "entries": [{ "name": "x", "id": uuid(2) }] }),
    );
    library.read_profile(profile).unwrap();

    let entries = library.entries(profile).unwrap();
    assert!(entries.get(x).is_none());
    assert!(entries.get(y).is_none());

    let y = entries.entry_by_path("y").unwrap();
    assert!(entries.get(y).unwrap().is_folder());
}

#[test]
fn an_entry_moved_out_of_a_removed_folder_keeps_its_id() {
    let fixture = Fixture::new();
    fixture.file("g/p/f/s");
    fixture.state(
        "g/p",
        json!({ "entries": [{ "name": "f", "entries": [{ "name": "s", "id": uuid(1) }] }] }),
    );

    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let [s] = entry_ids(&library, profile, ["f/s"]);

    fixture.remove("g/p/f").file("g/p/s");
    fixture.state(
        "g/p",
        json!({ "entries": [{ "name": "s", "id": uuid(1) }] }),
    );
    library.read_profile(profile).unwrap();

    let entries = library.entries(profile).unwrap();
    assert_eq!(entries.entry_by_path("s"), Some(s));
    assert_eq!(entries.entry_by_path("f"), None);
}

#[test]
fn a_state_file_that_breaks_and_is_fixed_is_a_problem_only_meanwhile() {
    let fixture = Fixture::new();
    fixture.file("g/p/a").file("g/p/b");
    let state = json!({ "entries": [{ "name": "b", "id": uuid(1) }] });
    fixture.state("g/p", state.clone());

    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let [a, b] = entry_ids(&library, profile, ["a", "b"]);

    fixture.write(&state_file("g/p"), "{");
    library.read_profile(profile).unwrap();
    library.read_profile(profile).unwrap();

    let [problem] = library.problems() else {
        panic!("expected one problem, got {:?}", library.problems());
    };
    assert!(matches!(problem.kind, ProblemKind::Unreadable(_)));

    let entries = library.entries(profile).unwrap();
    assert_eq!(top_level_names(&entries), ["a", "b"]);
    assert_eq!(entry_ids(&library, profile, ["a", "b"]), [a, b]);

    fixture.state("g/p", state);
    library.read_profile(profile).unwrap();

    assert!(library.problems().is_empty());
    let entries = library.entries(profile).unwrap();
    assert_eq!(top_level_names(&entries), ["b", "a"]);
    assert_eq!(entry_ids(&library, profile, ["a", "b"]), [a, b]);
}

#[test]
fn reading_a_game_again_keeps_the_profiles_still_there() {
    let fixture = Fixture::new();
    fixture.file("g/p1/e").folder("g/p2");
    fixture.write(&state_file("g/p2"), "{");

    let (mut library, p1) = open_profile(&fixture, "g", "p1");
    let [e] = entry_ids(&library, p1, ["e"]);
    let game = library.game_by_name("g").unwrap();
    let p2 = game.profile_by_name("p2").unwrap().id();
    library.read_profile(p2).unwrap();
    assert_eq!(library.problems().len(), 1);

    fixture.remove("g/p2").folder("g/p3");
    library.read_game(game_id(&library, "g")).unwrap();

    assert!(matches!(
        library.profile(p2),
        Err(Error::StaleId {
            kind: IdKind::Profile
        })
    ));
    assert!(library.problems().is_empty());

    assert_eq!(entry_ids(&library, p1, ["e"]), [e]);

    let game = library.game_by_name("g").unwrap();
    assert!(!game.profile_by_name("p3").unwrap().is_read());
}

#[test]
fn reading_the_games_again_keeps_the_games_still_there() {
    let fixture = Fixture::new();
    fixture.folder("a/p").folder("b");
    fixture.state("", json!({ "active_game": "a" }));
    fixture.write(&state_file("b"), "{");

    let mut library = fixture.open();
    let [a, b] = ["a", "b"].map(|name| game_id(&library, name));
    library.read_game(a).unwrap();
    library.read_game(b).unwrap();
    assert_eq!(library.problems().len(), 1);

    fixture.remove("b").folder("c");
    fixture.state("", json!({ "active_game": "c" }));
    library.read_games().unwrap();

    assert!(matches!(
        library.game(b),
        Err(Error::StaleId { kind: IdKind::Game })
    ));
    assert!(library.problems().is_empty());

    assert_eq!(game_id(&library, "a"), a);
    assert!(library.game(a).unwrap().profiles().is_some());
    assert_eq!(library.active_game(), Some(game_id(&library, "c")));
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
fn iter_yields_every_entry_with_folders_before_their_entries() {
    let fixture = Fixture::new();
    fixture.file("g/p/a/b/s").file("g/p/a/t").file("g/p/c");

    let (library, profile) = open_profile(&fixture, "g", "p");
    let entries = library.entries(profile).unwrap();
    let paths = (entries.iter())
        .map(|id| entries.relative_path(id).unwrap())
        .collect::<Vec<_>>();

    assert_eq!(paths, ["a", "a/b", "a/b/s", "a/t", "c"]);
}

#[test]
fn siblings_stop_at_both_ends_of_their_folder() {
    let fixture = Fixture::new();
    fixture.file("g/p/f/x").file("g/p/f/z").file("g/p/y");

    let (library, profile) = open_profile(&fixture, "g", "p");
    let entries = library.entries(profile).unwrap();
    let [f, x, z, y] = ["f", "f/x", "f/z", "y"].map(|path| entries.entry_by_path(path).unwrap());

    assert_eq!(entries.next_sibling(x), Some(z));
    assert_eq!(entries.previous_sibling(z), Some(x));
    // Not the folder's own siblings, nor the folder.
    assert_eq!(entries.next_sibling(z), None);
    assert_eq!(entries.previous_sibling(x), None);

    assert_eq!(entries.next_sibling(f), Some(y));
    assert_eq!(entries.previous_sibling(y), Some(f));
    assert_eq!(entries.next_sibling(y), None);
    assert_eq!(entries.previous_sibling(f), None);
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
        let s = (library.entries(profile).unwrap())
            .entry_by_path("f/s")
            .unwrap();

        // Reading it again fails the same way, but keeps what was read.
        fs::set_permissions(&folder, Permissions::from_mode(0o000)).unwrap();
        let result = library.read_profile(profile);
        fs::set_permissions(&folder, Permissions::from_mode(0o755)).unwrap();

        assert!(matches!(result, Err(Error::ReadFolder { .. })));
        let entries = library.entries(profile).unwrap();
        assert_eq!(entries.entry_by_path("f/s"), Some(s));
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
