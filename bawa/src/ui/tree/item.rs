use crate::{config::OPTIONS, entry::Entry};
use bawa_core::tree::NodeId;
use ratatui::{
    style::{Color, Style},
    text::{Line, Span, Text},
};

pub struct TreeItem<'a> {
    pub content: Text<'a>,
    pub style: Style,
    pub id: NodeId,
}

impl TreeItem<'_> {
    pub fn new(id: NodeId, depth: usize, last_item: bool, entry: &Entry, expanded: bool) -> Self {
        let indent_guides = if last_item {
            format!("{}  └ ", "  │ ".repeat(depth - 1))
        } else {
            "  │ ".repeat(depth)
        };
        let folder = match (entry.is_folder(), expanded) {
            (true, true) => format!(
                "{} {} ",
                OPTIONS.icons.arrow_open, OPTIONS.icons.folder_open
            ),
            (true, false) => format!(
                "{} {} ",
                OPTIONS.icons.arrow_closed, OPTIONS.icons.folder_closed
            ),
            (false, _) => String::from(" "),
        };

        let line = Line::from(vec![
            Span::styled(indent_guides, Color::DarkGray),
            Span::raw(folder),
            Span::raw(entry.to_string()),
        ]);

        Self {
            content: line.into(),
            style: Style::default(),
            id,
        }
    }
}
