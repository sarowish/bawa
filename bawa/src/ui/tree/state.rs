use crate::config::OPTIONS;
use bawa_core::{Entries, Entry, EntryId};
use std::collections::HashSet;

/// An entry shown in the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: EntryId,
    /// 0 for top-level entries.
    pub depth: usize,
    pub name: String,
    pub is_folder: bool,
    /// Whether the entry is a folder whose entries are shown.
    pub expanded: bool,
    /// Whether nothing follows the entry in its guide column: it's the last
    /// entry in its folder, and none of its own entries are shown below it.
    pub ends_guide: bool,
}

/// Lists the entries shown in the tree: the top-level entries, and below
/// them the entries of each folder `is_expanded` returns `true` for.
pub fn rows(entries: &Entries, is_expanded: impl Fn(EntryId) -> bool) -> Vec<Row> {
    entries
        .walk(&is_expanded)
        .map(|item| {
            let entry = entries.get(item.id).expect("walked entries exist");
            let expanded = entry.is_folder() && is_expanded(item.id);
            let shows_entries = expanded && entries.children(item.id).next().is_some();

            Row {
                id: item.id,
                depth: item.depth,
                name: display_name(entry),
                is_folder: entry.is_folder(),
                expanded,
                ends_guide: entries.next_sibling(item.id).is_none() && !shows_entries,
            }
        })
        .collect()
}

/// Returns the entry's name as the tree shows it.
pub fn display_name(entry: &Entry) -> String {
    let name = entry.name();

    if OPTIONS.hide_extensions && !entry.is_folder() {
        std::path::Path::new(name).file_stem().unwrap_or(name)
    } else {
        name
    }
    .to_string_lossy()
    .into_owned()
}

/// What the tree of a profile shows, and what's selected and marked in it.
#[derive(Default)]
pub struct TreeState {
    pub selected: Option<EntryId>,
    pub offset: usize,
    pub marked: HashSet<EntryId>,
    /// The folders whose entries are shown.
    pub expanded: HashSet<EntryId>,
    /// The entries shown, as of the last [`sync`](Self::sync).
    pub rows: Vec<Row>,
}

impl TreeState {
    /// Returns the state of a profile shown for the first time: its active
    /// save is selected, with the folders it's in expanded, or the first
    /// entry if it has none.
    pub fn new(entries: &Entries) -> Self {
        let mut state = Self {
            selected: entries.active_save(),
            ..Self::default()
        };
        state.sync(entries);
        state
    }

    /// Brings the state up to date with `entries`, the profile's entries as
    /// they are now, and lists the rows shown again.
    ///
    /// Marks and folds of entries that are gone are forgotten. A selected
    /// entry that's still there stays selected, wherever it went, and the
    /// folders it's in are expanded so it's shown. If it's gone, the nearest
    /// row before it that's still there is selected instead, or if there's
    /// none, the nearest one after it, among the rows shown until now. If
    /// nothing is selected, the first row is.
    pub fn sync(&mut self, entries: &Entries) {
        self.marked.retain(|id| entries.get(*id).is_some());
        self.expanded
            .retain(|id| entries.get(*id).is_some_and(Entry::is_folder));

        if let Some(selected) = self.selected {
            if entries.get(selected).is_some() {
                self.expanded.extend(entries.ancestors(selected));
            } else {
                self.selected = self.nearest_remaining(selected, entries);
            }
        }

        self.rows = rows(entries, |id| self.expanded.contains(&id));

        if self.selected.is_none() {
            self.selected = self.rows.first().map(|row| row.id);
        }
    }

    /// Returns the row nearest to the row of `id` that's still in `entries`:
    /// the nearest one before it, or if there's none, after it.
    fn nearest_remaining(&self, id: EntryId, entries: &Entries) -> Option<EntryId> {
        let index = self.position(id)?;
        let (before, after) = (&self.rows[..index], &self.rows[index + 1..]);

        (before.iter().rev())
            .chain(after)
            .find(|row| entries.get(row.id).is_some())
            .map(|row| row.id)
    }

    /// Returns the index of the row of `id`.
    pub fn position(&self, id: EntryId) -> Option<usize> {
        self.rows.iter().position(|row| row.id == id)
    }

    pub fn selected_row(&self) -> Option<&Row> {
        self.position(self.selected?).map(|index| &self.rows[index])
    }

    /// Selects the next row, or the first one after the last row or if
    /// nothing is selected.
    pub fn select_next(&mut self) {
        let next = (self.selected.and_then(|id| self.position(id))).map_or(0, |index| index + 1);
        self.selected = (self.rows.get(next).or(self.rows.first())).map(|row| row.id);
    }

    /// Selects the previous row, or the last one before the first row or if
    /// nothing is selected.
    pub fn select_prev(&mut self) {
        let previous =
            (self.selected.and_then(|id| self.position(id))).and_then(|index| index.checked_sub(1));
        self.selected =
            (previous.map_or(self.rows.last(), |index| self.rows.get(index))).map(|row| row.id);
    }

    pub fn select_first(&mut self) {
        self.selected = self.rows.first().map(|row| row.id);
    }

    pub fn select_last(&mut self) {
        self.selected = self.rows.last().map(|row| row.id);
    }

    /// Marks the entry, or unmarks it if it's marked.
    pub fn toggle_mark(&mut self, id: EntryId) {
        if !self.marked.remove(&id) {
            self.marked.insert(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TreeState;
    use crate::testing::profile_with;
    use bawa_core::{Parent, Position};
    use std::collections::HashSet;

    #[test]
    fn a_removed_selection_moves_to_the_nearest_row_left_before_it() {
        let (_dir, mut library, profile) = profile_with(&["a", "b/", "b/c", "b/d", "e"]);
        let entries = library.entries(profile).unwrap();
        let [a, b, b_d, e] =
            ["a", "b", "b/d", "e"].map(|path| entries.entry_by_path(path).unwrap());

        let mut state = TreeState {
            selected: Some(b_d),
            marked: HashSet::from([b_d, e]),
            ..TreeState::default()
        };
        state.sync(&entries);

        library.delete_entries([b]).unwrap();
        state.sync(&library.entries(profile).unwrap());

        assert_eq!(state.selected, Some(a));
        assert_eq!(state.marked, HashSet::from([e]));
        assert!(state.expanded.is_empty());
    }

    #[test]
    fn a_removed_first_row_moves_the_selection_to_the_row_after_it() {
        let (_dir, mut library, profile) = profile_with(&["a/", "a/x", "b", "c"]);
        let entries = library.entries(profile).unwrap();
        let [a, b] = ["a", "b"].map(|path| entries.entry_by_path(path).unwrap());

        let mut state = TreeState {
            selected: Some(a),
            expanded: HashSet::from([a]),
            ..TreeState::default()
        };
        state.sync(&entries);

        library.delete_entries([a]).unwrap();
        state.sync(&library.entries(profile).unwrap());

        assert_eq!(state.selected, Some(b));
    }

    #[test]
    fn a_selection_moved_into_a_collapsed_folder_stays_selected_and_shown() {
        let (_dir, mut library, profile) = profile_with(&["f/", "s"]);
        let entries = library.entries(profile).unwrap();
        let [f, s] = ["f", "s"].map(|path| entries.entry_by_path(path).unwrap());

        let mut state = TreeState {
            selected: Some(s),
            ..TreeState::default()
        };
        state.sync(&entries);

        library
            .move_entries([s], Position::First(Parent::Folder(f)))
            .unwrap();
        state.sync(&library.entries(profile).unwrap());

        assert_eq!(state.selected, Some(s));
        assert!(state.position(s).is_some());
    }

    #[test]
    fn a_profile_shown_first_starts_on_its_active_save() {
        let (_dir, mut library, profile) = profile_with(&["a", "f/", "f/s"]);
        let s = library.entries(profile).unwrap().entry_by_path("f/s");
        library.set_active_save(s.unwrap()).unwrap();

        let state = TreeState::new(&library.entries(profile).unwrap());

        assert_eq!(state.selected, s);
        assert!(state.position(s.unwrap()).is_some());
    }
}
