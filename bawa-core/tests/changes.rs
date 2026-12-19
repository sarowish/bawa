mod common;

use bawa_core::{Change, Parent, Position};
use common::{Fixture, drain, entry, open_profile, state_file};
use serde_json::json;
use uuid::Uuid;

#[test]
fn reading_something_for_the_first_time_reports_nothing() {
    let fixture = Fixture::new();
    fixture.file("g/p/f/s").folder("g/q");
    fixture.state("", json!({ "active_game": "g" }));
    fixture.state("g", json!({ "active_profile": "p" }));
    fixture.state("g/p", json!({ "active_save": "f/s" }));

    let mut library = fixture.open();
    library.track_changes(true);
    library.read_active().unwrap();

    assert_eq!(drain(&mut library, fixture.path()), Vec::<String>::new());
}

#[test]
fn reading_a_profile_again_reports_what_another_process_changed() {
    let [f, a, b, c, d, x, y] = [1, 2, 3, 4, 5, 6, 7].map(Uuid::from_u128);
    let fixture = Fixture::new();
    fixture.file("g/p/f/a").file("g/p/f/b").file("g/p/c");
    fixture.file("g/p/d").file("g/p/x").file("g/p/y");
    fixture.state(
        "g/p",
        json!({
            "active_save": "c",
            "entries": [
                { "name": "f", "id": f, "entries": [{ "name": "a", "id": a }, { "name": "b", "id": b }] },
                { "name": "c", "id": c },
                { "name": "d", "id": d },
                { "name": "x", "id": x },
                { "name": "y" },
            ],
        }),
    );

    let (mut library, profile) = open_profile(&fixture, "g", "p");
    library.track_changes(true);

    fixture.remove("g/p/f").remove("g/p/c").remove("g/p/d");
    fixture.file("g/p/c2").file("g/p/h/d").file("g/p/e");
    // `y` gets an id, and `x` loses its own, as if the file was edited by
    // hand.
    fixture.state(
        "g/p",
        json!({
            "active_save": "h/d",
            "entries": [
                { "name": "x" },
                { "name": "c2", "id": c },
                { "name": "h", "entries": [{ "name": "d", "id": d }] },
                { "name": "y", "id": y },
            ],
        }),
    );
    library.read_profile(profile).unwrap();

    assert_eq!(
        drain(&mut library, fixture.path()),
        [
            "entry removed f/b",
            "entry removed f/a",
            "entry removed f",
            "stored id taken from x",
            "entry renamed c -> c2",
            "entry added h",
            "entry moved h/d",
            "stored id given to y",
            "entry added e",
            "entries reordered at the top",
            "active save h/d",
        ]
    );
}

#[test]
fn a_problem_is_reported_when_found_and_when_cleared() {
    let fixture = Fixture::new();
    fixture.file("g/p/a").file("g/p/b");
    let state = json!({ "entries": [{ "name": "b" }] });
    fixture.state("g/p", state.clone());

    let (mut library, profile) = open_profile(&fixture, "g", "p");
    library.track_changes(true);

    // Unreadable, the state no longer orders the entries.
    fixture.write(&state_file("g/p"), "{");
    library.read_profile(profile).unwrap();
    library.read_profile(profile).unwrap();

    assert_eq!(
        drain(&mut library, fixture.path()),
        [
            "entries reordered at the top",
            "problem found g/p/.state.json"
        ]
    );

    fixture.state("g/p", state);
    library.read_profile(profile).unwrap();

    assert_eq!(
        drain(&mut library, fixture.path()),
        [
            "entries reordered at the top",
            "problem cleared g/p/.state.json"
        ]
    );
}

#[test]
fn an_operation_reports_what_another_process_changed_first() {
    let fixture = Fixture::new();
    let save_file = fixture.path().join("../save.sl2");
    let mut other = fixture.open();
    let mut library = fixture.open();
    library.track_changes(true);

    other.create_game("x", &save_file).unwrap();
    library.create_game("y", &save_file).unwrap();

    assert_eq!(
        drain(&mut library, fixture.path()),
        ["game added x", "game added y"]
    );
}

#[test]
fn deleting_the_active_profile_reports_its_entries_removed_first() {
    let fixture = Fixture::new();
    fixture.file("g/p/f/s").folder("g/q");
    fixture.state("g", json!({ "active_profile": "p" }));

    let (mut library, profile) = open_profile(&fixture, "g", "p");
    library.track_changes(true);
    library.delete_profile(profile).unwrap();

    assert_eq!(
        drain(&mut library, fixture.path()),
        [
            "entry removed f/s",
            "entry removed f",
            "profile removed p",
            "no active profile of g",
        ]
    );

    // Stopping drops what wasn't drained.
    let game = library.game_by_name("g").unwrap().id();
    library.create_profile(game, "r").unwrap();
    library.track_changes(false);
    library.track_changes(true);
    assert_eq!(drain(&mut library, fixture.path()), Vec::<String>::new());
}

#[test]
fn reordering_a_folder_reports_that_folder_and_moving_reports_the_entry() {
    let fixture = Fixture::new();
    fixture.file("g/p/f/a").file("g/p/f/b").file("g/p/s");
    // With ids already stored, moving gives none, so it reports only the move.
    let ids = [1, 2, 3, 4].map(Uuid::from_u128);
    let entries = json!([
        { "name": "f", "id": ids[0], "entries": [{ "name": "a", "id": ids[1] }, { "name": "b", "id": ids[2] }] },
        { "name": "s", "id": ids[3] },
    ]);
    fixture.state("g/p", json!({ "entries": entries }));
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let [f, a, b, s] = ["f", "f/a", "f/b", "s"].map(|path| entry(&library, profile, path));
    library.track_changes(true);

    library.move_entries([b], Position::Before(a)).unwrap();
    let changes = library.drain_changes().collect::<Vec<_>>();
    assert!(
        matches!(
            changes[..],
            [Change::EntriesReordered {
                parent: Parent::Folder(folder)
            }] if folder == f
        ),
        "{changes:?}"
    );

    library
        .move_entries([s], Position::Last(Parent::Folder(f)))
        .unwrap();
    assert_eq!(drain(&mut library, fixture.path()), ["entry moved f/s"]);
}

#[test]
fn writing_a_profile_reports_the_ids_it_gives_and_a_removed_entry_carries_its_own() {
    let fixture = Fixture::new();
    fixture.file("g/p/s");
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let s = entry(&library, profile, "s");
    library.track_changes(true);

    // Writing the profile's state gives `s` an id. The new folder has one
    // from the start, so it's only reported as added.
    let f = library
        .create_folder(Position::Last(Parent::Profile(profile)), "f")
        .unwrap();
    let [s_id, f_id] = {
        let entries = library.entries(profile).unwrap();
        [s, f].map(|id| entries.get(id).unwrap().stored_id())
    };
    assert!(s_id.is_some() && f_id.is_some());

    let changes = library.drain_changes().collect::<Vec<_>>();
    assert!(
        matches!(
            &changes[..],
            [
                Change::StoredIdChanged { entry: s_ref, old: None },
                Change::EntryAdded(f_ref),
            ] if (s_ref.id, s_ref.stored_id, f_ref.id, f_ref.stored_id) == (s, s_id, f, f_id)
        ),
        "{changes:?}"
    );

    library.delete_entries([s]).unwrap();
    let changes = library.drain_changes().collect::<Vec<_>>();
    assert!(
        matches!(&changes[..], [Change::EntryRemoved(s_ref)] if s_ref.stored_id == s_id),
        "{changes:?}"
    );
}
