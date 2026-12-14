use super::{Scroller, popup::window_from_dimensions};
use crate::{app::App, config::THEME, fuzzy_finder::picker::display_path};
use bawa_core::{EntryId, GameId, ProfileId};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Offset, Rect},
    prelude::Buffer,
    style::Style,
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Clear, Paragraph, Scrollbar, ScrollbarOrientation,
        ScrollbarState, StatefulWidget, Widget, Wrap,
    },
};

pub fn draw_confirmation_window(f: &mut Frame, prompt: &mut Prompt) {
    let window = window_from_dimensions(20, 70, f.area());
    f.render_widget(prompt, window);
}

/// What a prompt asks to confirm, with the ids of what it shows, which
/// confirming acts on.
#[derive(Clone, Debug)]
pub enum Context {
    Deletion(Vec<EntryId>),
    Replacing(EntryId),
    GameDeletion(GameId),
    ProfileDeletion(ProfileId),
}

pub struct Prompt {
    title: String,
    body: Vec<String>,
    pub context: Context,
    pub scroller: Scroller,
}

impl Prompt {
    pub fn new(app: &App, context: Context) -> Self {
        let title = match &context {
            Context::Deletion(ids) => {
                let postfix = if ids.len() == 1 { "" } else { "s" };
                format!("Permanently delete {} selected file{postfix}", ids.len())
            }
            Context::Replacing(_) => "Overwrite the selected file".to_owned(),
            Context::GameDeletion(_) => "Permanently delete the selected game".to_owned(),
            Context::ProfileDeletion(_) => "Permanently delete the selected profile".to_owned(),
        };

        let entry_paths = |ids: &[EntryId]| {
            let entries = app.entries();
            (ids.iter())
                .filter_map(|id| Some(display_path(entries.as_ref()?, *id)))
                .collect()
        };

        let body = match &context {
            Context::Deletion(ids) => entry_paths(ids),
            Context::Replacing(id) => entry_paths(&[*id]),
            Context::GameDeletion(id) => (app.library.game(*id).into_iter())
                .map(|game| game.name().to_string_lossy().into_owned())
                .collect(),
            Context::ProfileDeletion(id) => (app.library.profile(*id).into_iter())
                .map(|profile| profile.name().to_string_lossy().into_owned())
                .collect(),
        };

        Self {
            title,
            body,
            context,
            scroller: Scroller::default(),
        }
    }
}

impl Widget for &mut Prompt {
    fn render(self, area: Rect, buf: &mut Buffer)
    where
        Self: Sized,
    {
        Clear.render(area, buf);

        Block::bordered()
            .title(Line::styled(self.title.clone(), THEME.confirmation_border))
            .border_type(BorderType::Rounded)
            .border_style(THEME.confirmation_border)
            .title_alignment(Alignment::Center)
            .render(area, buf);

        let [body_area, yes_no] = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
            .margin(1)
            .areas(area);

        let block = Block::default()
            .borders(Borders::BOTTOM)
            .border_style(THEME.confirmation_border);
        let inner_body_area = block.inner(body_area);

        let body = self
            .body
            .iter()
            .map(String::as_str)
            .map(Line::from)
            .collect::<Vec<_>>();

        let offset = self.scroller.offset(inner_body_area, &body);

        let mut scrollbar_state =
            ScrollbarState::new(self.scroller.length()).position(offset.into());
        Scrollbar::new(ScrollbarOrientation::VerticalRight).render(
            inner_body_area.offset(Offset { x: 1, y: 0 }),
            buf,
            &mut scrollbar_state,
        );

        let mut text = Paragraph::new(body).scroll((offset, 0)).block(block);

        if body_area.width > 0 {
            text = text.wrap(Wrap { trim: false });
        }

        let [yes_area, no_area] =
            Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)]).areas(yes_no);

        let yes = Paragraph::new(Line::from(vec![
            Span::styled("Y", Style::new().green()),
            Span::raw("es"),
        ]))
        .centered();
        let no = Paragraph::new(Line::from(vec![
            Span::styled("N", Style::new().red()),
            Span::raw("o"),
        ]))
        .centered();

        text.render(body_area, buf);
        yes.render(yes_area, buf);
        no.render(no_area, buf);
    }
}
