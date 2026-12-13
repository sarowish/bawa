//! Tests of catching up with changes, with a real watcher.

mod common;

use bawa_core::{Parent, Position, SaveLibrary};
use common::{Fixture, drain, open_profile};
use serde_json::{Value, json};
use std::{
    fs,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

/// How long to wait for the watcher to report a change: far longer than it
/// should take, so a slow machine doesn't fail the test.
const DEADLINE: Duration = Duration::from_secs(5);

/// Starts watching `library`, and returns the channel its watch wakes.
fn watch(library: &mut SaveLibrary) -> Receiver<()> {
    let (sender, receiver) = mpsc::channel();
    library
        .watch(move || {
            let _ = sender.send(());
        })
        .unwrap();
    receiver
}

/// Catches up each time the watch wakes, until the changes reported
/// so far include `expected`, or the deadline passes. Returns the changes,
/// described as [`drain`] does.
fn catch_up_until(
    library: &mut SaveLibrary,
    fixture: &Fixture,
    woken: &Receiver<()>,
    expected: &str,
) -> Vec<String> {
    let deadline = Instant::now() + DEADLINE;
    let mut changes = Vec::new();

    while !changes.iter().any(|change| change == expected) {
        let left = deadline.saturating_duration_since(Instant::now());
        if woken.recv_timeout(left).is_err() {
            break;
        }

        library.catch_up().unwrap();
        changes.extend(drain(library, fixture.path()));
    }

    changes
}

/// Waits for the wake-up that starting the watch causes, and catches up.
fn catch_up_on_start(library: &mut SaveLibrary, woken: &Receiver<()>) {
    woken.recv_timeout(DEADLINE).unwrap();
    library.catch_up().unwrap();
}

#[test]
fn a_change_another_process_makes_is_caught_up_with() {
    let fixture = Fixture::new();
    fixture.file("g/p/a");
    let (mut library, _) = open_profile(&fixture, "g", "p");
    library.track_changes(true);
    let woken = watch(&mut library);
    catch_up_on_start(&mut library, &woken);

    let (mut other, profile) = open_profile(&fixture, "g", "p");
    let at = Position::Last(Parent::Profile(profile));
    other.create_folder(at, "f").unwrap();

    let changes = catch_up_until(&mut library, &fixture, &woken, "entry added f");
    assert!(
        changes.iter().any(|change| change == "entry added f"),
        "{changes:?}"
    );
}

#[test]
fn catching_up_causes_no_more_changes() {
    let fixture = Fixture::new();
    fixture.file("g/p/f/s").file("g/p/a");
    fixture.state("", json!({ "active_game": "g" }));
    fixture.state("g", json!({ "active_profile": "p" }));
    fixture.state("g/p", json!({ "entries": [{ "name": "f" }] }));

    let mut library = fixture.open();
    library.read_active().unwrap();
    let woken = watch(&mut library);
    catch_up_on_start(&mut library, &woken);

    // About four times the time the watcher waits for events to stop.
    let wait = Duration::from_secs(1);
    assert_eq!(woken.recv_timeout(wait), Err(RecvTimeoutError::Timeout));
}

#[test]
fn an_entry_another_program_renames_keeps_its_id() {
    let fixture = Fixture::new();
    fixture.file("g/p/a");
    let id = "00000000-0000-0000-0000-00000000000a";
    fixture.state("g/p", json!({ "entries": [{ "name": "a", "id": id }] }));
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    library.track_changes(true);
    let woken = watch(&mut library);
    catch_up_on_start(&mut library, &woken);
    let entry = common::entry(&library, profile, "a");

    let path = |name| fixture.path().join("g/p").join(name);
    fs::rename(path("a"), path("b")).unwrap();

    let changes = catch_up_until(&mut library, &fixture, &woken, "entry renamed a -> b");
    assert!(
        changes
            .iter()
            .any(|change| change == "entry renamed a -> b"),
        "{changes:?}"
    );
    assert_eq!(common::entry(&library, profile, "b"), entry);

    // The id stays stored for other processes, and the next time the profile
    // is opened.
    let state: Value = serde_json::from_slice(&fixture.read_state("g/p")).unwrap();
    assert_eq!(state["entries"], json!([{ "name": "b", "id": id }]));
}
