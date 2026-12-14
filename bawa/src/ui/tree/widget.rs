use super::{item::TreeItem, state::Row};
use bawa_core::EntryId;
use ratatui::{style::Style, widgets::Block};

#[derive(Default)]
pub struct Tree<'a> {
    pub block: Option<Block<'a>>,
    pub items: Vec<TreeItem>,
    pub style: Style,
    pub highlight_style: Style,
    pub marked_style: Style,
    pub active_style: Style,
}

impl<'a> Tree<'a> {
    /// Lists `rows`, marking the row of the `active` save.
    pub fn new(rows: &[Row], active: Option<EntryId>) -> Self {
        Self {
            items: (rows.iter())
                .map(|row| TreeItem::new(row, Some(row.id) == active))
                .collect(),
            ..Self::default()
        }
    }

    pub fn block(mut self, block: Block<'a>) -> Self {
        self.block = Some(block);
        self
    }

    pub fn highlight_style(mut self, style: Style) -> Self {
        self.highlight_style = style;
        self
    }

    pub fn marked_style(mut self, style: Style) -> Self {
        self.marked_style = style;
        self
    }

    pub fn active_style(mut self, style: Style) -> Self {
        self.active_style = style;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::Tree;
    use crate::{testing::profile_with, ui::tree::state::rows};

    #[test]
    fn collapsed_last_folder_ends_its_guide_line() {
        let (_dir, library, profile) = profile_with(&["a/b/x"]);
        let entries = library.entries(profile).unwrap();
        let [a, a_b] = ["a", "a/b"].map(|path| entries.entry_by_path(path).unwrap());

        let widget = Tree::new(&rows(&entries, |id| id == a), None);
        let b_row = widget.items.iter().find(|item| item.id == a_b).unwrap();

        assert_eq!(b_row.content.spans[0].content, "  └ ");
    }
}
