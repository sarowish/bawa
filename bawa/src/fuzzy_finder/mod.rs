use crate::{
    app::StatefulList,
    input::{Input, handle_key_fuzzy_mode},
    ui,
};
use anyhow::Result;
use crossterm::event::{Event, KeyCode};
use item::Matched;
use nucleo_matcher::{
    Config, Matcher, Utf32String,
    pattern::{CaseMatching, Normalization, Pattern},
};
mod item;
pub mod picker;

/// Finds items by their labels. Each item carries a target of type `T`, such
/// as the entry to jump to.
pub struct FuzzyFinder<T> {
    matcher: Matcher,
    pub input: Input,
    pattern: Pattern,
    /// The items, while the finder is open.
    items: Option<Vec<(Utf32String, T)>>,
    pub matched: StatefulList<Matched>,
    pub total_count: usize,
    pub match_count: usize,
}

/// Returns the paths matching `pattern`, best first.
pub fn non_interactive<'a>(paths: &'a [String], pattern: &str) -> Vec<&'a String> {
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let pattern = Pattern::parse(pattern, CaseMatching::Ignore, Normalization::Smart);
    let matched_paths = pattern.match_list(paths, &mut matcher);

    matched_paths.into_iter().map(|(path, _)| path).collect()
}

impl<T> Default for FuzzyFinder<T> {
    fn default() -> Self {
        Self {
            matcher: Matcher::new(Config::DEFAULT.match_paths()),
            input: Input::new("> "),
            pattern: Pattern::default(),
            items: None,
            matched: StatefulList::with_items(Vec::new()),
            total_count: 0,
            match_count: 0,
        }
    }
}

impl<T> FuzzyFinder<T> {
    /// Opens the finder on `items`, each a label to match and its target.
    pub fn set_items(&mut self, items: Vec<(Utf32String, T)>) {
        self.total_count = items.len();
        self.items = Some(items);
    }

    /// Returns the target of the selected match.
    pub fn selected_target(&self) -> Option<&T> {
        let idx = self.matched.get_selected()?.idx;
        Some(&self.items.as_ref()?[idx].1)
    }

    pub fn reset(&mut self) {
        self.input.set_text("");
        self.items.take();
    }

    pub fn update_matches(&mut self) {
        let Some(items) = &self.items else {
            return;
        };

        self.pattern
            .reparse(&self.input.text, CaseMatching::Smart, Normalization::Smart);

        self.matched.items.clear();

        for (idx, (path, _)) in items.iter().enumerate() {
            let mut indices = Vec::new();
            let score = self
                .pattern
                .indices(path.slice(..), &mut self.matcher, &mut indices);

            if score.is_some() {
                indices.sort_unstable();
                indices.dedup();

                self.matched
                    .items
                    .push(Matched::new(path.to_string(), idx, score, &indices));
            }
        }

        self.match_count = self.matched.items.len();
        self.matched.items.sort_by(|a, b| b.score.cmp(&a.score));
        self.matched.select_first();
    }

    /// Lets the user pick an item in a finder drawn below the command line,
    /// unless there's at most one match, and returns its target.
    pub fn run_inline(&mut self) -> Result<Option<&T>> {
        self.update_matches();

        if self.matched.items.len() > 1 {
            let mut terminal = ui::init_inline(25);

            loop {
                terminal.draw(|f| ui::draw_fuzzy_finder(f, self, f.area()))?;

                if let Event::Key(key) = crossterm::event::read()? {
                    match key.code {
                        KeyCode::Enter => {
                            break;
                        }
                        KeyCode::Esc => {
                            self.matched.state.select(None);
                            break;
                        }
                        _ => handle_key_fuzzy_mode(key, self),
                    }
                }
            }

            terminal.clear()?;
            ui::restore();
        }

        Ok(self.selected_target())
    }

    pub fn is_active(&self) -> bool {
        self.items.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::{Matched, non_interactive};

    #[test]
    fn fuzzy_unicode() {
        let item = Matched::new("türkçe".to_owned(), 0, None, &[1, 2]);

        assert_eq!(
            item.highlight_slices(),
            vec![("t", false), ("ür", true), ("kçe", false)]
        );
    }

    #[test]
    fn fuzzy_unicode2() {
        let item = Matched::new("türkçe".to_owned(), 0, None, &[0]);

        assert_eq!(item.highlight_slices(), vec![("t", true), ("ürkçe", false)]);
    }

    #[test]
    fn fuzzy_postfix() {
        let item = Matched::new("some text".to_owned(), 0, None, &[6, 7, 8]);

        assert_eq!(
            item.highlight_slices(),
            vec![("some t", false), ("ext", true)]
        );
    }

    #[test]
    fn oneshot() {
        let strings = &[
            String::from("Altus Plateau/Godskin Apostle.sl2"),
            String::from("Mt. Gelmir/Godskin Noble.sl2"),
            String::from("Altus Plateau/Leyndell/Goldfrey.sl2"),
        ];

        let matches = non_interactive(strings, "godnob");

        assert_eq!(matches.len(), 1);
    }
}
