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
        let mut items = Vec::new();
        let mut depth = 0;

        for edge in Traverse::new(NodeId::root(), entries)
            .visible(&is_expanded)
            .skip(1)
        {
            match edge {
                Edge::Start(id) => {
                    let node = &entries[id];
                    let last_item =
                        depth != 0 && node.next_sibling().is_none() && !node.has_children();
                    items.push(TreeItem::new(id, depth, last_item, node, is_expanded(id)));
                    depth += 1;
                }
                Edge::End(_) => depth -= 1,
            }
        }

        Tree::new(items)
    }
}
