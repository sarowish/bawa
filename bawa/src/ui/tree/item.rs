use super::state::Row;
use crate::config::OPTIONS;
use bawa_core::EntryId;
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};

/// The span holding the entry's name in a [`row_line`].
pub const NAME_SPAN: usize = 2;

/// Writes the row as a line: its indent guides, its folder icon, its name,
/// and ` (*)` after it if it's the active save. The TUI and `bawa list`
/// both show rows this way.
pub fn row_line(row: &Row, active: bool) -> Line<'static> {
    let indent_guides = if row.depth != 0 && row.ends_guide {
        format!("{}  └ ", "  │ ".repeat(row.depth - 1))
    } else {
        "  │ ".repeat(row.depth)
    };
    let folder = match (row.is_folder, row.expanded) {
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

    let mut spans = vec![
        Span::styled(indent_guides, Color::DarkGray),
        Span::raw(folder),
        Span::raw(row.name.clone()),
    ];

    if active {
        spans.push(Span::raw(" (*)"));
    }

    Line::from(spans)
}

pub struct TreeItem {
    pub content: Line<'static>,
    pub style: Style,
    pub id: EntryId,
    pub active: bool,
}

impl TreeItem {
    pub fn new(row: &Row, active: bool) -> Self {
        Self {
            content: row_line(row, active),
            style: Style::default(),
            id: row.id,
            active,
        }
    }
}
