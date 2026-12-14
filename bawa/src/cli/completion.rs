use crate::fuzzy_finder;
use bawa_core::{Game, SaveLibrary, default_state_dir};
use clap_complete::CompletionCandidate;
use std::ffi::OsStr;

/// Opens the library. `None` if that fails, so completion offers nothing
/// instead of failing.
fn open_library() -> Option<SaveLibrary> {
    SaveLibrary::open(default_state_dir()?).ok()
}

/// Reads the library's active game and returns it.
fn read_active_game(library: &mut SaveLibrary) -> Option<&Game> {
    let game = library.active_game()?;
    library.read_game(game).ok()?;

    library.game(game).ok()
}

/// Offers the names starting with `current`, ignoring case.
fn names<'a>(
    names: impl Iterator<Item = &'a OsStr>,
    current: &OsStr,
    help: &'static str,
) -> Vec<CompletionCandidate> {
    let Some(current) = current.to_str() else {
        return Vec::new();
    };
    let current = &current.to_lowercase();

    names
        .map(OsStr::to_string_lossy)
        .filter(|name| name.to_lowercase().starts_with(current))
        .map(|name| CompletionCandidate::new(name.into_owned()).help(Some(help.into())))
        .collect()
}

pub fn game_completer(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(library) = open_library() else {
        return Vec::new();
    };

    names(library.games().map(Game::name), current, "Game")
}

pub fn profile_completer(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(mut library) = open_library() else {
        return Vec::new();
    };
    let Some(game) = read_active_game(&mut library) else {
        return Vec::new();
    };

    let profiles = game.profiles().into_iter().flatten();
    names(profiles.map(|profile| profile.name()), current, "Profile")
}

/// Offers the paths of the active profile's entries that fuzzily match
/// `current`, best first. Folder paths end with `/`. Entries whose path isn't
/// valid UTF-8 aren't offered.
pub fn entry_completer(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(pattern) = current.to_str() else {
        return Vec::new();
    };
    let pattern = pattern.trim_start_matches(['\'', '"']);

    let Some(mut library) = open_library() else {
        return Vec::new();
    };
    let Some(profile) = read_active_game(&mut library).and_then(Game::active_profile) else {
        return Vec::new();
    };
    if library.read_profile(profile).is_err() {
        return Vec::new();
    }
    let Ok(entries) = library.entries(profile) else {
        return Vec::new();
    };

    let paths: Vec<String> = (entries.iter())
        .filter_map(|id| {
            let mut path = entries.relative_path(id)?;

            if entries.get(id)?.is_folder() {
                path.push('/');
            }

            Some(path)
        })
        .collect();

    fuzzy_finder::non_interactive(&paths, pattern)
        .into_iter()
        .map(|path| {
            let depth = path.trim_end_matches('/').matches('/').count();
            let help = if path.ends_with('/') {
                "Folder"
            } else {
                "Save File"
            };

            CompletionCandidate::new(path)
                .help(Some(help.into()))
                .display_order(Some(depth))
        })
        .collect()
}
