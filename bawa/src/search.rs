use crate::{app::App, config::OPTIONS, game_creation::Step, input::Mode};
use bawa_core::{EntryId, GameId, ProfileId};
use nucleo_matcher::{
    Matcher, Utf32String,
    pattern::{AtomKind, CaseMatching, Normalization, Pattern},
};

#[derive(Default, Copy, Clone)]
pub enum Context {
    #[default]
    Normal,
    GameSelection,
    GameCreation,
    ProfileSelection,
}

pub enum Direction {
    Forward,
    Backward,
}

/// Where a search started: the item that was selected. Items that can
/// change while searching, because the library catches up with other
/// processes, are remembered by id.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Entry(EntryId),
    Game(GameId),
    Profile(ProfileId),
    /// The index in a list of the game creation wizard, which doesn't change
    /// while it's shown.
    Index(usize),
}

#[derive(Default)]
pub struct Search {
    matcher: Matcher,
    pub matches: Vec<usize>,
    pub pattern: String,
    pub start: Option<Start>,
}

impl Search {
    /// Searches for `pattern` in the list and the given direction, starting
    /// after or before the item at `start_idx`. Returns the index of the
    /// first match.
    ///
    /// # Examples
    ///
    /// ```
    /// # use bawa::search::{Search, Direction};
    /// # use nucleo_matcher::Utf32String;
    ///
    /// let mut search = Search::default();
    /// search.pattern = String::from("ap");
    ///
    /// let list = ["apple", "pineapple", "clementine"]
    ///     .iter()
    ///     .map(|s| Utf32String::from(*s))
    ///     .collect::<Vec<_>>();
    ///
    /// let idx = search.search(&list, None, Direction::Forward);
    /// assert_eq!(idx, Some(0));
    ///
    /// let idx = search.search(&list, None, Direction::Backward);
    /// assert_eq!(idx, Some(1));
    ///
    /// let idx = search.search(&list, Some(0), Direction::Forward);
    /// assert_eq!(idx, Some(1));
    /// ```
    pub fn search(
        &mut self,
        list: &[Utf32String],
        start_idx: Option<usize>,
        direction: Direction,
    ) -> Option<usize> {
        let pattern = Pattern::new(
            &self.pattern,
            CaseMatching::Smart,
            Normalization::Smart,
            AtomKind::Substring,
        );

        self.matches = list
            .iter()
            .enumerate()
            .filter(|(_, s)| pattern.score(s.slice(..), &mut self.matcher).is_some())
            .map(|(idx, _)| idx)
            .collect();

        match direction {
            Direction::Forward => self.next_match(start_idx),
            Direction::Backward => self.previous_match(start_idx),
        }
    }

    /// Returns the index of the first match after `start_idx` or the first match if it is `None`.
    pub fn next_match(&self, start_idx: Option<usize>) -> Option<usize> {
        start_idx
            .and_then(|start| self.matches.iter().find(|idx| **idx > start))
            .or(self.matches.first())
            .copied()
    }

    /// Returns the index of the first match before `start_idx` or the last match if it is `None`.
    pub fn previous_match(&self, start_idx: Option<usize>) -> Option<usize> {
        start_idx
            .and_then(|start| self.matches.iter().rev().find(|idx| **idx < start))
            .or(self.matches.last())
            .copied()
    }

    /// Returns true if the pattern isn't empty and there isn't a match.
    pub fn no_match(&self) -> bool {
        !self.pattern.is_empty() && self.matches.is_empty()
    }
}

impl App {
    pub fn search_new_pattern(&mut self) {
        self.take_input(Mode::Search(self.mode.search_context()));
        self.search.start = self.search_start();
    }

    pub fn run_search(&mut self, direction: Direction) {
        if self.search.pattern.is_empty() {
            self.jump_to_start();
            return;
        }

        let items = self.search_items();
        let start_idx = self.search.start.and_then(|start| self.search_index(start));

        if let Some(idx) = self.search.search(&items, start_idx, direction) {
            self.message.clear();
            self.jump_to_match(idx);
        } else {
            self.jump_to_start();

            // While the pattern is being typed, the input turns red instead.
            if !matches!(self.mode, Mode::Search(_)) {
                self.message
                    .set_error(&format!("Pattern not found: {}", self.search.pattern));
            }
        }
    }

    pub fn complete_search(&mut self) {
        self.search.pattern = self.extract_input();

        if !OPTIONS.incremental_search {
            self.run_search(Direction::Forward);
        }

        if self.search.no_match() {
            self.message
                .set_error(&format!("Pattern not found: {}", self.search.pattern));
        }

        self.search.start = None;
    }

    pub fn abort_search(&mut self) {
        self.close_input();
        self.jump_to_start();
        self.search.start = None;
        self.search.pattern.clear();
        self.message.clear();
    }

    pub fn repeat_search(&mut self) {
        self.search.start = self.search_start();
        self.run_search(Direction::Forward);
    }

    pub fn repeat_search_reverse(&mut self) {
        self.search.start = self.search_start();
        self.run_search(Direction::Backward);
    }

    /// Returns the texts searched in the list the search is in, in order.
    fn search_items(&self) -> Vec<Utf32String> {
        match self.mode.search_context() {
            Context::Normal => (self.tree().into_iter())
                .flat_map(|tree| &tree.rows)
                .map(|row| Utf32String::from(row.name.as_str()))
                .collect(),
            Context::ProfileSelection => (self.profile_names().into_iter())
                .map(Utf32String::from)
                .collect(),
            Context::GameSelection => (self.game_names().into_iter())
                .map(Utf32String::from)
                .collect(),
            Context::GameCreation => match &self.game_creation.step {
                Step::Presets(presets) => presets
                    .items
                    .iter()
                    .map(|p| Utf32String::from(p.to_string()))
                    .collect(),
                Step::SaveFileLocations(paths) => paths
                    .items
                    .iter()
                    .map(|p| Utf32String::from(p.to_owned()))
                    .collect(),
                _ => unreachable!(),
            },
        }
    }

    /// Returns the item selected in the list the search is in.
    fn search_start(&self) -> Option<Start> {
        match self.mode.search_context() {
            Context::Normal => self.tree()?.selected.map(Start::Entry),
            Context::ProfileSelection => self.profiles.selected.map(Start::Profile),
            Context::GameSelection => self.games.selected.map(Start::Game),
            Context::GameCreation => match &self.game_creation.step {
                Step::Presets(presets) => &presets.state,
                Step::SaveFileLocations(paths) => &paths.state,
                _ => unreachable!(),
            }
            .selected()
            .map(Start::Index),
        }
    }

    /// Returns the index of `start` in the list the search is in, if it's
    /// still there.
    fn search_index(&self, start: Start) -> Option<usize> {
        match start {
            Start::Entry(id) => self.tree()?.position(id),
            Start::Game(id) => self.games.position(id),
            Start::Profile(id) => self.profiles.position(id),
            Start::Index(index) => Some(index),
        }
    }

    /// Selects the item the search started from, if it's still there.
    fn jump_to_start(&mut self) {
        if let Some(index) = self.search.start.and_then(|start| self.search_index(start)) {
            self.jump_to_match(index);
        }
    }

    /// Selects the item at `idx` in the list the search is in.
    pub fn jump_to_match(&mut self, idx: usize) {
        match self.mode.search_context() {
            Context::Normal => {
                if let Some(tree) = self.tree_mut() {
                    tree.selected = tree.rows.get(idx).map(|row| row.id).or(tree.selected);
                }
                self.auto_mark_save_file();
            }
            Context::ProfileSelection => self.profiles.select_index(idx),
            Context::GameSelection => self.games.select_index(idx),
            Context::GameCreation => match &mut self.game_creation.step {
                Step::Presets(presets) => &mut presets.state,
                Step::SaveFileLocations(paths) => &mut paths.state,
                _ => unreachable!(),
            }
            .select(Some(idx)),
        }
    }
}
