mod common;

use bawa_core::{Error, Parent, Position};
use common::{Fixture, drain, entry, listing, open_profile, state_file};
use serde_json::{Value, json};
use std::{fs, path::PathBuf};
use tempfile::TempDir;
use uuid::Uuid;

/// A game's save file, in a folder of its own outside the state directory.
struct SaveFile {
    _dir: TempDir,
    path: PathBuf,
}

impl SaveFile {
    /// Creates the save file with `contents`, and sets it as the save file
    /// of the game `game` of `fixture`.
    fn new(fixture: &Fixture, game: &str, contents: &str) -> Self {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("ER0000.sl2");
        fs::write(&path, contents).unwrap();
        fixture.state(game, json!({ "save_file_path": path }));

        Self { _dir: dir, path }
    }

    fn read(&self) -> String {
        fs::read_to_string(&self.path).unwrap()
    }
}

fn read_json(fixture: &Fixture, file: &str) -> Value {
    serde_json::from_slice(&fs::read(fixture.path().join(file)).unwrap()).unwrap()
}

#[test]
fn an_imported_save_takes_the_first_free_name_where_asked() {
    let fixture = Fixture::new();
    fixture.write("g/p/ER0000.sl2", "old").file("g/p/f/a");
    let save_file = SaveFile::new(&fixture, "g", "new");
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let f = entry(&library, profile, "f");

    let second = library.import_save(Position::Before(f)).unwrap();
    library
        .import_save(Position::First(Parent::Folder(f)))
        .unwrap();
    let third = library.import_save(Position::Before(f)).unwrap();

    assert_eq!(
        listing(&library, profile),
        [
            "ER0000.sl2",
            "ER0000 (2).sl2",
            "ER0000 (3).sl2",
            "f",
            "f/ER0000.sl2",
            "f/a",
        ]
    );
    assert_eq!(entry(&library, profile, "ER0000 (2).sl2"), second);
    assert_eq!(entry(&library, profile, "ER0000 (3).sl2"), third);
    assert_eq!(
        fs::read_to_string(fixture.path().join("g/p/ER0000.sl2")).unwrap(),
        "old"
    );
    for path in ["g/p/ER0000 (2).sl2", "g/p/f/ER0000.sl2"] {
        assert_eq!(
            fs::read_to_string(fixture.path().join(path)).unwrap(),
            save_file.read()
        );
    }

    let (library, profile) = open_profile(&fixture, "g", "p");
    assert_eq!(
        listing(&library, profile)[..3],
        ["ER0000.sl2", "ER0000 (2).sl2", "ER0000 (3).sl2"]
    );
}

#[cfg(unix)]
#[test]
fn a_save_whose_import_fails_isnt_left_behind() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    fixture.folder("g/p/f");
    let _save_file = SaveFile::new(&fixture, "g", "new");
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let f = entry(&library, profile, "f");

    // State files are written through a temporary file in their folder, so
    // the profile's state can't be written, but the save can still be copied
    // into `f`.
    let folder = fixture.path().join("g/p");
    let set_mode = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    set_mode(0o555);
    if fs::write(folder.join("probe"), "").is_ok() {
        // Running as root, which ignores permissions.
        set_mode(0o755);
        return;
    }

    let result = library.import_save(Position::First(Parent::Folder(f)));
    set_mode(0o755);

    assert!(
        matches!(result, Err(Error::WriteStateFile { .. })),
        "{result:?}"
    );
    assert_eq!(fs::read_dir(folder.join("f")).unwrap().count(), 0);
    assert_eq!(listing(&library, profile), ["f"]);
}

#[test]
fn a_replaced_save_keeps_its_id_and_metadata() {
    let fixture = Fixture::new();
    fixture.write("g/p/s", "old");
    let save_file = SaveFile::new(&fixture, "g", "new");
    let id = Uuid::from_u128(1);
    let state = json!({ "entries": [{ "name": "s", "id": id, "metadata": { "app.run": 3 } }] });
    fixture.state("g/p", state);
    let before = fixture.read_state("g/p");
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let s = entry(&library, profile, "s");
    library.track_changes(true);

    library.replace_save(s).unwrap();

    assert_eq!(
        fs::read_to_string(fixture.path().join("g/p/s")).unwrap(),
        save_file.read()
    );
    assert_eq!(entry(&library, profile, "s"), s);
    assert_eq!(fixture.read_state("g/p"), before);
    assert_eq!(drain(&mut library, fixture.path()), ["save replaced s"]);
}

#[test]
fn loading_copies_the_save_marks_it_active_and_records_it() {
    let fixture = Fixture::new();
    fixture.write("g/p/f/s.sl2", "loaded").file("g/p/t");
    let save_file = SaveFile::new(&fixture, "g", "old");
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let s = entry(&library, profile, "f/s.sl2");
    library.track_changes(true);

    library.load(s, true).unwrap();

    assert_eq!(save_file.read(), "loaded");
    assert_eq!(library.entries(profile).unwrap().active_save(), Some(s));
    assert_eq!(
        drain(&mut library, fixture.path()),
        [
            "stored id given to f",
            "stored id given to f/s.sl2",
            "stored id given to t",
            "active save f/s.sl2",
            "save loaded f/s.sl2",
        ]
    );

    // Making the save active stored an id for it, which the record names.
    let state = read_json(&fixture, &state_file("g/p"));
    let id = &state["entries"][0]["entries"][0]["id"];
    assert_eq!(state["active_save"], "f/s.sl2");
    assert_eq!(
        read_json(&fixture, ".last-load.json"),
        json!({
            "version": { "major": 1, "minor": 0 },
            "sequence": 1,
            "game": "g",
            "profile": "p",
            "save": "f/s.sl2",
            "id": id,
        })
    );

    // Loading the same save again is recorded again.
    library.load(s, true).unwrap();
    assert_eq!(read_json(&fixture, ".last-load.json")["sequence"], 2);
}

#[test]
fn loading_without_marking_writes_nothing_in_the_profile() {
    let fixture = Fixture::new();
    fixture.write("g/p/s", "loaded");
    let save_file = SaveFile::new(&fixture, "g", "old");
    let (mut library, profile) = open_profile(&fixture, "g", "p");

    library.load(entry(&library, profile, "s"), false).unwrap();

    assert_eq!(save_file.read(), "loaded");
    assert!(!fixture.path().join(state_file("g/p")).exists());
    // No id was ever stored for the save.
    let record = read_json(&fixture, ".last-load.json");
    assert_eq!(
        (record["save"].as_str(), record.get("id")),
        (Some("s"), None)
    );
}

#[cfg(unix)]
#[test]
fn loading_writes_the_games_save_file_in_place() {
    use std::os::unix::fs::MetadataExt;

    let fixture = Fixture::new();
    fixture.write("g/p/s", "loaded");
    let save_file = SaveFile::new(&fixture, "g", "old");
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let inode = fs::metadata(&save_file.path).unwrap().ino();

    library.load(entry(&library, profile, "s"), false).unwrap();

    assert_eq!(fs::metadata(&save_file.path).unwrap().ino(), inode);
}

#[test]
fn a_save_is_loaded_even_if_its_profiles_state_file_has_a_problem() {
    let fixture = Fixture::new();
    fixture.write("g/p/s", "loaded");
    fixture.write(&state_file("g/p"), "{");
    let save_file = SaveFile::new(&fixture, "g", "old");
    let (mut library, profile) = open_profile(&fixture, "g", "p");

    let error = library
        .load(entry(&library, profile, "s"), true)
        .unwrap_err();

    let Error::LoadNotRecorded { source } = &error else {
        panic!("{error:?}");
    };
    assert!(
        matches!(**source, Error::StateNotWritable { .. }),
        "{error:?}"
    );
    assert_eq!(save_file.read(), "loaded");
    assert_eq!(fixture.read_state("g/p"), b"{");
}

#[cfg(unix)]
#[test]
fn a_save_file_path_led_into_the_state_directory_since_it_was_set_is_refused() {
    use bawa_core::InvalidSaveFilePathReason;

    let fixture = Fixture::new();
    fixture.write("g/p/s", "loaded").write("g/p/t", "kept");
    let dir = TempDir::new().unwrap();
    let link = dir.path().join("link");
    fixture.state("g", json!({ "save_file_path": link.join("t") }));
    let (mut library, profile) = open_profile(&fixture, "g", "p");

    // The link was a missing folder when the path was set.
    std::os::unix::fs::symlink(fixture.path().join("g/p"), &link).unwrap();
    let error = library
        .load(entry(&library, profile, "s"), false)
        .unwrap_err();

    assert!(
        matches!(
            error,
            Error::InvalidSaveFilePath {
                reason: InvalidSaveFilePathReason::InsideStateDir,
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(
        fs::read_to_string(fixture.path().join("g/p/t")).unwrap(),
        "kept"
    );
}

#[test]
fn a_game_without_a_save_file_path_has_nothing_to_load_or_import() {
    let fixture = Fixture::new();
    fixture.write("g/p/s", "save");
    let (mut library, profile) = open_profile(&fixture, "g", "p");

    let error = library
        .load(entry(&library, profile, "s"), false)
        .unwrap_err();
    assert!(matches!(error, Error::NoSaveFilePath { .. }), "{error:?}");

    let at = Position::Last(Parent::Profile(profile));
    let error = library.import_save(at).unwrap_err();
    assert!(matches!(error, Error::NoSaveFilePath { .. }), "{error:?}");
}
