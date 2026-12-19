mod common;

use bawa_core::{EntryId, Error, ImportOptions, Parent, Position, ProfileId, SaveLibrary};
use common::{Fixture, drain, entry, open_profile};
use serde_json::{Map, Value, json};
use std::{
    cell::Cell,
    fs,
    panic::{self, AssertUnwindSafe},
};
use tempfile::TempDir;

/// Returns `value`, which must be a JSON object, as metadata.
fn metadata(value: Value) -> Map<String, Value> {
    let Value::Object(map) = value else {
        panic!("metadata must be an object");
    };
    map
}

fn metadata_of(library: &SaveLibrary, profile: ProfileId, id: EntryId) -> Value {
    let entries = library.entries(profile).unwrap();
    Value::Object(entries.get(id).unwrap().metadata().clone())
}

/// Returns the entry `name` of the profile's state file, at the top level.
fn stored_entry(fixture: &Fixture, folder: &str, name: &str) -> Value {
    let state: Value = serde_json::from_slice(&fixture.read_state(folder)).unwrap();
    let entries = state["entries"].as_array().unwrap();
    (entries.iter())
        .find(|entry| entry["name"] == name)
        .unwrap()
        .clone()
}

/// Sets a save file for the game `g`, in a folder outside the state
/// directory, which the returned value keeps.
fn save_file(fixture: &Fixture) -> TempDir {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("ER0000.sl2");
    fs::write(&path, "save").unwrap();
    fixture.state("g", json!({ "save_file_path": path }));
    dir
}

/// Returns JSON nested `depth` arrays deep.
fn nested(depth: usize) -> Value {
    (0..depth).fold(Value::Null, |value, _| json!([value]))
}

#[test]
fn metadata_is_changed_as_stored_in_one_write_keeping_other_libraries_keys() {
    let fixture = Fixture::new();
    fixture.file("g/p/s");
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let (mut other, other_profile) = open_profile(&fixture, "g", "p");
    let s = entry(&library, profile, "s");

    other
        .update_metadata(entry(&other, other_profile, "s"), |metadata| {
            metadata.insert("other.runs".into(), json!(1));
        })
        .unwrap();

    // `f` sees what the other library stored, though this one didn't read
    // the profile again, and changes several keys at once.
    let stored_id = library
        .update_metadata(s, |metadata| {
            let runs = metadata["other.runs"].as_i64().unwrap();
            metadata.insert("other.runs".into(), json!(runs + 1));
            metadata.insert("app.route".into(), json!("any%"));
            metadata.insert("app.split".into(), json!(3));
        })
        .unwrap();

    let expected = json!({ "other.runs": 2, "app.route": "any%", "app.split": 3 });
    assert_eq!(metadata_of(&library, profile, s), expected);
    let stored = stored_entry(&fixture, "g/p", "s");
    assert_eq!(stored["metadata"], expected);
    assert_eq!(stored["id"], stored_id.to_string());
    assert_eq!(
        library
            .entries(profile)
            .unwrap()
            .get(s)
            .unwrap()
            .stored_id(),
        Some(stored_id)
    );
}

#[cfg(unix)]
#[test]
fn an_update_that_changes_nothing_writes_only_to_give_the_entry_an_id() {
    use std::os::unix::fs::MetadataExt;

    let fixture = Fixture::new();
    fixture.file("g/p/s");
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let s = entry(&library, profile, "s");
    let state_file = fixture.path().join("g/p/.state.json");

    // `s` has no id yet, so the state is written to give it one.
    let stored_id = library.update_metadata(s, |_| {}).unwrap();
    assert_eq!(
        stored_entry(&fixture, "g/p", "s")["id"],
        stored_id.to_string()
    );

    // State files are replaced as a whole, so writing one changes its inode.
    let inode = fs::metadata(&state_file).unwrap().ino();
    library
        .update_metadata(s, |metadata| {
            metadata.insert("app.x".into(), json!(1));
            metadata.remove("app.x");
        })
        .unwrap();
    assert_eq!(fs::metadata(&state_file).unwrap().ino(), inode);
}

#[test]
fn a_failed_update_leaves_the_metadata_as_it_was() {
    let fixture = Fixture::new();
    fixture.file("g/p/s");
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let s = entry(&library, profile, "s");
    library
        .update_metadata(s, |metadata| {
            metadata.insert("app.x".into(), json!(1));
        })
        .unwrap();
    let before = fixture.read_state("g/p");

    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        library.update_metadata(s, |metadata| {
            metadata.insert("app.x".into(), json!(2));
            panic!("the closure failed");
        })
    }));
    assert!(result.is_err());
    assert_eq!(metadata_of(&library, profile, s), json!({ "app.x": 1 }));

    // More nested than a state file can be read back.
    let error = library
        .update_metadata(s, |metadata| {
            metadata.insert("app.x".into(), nested(200));
        })
        .unwrap_err();
    assert!(matches!(error, Error::StateTooDeep { .. }), "{error:?}");
    assert_eq!(metadata_of(&library, profile, s), json!({ "app.x": 1 }));
    assert_eq!(fixture.read_state("g/p"), before);

    // The panic didn't leave the state directory locked.
    library
        .update_metadata(s, |metadata| {
            metadata.insert("app.x".into(), json!(3));
        })
        .unwrap();
}

#[test]
fn metadata_cant_be_set_on_an_entry_the_state_cant_list() {
    let fixture = Fixture::new();
    let chain = ["d"; 32].join("/");
    fixture.file(&format!("g/p/{chain}/s"));
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let folder = entry(&library, profile, &chain);
    let s = entry(&library, profile, &format!("{chain}/s"));
    let called = Cell::new(false);

    // The folder is 32 folders deep, so it's listed, but `s` isn't.
    library
        .update_metadata(folder, |metadata| {
            metadata.insert("app.x".into(), json!(1));
        })
        .unwrap();
    let error = library
        .update_metadata(s, |_| called.set(true))
        .unwrap_err();

    assert!(
        matches!(&error, Error::TooDeepToList { folder } if folder.ends_with(&chain)),
        "{error:?}"
    );
    assert!(!called.get());
}

#[cfg(unix)]
#[test]
fn metadata_cant_be_set_on_an_entry_in_a_folder_whose_name_isnt_utf8() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let fixture = Fixture::new();
    let folder = fixture.path().join("g/p").join(OsStr::from_bytes(b"\xff"));
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("s"), "").unwrap();
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let s = {
        let entries = library.entries(profile).unwrap();
        let folder = entries.top_level().next().unwrap();
        entries.children(folder).next().unwrap()
    };

    let error = library.update_metadata(s, |_| {}).unwrap_err();

    assert!(
        matches!(&error, Error::NotUtf8 { name } if name.as_encoded_bytes() == b"\xff"),
        "{error:?}"
    );
}

#[test]
fn an_imported_save_is_stored_with_its_metadata_and_reported_as_added() {
    let fixture = Fixture::new();
    fixture.folder("g/p");
    let _save_file = save_file(&fixture);
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    library.track_changes(true);
    let options = ImportOptions::new().metadata(metadata(json!({ "app.split": 3 })));

    let save = library
        .import_save_with(Position::Last(Parent::Profile(profile)), options)
        .unwrap();

    assert_eq!(
        metadata_of(&library, profile, save),
        json!({ "app.split": 3 })
    );
    let stored = stored_entry(&fixture, "g/p", "ER0000.sl2");
    assert_eq!(stored["metadata"], json!({ "app.split": 3 }));
    assert_eq!(
        drain(&mut library, fixture.path()),
        ["entry added ER0000.sl2"]
    );
}

#[test]
fn an_import_with_metadata_into_a_folder_too_deep_to_list_copies_nothing() {
    let fixture = Fixture::new();
    let chain = ["d"; 32].join("/");
    fixture.folder(&format!("g/p/{chain}"));
    let _save_file = save_file(&fixture);
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let folder = entry(&library, profile, &chain);
    let at = Position::Last(Parent::Folder(folder));
    let options = ImportOptions::new().metadata(metadata(json!({ "app.split": 3 })));

    let error = library.import_save_with(at, options).unwrap_err();

    assert!(
        matches!(&error, Error::TooDeepToList { folder } if folder.ends_with(&chain)),
        "{error:?}"
    );
    let path = fixture.path().join("g/p").join(&chain);
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);

    // Without metadata, there's nothing to lose.
    library.import_save(at).unwrap();
    assert!(path.join("ER0000.sl2").exists());
}

#[test]
fn an_import_with_metadata_too_deep_to_store_imports_nothing() {
    let fixture = Fixture::new();
    fixture.folder("g/p");
    let _save_file = save_file(&fixture);
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let options = ImportOptions::new().metadata(metadata(json!({ "app.x": nested(200) })));

    let error = library
        .import_save_with(Position::Last(Parent::Profile(profile)), options)
        .unwrap_err();

    assert!(matches!(error, Error::StateTooDeep { .. }), "{error:?}");
    assert!(!fixture.path().join("g/p/ER0000.sl2").exists());
    assert!(
        library
            .entries(profile)
            .unwrap()
            .top_level()
            .next()
            .is_none()
    );
}

#[test]
fn metadata_changes_are_reported_with_the_new_metadata() {
    let fixture = Fixture::new();
    fixture.file("g/p/s");
    let (mut library, profile) = open_profile(&fixture, "g", "p");
    let (mut other, other_profile) = open_profile(&fixture, "g", "p");
    let s = entry(&library, profile, "s");
    // Give `s` its id first, so only the metadata changes below.
    library.update_metadata(s, |_| {}).unwrap();
    library.track_changes(true);

    library
        .update_metadata(s, |metadata| {
            metadata.insert("app.x".into(), json!(1));
        })
        .unwrap();
    assert_eq!(
        drain(&mut library, fixture.path()),
        [r#"metadata of s {"app.x":1}"#]
    );

    other
        .update_metadata(entry(&other, other_profile, "s"), |metadata| {
            metadata.remove("app.x");
            metadata.insert("other.y".into(), json!(2));
        })
        .unwrap();
    library.read_profile(profile).unwrap();
    assert_eq!(
        drain(&mut library, fixture.path()),
        [r#"metadata of s {"other.y":2}"#]
    );
}
