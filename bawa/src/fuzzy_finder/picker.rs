//! The items the fuzzy finder lists: saves, labeled by their paths, with
//! the entries to jump to.

use bawa_core::{Entries, EntryId};
use nucleo_matcher::Utf32String;

/// Lists the saves of a profile, labeled by their paths.
pub fn saves(entries: &Entries) -> Vec<(Utf32String, EntryId)> {
    saves_labeled(entries, |path| path)
}

/// Lists the saves of a profile named `profile`, labeled by the profile's
/// name and their paths, for finding saves in every profile of a game.
pub fn saves_in_profile(entries: &Entries, profile: &str) -> Vec<(Utf32String, EntryId)> {
    const MAX_NAME_WIDTH: usize = 20;

    let mut name = profile.to_owned();

    if name.len() > MAX_NAME_WIDTH {
        name = format!(
            "{}...",
            name.chars().take(MAX_NAME_WIDTH).collect::<String>()
        );
    }

    saves_labeled(entries, |path| {
        format!("{name:width$} {path}", width = MAX_NAME_WIDTH + 5)
    })
}

fn saves_labeled(
    entries: &Entries,
    label: impl Fn(String) -> String,
) -> Vec<(Utf32String, EntryId)> {
    (entries.iter())
        .filter(|id| entries.get(*id).is_some_and(|entry| !entry.is_folder()))
        .map(|id| (Utf32String::from(label(display_path(entries, id))), id))
        .collect()
}

/// Returns the entry's path relative to its profile's folder, joined with
/// `/`, with names that aren't valid UTF-8 written lossily.
pub fn display_path(entries: &Entries, id: EntryId) -> String {
    if let Some(path) = entries.relative_path(id) {
        return path;
    }

    let mut ids: Vec<EntryId> = entries.ancestors(id).collect();
    ids.reverse();
    ids.push(id);

    (ids.into_iter())
        .filter_map(|id| entries.get(id))
        .map(|entry| entry.name().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}
