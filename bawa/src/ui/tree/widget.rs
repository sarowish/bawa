use super::item::TreeItem;
use crate::entry::Entry;
use bawa_core::tree::{
    NodeId,
    traverse::{Edge, Traverse},
};
use ratatui::{style::Style, widgets::Block};

#[derive(Default)]
pub struct Tree<'a> {
    pub block: Option<Block<'a>>,
    pub items: Vec<TreeItem<'a>>,
    pub style: Style,
    pub highlight_style: Style,
    pub marked_style: Style,
    pub active_style: Style,
}

impl<'a> Tree<'a> {
    pub fn new<T>(items: T) -> Self
    where
        T: IntoIterator<Item: Into<TreeItem<'a>>>,
    {
        Self {
            items: items.into_iter().map(Into::into).collect(),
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

    /// Lists the visible entries of `entries`, showing the children of each
    /// folder `is_expanded` returns `true` for.
    pub fn from_entries(
        entries: &bawa_core::tree::Tree<Entry>,
        is_expanded: impl Fn(NodeId) -> bool,
    ) -> Self {
        let Some(root) = entries.root() else {
            return Self::default();
        };
        let mut items = Vec::new();
        let mut depth = 0;

        for edge in Traverse::new(root, entries).visible(&is_expanded).skip(1) {
            match edge {
                Edge::Start(id) => {
                    let node = &entries[id];
                    let expanded = is_expanded(id);
                    // Nothing follows the entry in its guide column if it's
                    // the last child and none of its children are shown.
                    let last_item = depth != 0
                        && node.next_sibling().is_none()
                        && !(expanded && node.has_children());
                    items.push(TreeItem::new(id, depth, last_item, node, expanded));
                    depth += 1;
                }
                Edge::End(_) => depth -= 1,
            }
        }

        Tree::new(items)
    }
}

#[cfg(test)]
mod tests {
    use super::Tree;
    use crate::entry::Entry;
    use std::fs;

    #[test]
    fn collapsed_last_folder_ends_its_guide_line() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let a_b = a.join("b");
        let a_b_x = a_b.join("x");
        fs::create_dir_all(&a_b).unwrap();
        fs::write(&a_b_x, "").unwrap();

        let mut entries = bawa_core::tree::Tree::default();
        let root_id = entries.add_value(Entry::new(dir.path()));
        let a_id = entries.add_value(Entry::new(&a));
        let a_b_id = entries.add_value(Entry::new(&a_b));
        let a_b_x_id = entries.add_value(Entry::new(&a_b_x));
        entries.append(root_id, a_id);
        entries.append(a_id, a_b_id);
        entries.append(a_b_id, a_b_x_id);

        let widget = Tree::from_entries(&entries, |id| id == a_id);
        let b_row = widget.items.iter().find(|item| item.id == a_b_id).unwrap();

        assert_eq!(b_row.content.lines[0].spans[0].content, "  └ ");
    }
}
