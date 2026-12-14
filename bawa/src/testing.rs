//! Builds libraries on disk for tests.

use bawa_core::{ProfileId, SaveLibrary};
use std::fs;
use tempfile::TempDir;

/// Opens a library in a temporary state directory holding the game `g` with
/// the profile `p`, which holds an empty save at each of `paths`, relative
/// to the profile, or a folder for each path ending with `/`. The profile is
/// read, and the directory is removed when the returned `TempDir` is dropped.
pub fn profile_with(paths: &[&str]) -> (TempDir, SaveLibrary, ProfileId) {
    let dir = TempDir::new().unwrap();
    let profile_dir = dir.path().join("g/p");
    fs::create_dir_all(&profile_dir).unwrap();

    for path in paths {
        if let Some(folder) = path.strip_suffix('/') {
            fs::create_dir_all(profile_dir.join(folder)).unwrap();
        } else {
            let path = profile_dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
    }

    let mut library = SaveLibrary::open(dir.path()).unwrap();
    let game = library.game_by_name("g").unwrap().id();
    library.read_game(game).unwrap();
    let profile = (library.game(game).unwrap().profile_by_name("p"))
        .unwrap()
        .id();
    library.read_profile(profile).unwrap();

    (dir, library, profile)
}
