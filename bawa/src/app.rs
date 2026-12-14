use crate::{
    config::{OPTIONS, options},
    event::Event,
    fuzzy_finder::{
        FuzzyFinder,
        picker::{self, display_path},
    },
    game_creation::{CreatingGame, Step},
    help::Help,
    input::{self, Input, Mode},
    message::{self, Kind as MessageKind, Message, describe, is_warning},
    search::Search,
    ui::{
        self,
        confirmation::{Context as ConfirmationContext, Prompt},
        tree::TreeState,
    },
};
use bawa_core::{
    Change, Entries, Entry, EntryId, EntryRef, Error, Game, GameId, LoadOrigin, Parent, Position,
    Profile, ProfileId, Result, SaveLibrary,
};
use crossterm::event::{Event as CrosstermEvent, EventStream};
use futures::StreamExt;
use ratatui::widgets::ListState;
use std::{
    collections::HashMap,
    iter::successors,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

/// How long to wait before catching up again after another process kept
/// the state directory locked for too long. The wait doubles after each
/// failed try, up to [`LAST_RETRY`].
const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(30);

pub struct App {
    pub library: SaveLibrary,
    /// The state directory the library was opened at.
    state_dir: PathBuf,
    /// The tree of each profile shown since the library was opened, so
    /// switching back to one keeps what was selected, marked and expanded.
    pub trees: HashMap<ProfileId, TreeState>,
    /// The game selected in the game window.
    pub games: ListSelection<GameId>,
    /// The profile selected in the profile window, among the profiles of the
    /// active game.
    pub profiles: ListSelection<ProfileId>,
    /// The game `profiles` lists the profiles of.
    profiles_game: Option<GameId>,
    pub footer_input: Option<Input>,
    pub mode: Mode,
    pub help: Help,
    pub message: Message,
    pub search: Search,
    pub fuzzy_finder: FuzzyFinder<EntryId>,
    pub game_creation: CreatingGame,
    /// How long to wait before catching up again if another process keeps
    /// the state directory locked.
    retry_delay: Duration,
    tx: UnboundedSender<Event>,
    rx: UnboundedReceiver<Event>,
}

impl App {
    /// Starts the TUI on `library`, opened at `state_dir`, reading its active
    /// game and profile.
    pub fn new(mut library: SaveLibrary, state_dir: PathBuf) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let read = library.read_active();

        let mut app = Self {
            message: Message::new(tx.clone()),
            library,
            state_dir,
            trees: HashMap::new(),
            games: ListSelection::default(),
            profiles: ListSelection::default(),
            profiles_game: None,
            footer_input: None,
            mode: Mode::Normal,
            help: Help::default(),
            search: Search::default(),
            fuzzy_finder: FuzzyFinder::default(),
            game_creation: CreatingGame::default(),
            retry_delay: FIRST_RETRY,
            tx,
            rx,
        };

        if let Err(error) = read {
            app.show_error(&error);
        } else if let [first, rest @ ..] = app.library.problems() {
            let mut text = message::describe_problem(first, &app.state_dir);

            if !rest.is_empty() {
                text.push_str(&format!(" (and {} more)", rest.len()));
            }

            app.message.set_warning(&text);
        }

        // Problems found so far were just shown, so only later ones are.
        app.library.track_changes(true);
        app.sync();

        app
    }

    pub async fn run(mut self) -> anyhow::Result<()> {
        let mut terminal = ui::init();
        let mut term_events = EventStream::new();

        self.watch();
        self.auto_mark_save_file();

        loop {
            self.sync();
            terminal.draw(|f| ui::draw(f, &mut self))?;

            let event = tokio::select! {
                Some(Ok(term_event)) = term_events.next() => Event::Crossterm(term_event),
                Some(event) = self.rx.recv() => event,
            };

            let shown_before = (self.library.active_game(), self.shown_profile());
            let generation = self.message.generation();
            let outside = matches!(event, Event::LibraryChanged);

            match event {
                Event::Crossterm(term_event) => {
                    if let CrosstermEvent::Key(key) = term_event
                        && input::handle_event(key, &mut self)
                    {
                        break;
                    }
                }
                Event::LibraryChanged => self.catch_up(),
                Event::ClearMessage => self.message.clear(),
            }

            self.show_changes(outside, shown_before, generation);
        }

        Ok(())
    }

    /// Starts watching the library, so changes other processes make reach
    /// it. Without the watch, the TUI keeps working, but only sees them when
    /// it reads what changed again.
    fn watch(&mut self) {
        let tx = self.tx.clone();
        // The receiver may be gone when the watch calls this one last time.
        let result = self.library.watch(move || {
            let _ = tx.send(Event::LibraryChanged);
        });
        self.show_result(result);
    }

    fn catch_up(&mut self) {
        match self.library.catch_up() {
            Ok(()) => self.retry_delay = FIRST_RETRY,
            Err(error @ Error::Busy) => {
                self.show_error(&error);
                self.retry_catch_up();
            }
            Err(error) => {
                self.retry_delay = FIRST_RETRY;
                self.show_error(&error);
            }
        }
    }

    /// Catches up again after the retry delay, which then doubles. The
    /// watch doesn't wake the TUI again for changes it found but couldn't
    /// hand over.
    fn retry_catch_up(&mut self) {
        let (tx, delay) = (self.tx.clone(), self.retry_delay);

        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let _ = tx.send(Event::LibraryChanged);
        });

        self.retry_delay = (delay * 2).min(LAST_RETRY);
    }

    /// Brings what the TUI shows and selects up to date with the library.
    /// Runs after every event, whatever changed the library: the TUI's own
    /// operations, or catching up with other processes.
    ///
    /// Reads the active game and profile if they weren't, updates the trees
    /// and the selections in the game and profile windows, and opens the
    /// game or profile window if there's no active game or profile.
    pub fn sync(&mut self) {
        self.read_shown();

        let library = &self.library;
        self.trees.retain(|id, tree| {
            library
                .entries(*id)
                .map(|entries| tree.sync(&entries))
                .is_ok()
        });

        if let Some(profile) = self.shown_profile()
            && let Ok(entries) = self.library.entries(profile)
        {
            (self.trees)
                .entry(profile)
                .or_insert_with(|| TreeState::new(&entries));
        }

        self.games.sync(self.library.games().map(Game::id));

        let active_game = self.library.active_game();

        if self.profiles_game != active_game {
            self.profiles = ListSelection::default();
            self.profiles.selected = self.shown_profile();
            self.profiles_game = active_game;
        }

        let profiles = active_game
            .and_then(|game| self.library.game(game).ok()?.profiles())
            .into_iter()
            .flatten()
            .map(Profile::id);
        self.profiles.sync(profiles);

        if active_game.is_none() {
            if !self.is_in_game_window() {
                self.open_game_window();
            }
        } else if self.shown_profile().is_none()
            && !self.is_in_game_window()
            && !self.is_in_profile_window()
        {
            self.open_profile_window();
        }
    }

    /// Reads the active game and its active profile, if they weren't read,
    /// such as after another process made them active.
    fn read_shown(&mut self) {
        let Some(game) = self.library.active_game() else {
            return;
        };

        if self
            .library
            .game(game)
            .is_ok_and(|game| game.profiles().is_none())
            && let Err(error) = self.library.read_game(game)
        {
            return self.show_error(&error);
        }

        if let Some(profile) = self.shown_profile()
            && self.library.profile(profile).is_ok_and(|p| !p.is_read())
            && let Err(error) = self.library.read_profile(profile)
        {
            self.show_error(&error);
        }
    }

    /// Shows a message for the changes the library collected while the last
    /// event was handled: saves other libraries loaded, problems found, and,
    /// if the event was catching up with other processes (`outside`), the
    /// game or profile shown before (`shown_before`) being removed or
    /// replaced. Messages set while handling the event, since the message's
    /// `generation`, other than plain information, stay.
    fn show_changes(
        &mut self,
        outside: bool,
        shown_before: (Option<GameId>, Option<ProfileId>),
        generation: u64,
    ) {
        let changes: Vec<Change> = self.library.drain_changes().collect();
        let shown = self.shown_profile();
        let mut notice: Option<(MessageKind, String)> = None;

        // A warning isn't replaced by information about the same event.
        let mut note = |kind: MessageKind, text: String| {
            let keeps = notice
                .as_ref()
                .is_some_and(|(noted, _)| *noted != MessageKind::Info && kind == MessageKind::Info);

            if !keeps {
                notice = Some((kind, text));
            }
        };

        if outside
            && shown != shown_before.1
            && let Some(profile) = shown.and_then(|id| self.library.profile(id).ok())
            && let Ok(game) = self.library.game(profile.game())
        {
            note(
                MessageKind::Info,
                format!(
                    "the active profile changed to {} [{}]",
                    profile.name().to_string_lossy(),
                    game.name().to_string_lossy()
                ),
            );
        }

        for change in &changes {
            match change {
                Change::SaveLoaded {
                    save,
                    origin: LoadOrigin::Observed,
                } => note(MessageKind::Info, self.loaded(save)),
                Change::ProblemFound(problem) => note(
                    MessageKind::Warning,
                    message::describe_problem(problem, &self.state_dir),
                ),
                Change::GameRemoved(game) if outside && Some(game.id) == shown_before.0 => note(
                    MessageKind::Warning,
                    format!("the game {} was removed", game.name.to_string_lossy()),
                ),
                Change::ProfileRemoved(profile)
                    if outside && Some(profile.id) == shown_before.1 =>
                {
                    note(
                        MessageKind::Warning,
                        format!("the profile {} was removed", profile.name.to_string_lossy()),
                    );
                }
                _ => (),
            }
        }

        if let Some((kind, text)) = notice
            && !(self.message.generation() != generation && self.message.kind != MessageKind::Info)
        {
            self.message.set(kind, &text);
        }
    }

    /// Describes the loading of `save`, naming its profile if it isn't the
    /// one shown.
    fn loaded(&self, save: &EntryRef) -> String {
        let path = (save.relative_path.clone())
            .unwrap_or_else(|| save.name.to_string_lossy().into_owned());
        let profile = save.id.profile();

        match self.library.profile(profile) {
            Ok(profile) if Some(profile.id()) != self.shown_profile() => {
                format!("Loaded {path} from {}", profile.name().to_string_lossy())
            }
            _ => format!("Loaded {path}"),
        }
    }

    pub fn show_error(&mut self, error: &Error) {
        let text = describe(error, &self.state_dir);

        if is_warning(error) {
            self.message.set_warning(&text);
        } else {
            self.message.set_error(&text);
        }
    }

    pub fn show_result(&mut self, result: Result<()>) {
        if let Err(error) = result {
            self.show_error(&error);
        }
    }

    /// The active game's active profile, whose tree is shown.
    pub fn shown_profile(&self) -> Option<ProfileId> {
        let game = self.library.game(self.library.active_game()?).ok()?;
        game.active_profile()
    }

    /// The entries of the profile shown, if it was read.
    pub fn entries(&self) -> Option<Entries<'_>> {
        self.library.entries(self.shown_profile()?).ok()
    }

    /// The tree of the profile shown.
    pub fn tree(&self) -> Option<&TreeState> {
        self.trees.get(&self.shown_profile()?)
    }

    pub fn tree_mut(&mut self) -> Option<&mut TreeState> {
        let profile = self.shown_profile()?;
        self.trees.get_mut(&profile)
    }

    /// The entries of the profile shown, and its tree.
    fn view(&mut self) -> Option<(Entries<'_>, &mut TreeState)> {
        let profile = self.shown_profile()?;
        let entries = self.library.entries(profile).ok()?;
        Some((entries, self.trees.get_mut(&profile)?))
    }

    /// The entry selected in the tree.
    pub fn selected(&self) -> Option<EntryId> {
        self.tree()?.selected
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        let profile = self.shown_profile()?;
        self.library.entries(profile).ok()?.get(self.selected()?)
    }

    /// The save selected in the tree, if a save is selected.
    fn selected_save(&self) -> Option<EntryId> {
        self.selected_entry()
            .filter(|entry| !entry.is_folder())
            .and(self.selected())
    }

    /// The names of the games, in the order the game window lists them.
    pub fn game_names(&self) -> Vec<String> {
        (self.library.games())
            .map(|game| game.name().to_string_lossy().into_owned())
            .collect()
    }

    /// The names of the active game's profiles, in the order the profile
    /// window lists them.
    pub fn profile_names(&self) -> Vec<String> {
        (self.library.active_game())
            .and_then(|game| self.library.game(game).ok()?.profiles())
            .into_iter()
            .flatten()
            .map(|profile| profile.name().to_string_lossy().into_owned())
            .collect()
    }

    pub fn open_game_window(&mut self) {
        self.footer_input = None;
        self.fuzzy_finder.reset();
        self.mode = Mode::GameSelection;
    }

    pub fn open_profile_window(&mut self) {
        self.footer_input = None;
        self.fuzzy_finder.reset();
        self.mode = Mode::ProfileSelection;
    }

    fn is_in_game_window(&self) -> bool {
        self.mode.is_game_selection()
            || matches!(
                &self.mode,
                Mode::Confirmation(prompt) if matches!(prompt.context, ConfirmationContext::GameDeletion(_))
            )
    }

    fn is_in_profile_window(&self) -> bool {
        self.mode.is_profile_selection()
            || matches!(
                &self.mode,
                Mode::Confirmation(prompt) if matches!(prompt.context, ConfirmationContext::ProfileDeletion(_))
            )
    }

    /// Makes the game selected in the game window the active one, and opens
    /// its profile window if it has no active profile.
    pub fn confirm_game_selection(&mut self) {
        let Some(game) = self.games.selected else {
            return;
        };

        if self.library.active_game() != Some(game) {
            let result =
                (self.library.set_active_game(game)).and_then(|()| self.library.read_game(game));

            if let Err(error) = result {
                return self.show_error(&error);
            }
        }

        self.sync();

        if self.shown_profile().is_some() {
            self.mode = Mode::Normal;
            self.auto_mark_save_file();
        } else {
            self.open_profile_window();
        }
    }

    pub fn handle_game_creation(&mut self) -> Result<()> {
        match &self.game_creation.step {
            Step::EnterName => {
                let name = self.footer_input.as_ref().unwrap().text.clone();
                // Checked before asking for the path, so it can be fixed in
                // its own input.
                self.check_new_game_name(&name)?;
                self.game_creation.name = Some(name);
                self.footer_input = None;
                self.choose_save_file_path();
            }
            Step::EnterPath => self.submit_input(|app, path| app.create_game(Path::new(path)))?,
            _ => unreachable!(),
        }

        Ok(())
    }

    /// Checks that a new game can be named `name`.
    fn check_new_game_name(&self, name: &str) -> Result<()> {
        bawa_core::validate_name(name)?;

        match self.library.game_by_name(name) {
            Some(_) => Err(Error::NameTaken {
                path: self.state_dir.join(name),
            }),
            None => Ok(()),
        }
    }

    /// Creates the game named in the game creation wizard, and selects it in
    /// the game window.
    pub fn create_game(&mut self, save_file_path: &Path) -> Result<()> {
        let name = self.game_creation.name.clone().unwrap_or_default();
        let game = self.library.create_game(&name, save_file_path)?;
        self.games.select(game);

        Ok(())
    }

    /// Sets the save file path of the game selected in the game window.
    pub fn set_save_file_path(&mut self, path: &Path) -> Result<()> {
        match self.games.selected {
            Some(game) => self.library.set_save_file_path(game, path),
            None => Ok(()),
        }
    }

    /// Starts choosing the game's save-file path: between a preset and
    /// entering it, or, on systems without presets, by entering it.
    pub fn choose_save_file_path(&mut self) {
        if !bawa_core::presets().is_empty() {
            self.game_creation.step = Step::PresetOrManual(false);
        } else {
            self.enter_save_file_path();
        }
    }

    /// Asks for the save-file path, starting from the selected game's path
    /// when editing it.
    pub fn enter_save_file_path(&mut self) {
        let mut input = Input::new("Path: ");
        self.message.clear();

        if self.game_creation.edit
            && let Some(game) = self.games.selected
        {
            // A game's save file path is only known once it's read.
            let read = self.library.read_game(game);
            self.show_result(read);

            if let Some(path) = (self.library.game(game).ok()).and_then(Game::save_file_path) {
                input.set_text(&path.to_string_lossy());
            }
        }

        self.footer_input = Some(input);
        self.game_creation.step = Step::EnterPath;
    }

    /// Stops choosing the save-file path: goes back to the name input when
    /// creating a game, and leaves the wizard when editing a game's path.
    pub fn leave_save_file_path(&mut self) {
        if self.game_creation.edit {
            self.mode.select_previous();
        } else {
            let mut input = Input::new("Game Name: ");
            input.set_text(self.game_creation.name.as_ref().unwrap());

            self.footer_input = Some(input);
            self.message.clear();
            self.game_creation.step = Step::EnterName;
        }
    }

    pub fn rename_selected_game(&mut self, name: &str) -> Result<()> {
        match self.games.selected {
            Some(game) => self.library.rename_game(game, name),
            None => Ok(()),
        }
    }

    /// Creates a profile in the active game, and selects it in the profile
    /// window.
    pub fn create_profile(&mut self, name: &str) -> Result<()> {
        let Some(game) = self.library.active_game() else {
            return Ok(());
        };

        let profile = self.library.create_profile(game, name)?;
        self.profiles.select(profile);

        Ok(())
    }

    pub fn rename_selected_profile(&mut self, name: &str) -> Result<()> {
        match self.profiles.selected {
            Some(profile) => self.library.rename_profile(profile, name),
            None => Ok(()),
        }
    }

    /// Makes the profile selected in the profile window its game's active
    /// one, and shows it.
    pub fn confirm_profile_selection(&mut self) {
        let Some(profile) = self.profiles.selected else {
            return;
        };

        if self.shown_profile() != Some(profile) {
            let result = (self.library.set_active_profile(profile))
                .and_then(|()| self.library.read_profile(profile));

            if let Err(error) = result {
                return self.show_error(&error);
            }
        }

        self.mode = Mode::Normal;
        self.sync();
        self.auto_mark_save_file();
    }

    /// Asks to confirm deleting the marked entries, or the selected one if
    /// none is marked.
    pub fn confirm_deletion(&mut self) {
        let Some((entries, tree)) = self.view() else {
            return;
        };

        let ids: Vec<EntryId> = if tree.marked.is_empty() {
            tree.selected.into_iter().collect()
        } else {
            (entries.iter())
                .filter(|id| tree.marked.contains(id))
                .collect()
        };

        if !ids.is_empty() {
            self.prompt(ConfirmationContext::Deletion(ids));
        }
    }

    /// Asks to confirm replacing the selected save with the game's save file.
    pub fn confirm_replacing(&mut self) {
        if let Some(save) = self.selected_save() {
            self.prompt(ConfirmationContext::Replacing(save));
        }
    }

    pub fn confirm_game_deletion(&mut self) {
        if let Some(game) = self.games.selected {
            self.prompt(ConfirmationContext::GameDeletion(game));
        }
    }

    pub fn confirm_profile_deletion(&mut self) {
        if let Some(profile) = self.profiles.selected {
            self.prompt(ConfirmationContext::ProfileDeletion(profile));
        }
    }

    fn prompt(&mut self, context: ConfirmationContext) {
        self.mode = Mode::Confirmation(Prompt::new(self, context));
    }

    /// Does what the prompt asked to confirm, to what it showed.
    pub fn on_confirmation(&mut self) {
        let context = self.mode.confirmation_context();
        self.mode.select_previous();

        let result = match context {
            ConfirmationContext::Deletion(ids) => {
                if let Some(tree) = self.tree_mut() {
                    tree.marked.clear();
                }
                self.library.delete_entries(ids)
            }
            ConfirmationContext::Replacing(save) => self.library.replace_save(save),
            ConfirmationContext::GameDeletion(game) => self.library.delete_game(game),
            ConfirmationContext::ProfileDeletion(profile) => self.library.delete_profile(profile),
        };

        self.show_result(result);
    }

    pub fn take_input(&mut self, mode: Mode) {
        self.footer_input = Some(Input::from(&mode));
        self.mode = mode;
        self.message.clear();
    }

    pub fn extract_input(&mut self) -> String {
        self.mode.select_previous();
        self.footer_input.take().unwrap().text
    }

    /// Runs `action` with the input's text and closes the input if it
    /// succeeds. If it fails, the input stays open so the text can be fixed.
    pub fn submit_input(
        &mut self,
        action: impl FnOnce(&mut Self, &str) -> Result<()>,
    ) -> Result<()> {
        let text = self.footer_input.as_ref().unwrap().text.clone();
        action(self, &text)?;
        self.close_input();

        Ok(())
    }

    pub fn close_input(&mut self) {
        self.mode.select_previous();
        self.footer_input = None;
    }

    /// Where new entries go: the selected folder, the folder of the selected
    /// save, or the top level if `top_level` or nothing is selected. `None` if
    /// no profile is shown.
    fn context_parent(&self, top_level: bool) -> Option<Parent> {
        let profile = self.shown_profile()?;
        let top = Parent::Profile(profile);

        let Some(selected) = self.selected().filter(|_| !top_level) else {
            return Some(top);
        };

        let entries = self.entries()?;

        Some(if entries.get(selected)?.is_folder() {
            Parent::Folder(selected)
        } else {
            entries.parent(selected).map_or(top, Parent::Folder)
        })
    }

    /// Selects `id` in the shown profile's tree. If it's inside collapsed
    /// folders, the next [`sync`](Self::sync) expands them so it's shown.
    fn select_entry(&mut self, id: EntryId) {
        if let Some(tree) = self.tree_mut() {
            tree.selected = Some(id);
        }
    }

    pub fn create_folder(&mut self, name: &str, top_level: bool) -> Result<()> {
        if let Some(parent) = self.context_parent(top_level) {
            let folder = self.library.create_folder(Position::Last(parent), name)?;
            self.select_entry(folder);
        }

        Ok(())
    }

    pub fn enter_renaming(&mut self) {
        let Some(entry) = self.selected_entry() else {
            return;
        };

        let mut file_name = entry.name().to_string_lossy().into_owned();

        if let Some(empty_opt) = &OPTIONS.rename.empty {
            if let options::RenameEmpty::All = empty_opt {
                file_name = String::new();
            } else if let Some(dot_idx) = file_name.rfind('.') {
                match empty_opt {
                    options::RenameEmpty::Stem => file_name.drain(..dot_idx),
                    options::RenameEmpty::Ext => file_name.drain((dot_idx + 1)..),
                    options::RenameEmpty::DotExt => file_name.drain(dot_idx..),
                    options::RenameEmpty::All => unreachable!(),
                };
            }
        }

        self.take_input(Mode::EntryRenaming);
        let input = self.footer_input.as_mut().unwrap();
        input.set_text(&file_name);

        match OPTIONS.rename.cursor {
            options::RenameCursor::End => (),
            options::RenameCursor::Start => input.set_idx(0),
            options::RenameCursor::BeforeExt => {
                if let Some(dot_idx) = file_name.rfind('.') {
                    input.set_idx(dot_idx);
                }
            }
        }
    }

    pub fn rename_selected_entry(&mut self, name: &str) -> Result<()> {
        match self.selected() {
            Some(id) => self.library.rename_entry(id, name),
            None => Ok(()),
        }
    }

    /// Moves the marked entries next to the selected entry: into it, first,
    /// if it's a folder, and else after it. With `top_level`, they go after
    /// the selected entry's top-level folder instead, or after the entry if
    /// it's at the top level itself.
    pub fn move_entries(&mut self, top_level: bool) {
        let Some((entries, tree)) = self.view() else {
            return;
        };
        let Some(selected) = tree.selected.filter(|_| !tree.marked.is_empty()) else {
            return;
        };

        let to = if top_level {
            Position::After(entries.ancestors(selected).last().unwrap_or(selected))
        } else if entries.get(selected).is_some_and(Entry::is_folder) {
            tree.expanded.insert(selected);
            Position::First(Parent::Folder(selected))
        } else {
            Position::After(selected)
        };

        let marked: Vec<EntryId> = tree.marked.drain().collect();

        let result = self.library.move_entries(marked, to);
        self.show_result(result);
    }

    /// Moves the selected entry before the entry above it, or after the last
    /// entry of its folder if it's the first one.
    pub fn move_up(&mut self) {
        let Some((entries, tree)) = self.view() else {
            return;
        };
        let Some(id) = tree.selected else {
            return;
        };

        let to = match entries.previous_sibling(id) {
            Some(previous) => Position::Before(previous),
            None => {
                match successors(entries.next_sibling(id), |id| entries.next_sibling(*id)).last() {
                    Some(last) => Position::After(last),
                    None => return,
                }
            }
        };

        let result = self.library.move_entries([id], to);
        self.show_result(result);
    }

    /// Moves the selected entry after the entry below it, or before the
    /// first entry of its folder if it's the last one.
    pub fn move_down(&mut self) {
        let Some((entries, tree)) = self.view() else {
            return;
        };
        let Some(id) = tree.selected else {
            return;
        };

        let to = match entries.next_sibling(id) {
            Some(next) => Position::After(next),
            None => match successors(entries.previous_sibling(id), |id| {
                entries.previous_sibling(*id)
            })
            .last()
            {
                Some(first) => Position::Before(first),
                None => return,
            },
        };

        let result = self.library.move_entries([id], to);
        self.show_result(result);
    }

    pub fn open_all_folds(&mut self) {
        if let Some((entries, tree)) = self.view() {
            let folders =
                (entries.iter()).filter(|id| entries.get(*id).is_some_and(Entry::is_folder));
            tree.expanded.extend(folders);
        }
    }

    pub fn close_all_folds(&mut self) {
        if let Some((entries, tree)) = self.view() {
            tree.expanded.clear();

            if let Some(top) = tree.selected.and_then(|id| entries.ancestors(id).last()) {
                tree.selected = Some(top);
            }
        }
    }

    pub fn jump_to_parent(&mut self) {
        if let Some((entries, tree)) = self.view()
            && let Some(parent) = tree.selected.and_then(|id| entries.parent(id))
        {
            tree.selected = Some(parent);
        }
    }

    /// Closes the selected folder if it's open, or else its folder, which
    /// gets selected.
    pub fn on_left(&mut self) {
        let Some((entries, tree)) = self.view() else {
            return;
        };

        if let Some(id) = tree.selected.and_then(|id| {
            (tree.expanded.contains(&id))
                .then_some(id)
                .or(entries.parent(id))
        }) {
            tree.selected = Some(id);
            tree.expanded.remove(&id);
        }
    }

    pub fn on_right(&mut self) {
        if let Some(id) = self.selected()
            && self.selected_entry().is_some_and(Entry::is_folder)
            && let Some(tree) = self.tree_mut()
        {
            tree.expanded.insert(id);
        }
    }

    pub fn on_up(&mut self) {
        if let Some(tree) = self.tree_mut() {
            tree.select_prev();
            self.auto_mark_save_file();
        }
    }

    pub fn on_down(&mut self) {
        if let Some(tree) = self.tree_mut() {
            tree.select_next();
            self.auto_mark_save_file();
        }
    }

    pub fn select_first(&mut self) {
        if let Some(tree) = self.tree_mut() {
            tree.select_first();
            self.auto_mark_save_file();
        }
    }

    pub fn select_last(&mut self) {
        if let Some(tree) = self.tree_mut() {
            tree.select_last();
            self.auto_mark_save_file();
        }
    }

    /// Selects the nearest folder above the selected entry among its
    /// siblings and the folders it's in, or the last top-level folder.
    pub fn up_directory(&mut self) {
        let Some((entries, tree)) = self.view() else {
            return;
        };
        let Some(id) = tree.selected else {
            return self.select_first();
        };

        let predecessors = successors(Some(id), |id| {
            entries
                .previous_sibling(*id)
                .or_else(|| entries.parent(*id))
        })
        .skip(1);

        if let Some(folder) = predecessors
            .chain(entries.top_level().rev())
            .find(|id| entries.get(*id).is_some_and(Entry::is_folder))
        {
            tree.selected = Some(folder);
        }
    }

    /// Selects the nearest folder below the selected entry among its
    /// siblings and the siblings of the folders it's in, or the first
    /// top-level folder.
    pub fn down_directory(&mut self) {
        let Some((entries, tree)) = self.view() else {
            return;
        };
        let Some(id) = tree.selected else {
            return self.select_last();
        };

        let following =
            |id: EntryId| successors(entries.next_sibling(id), |id| entries.next_sibling(*id));

        if let Some(folder) = following(id)
            .chain(entries.ancestors(id).flat_map(following))
            .chain(entries.top_level())
            .find(|id| entries.get(*id).is_some_and(Entry::is_folder))
        {
            tree.selected = Some(folder);
        }
    }

    /// Copies the save to the game's save file and, if `mark_active`, makes
    /// it the active save.
    fn load(&mut self, save: EntryId, mark_active: bool) {
        let path = (self.entries())
            .map(|entries| display_path(&entries, save))
            .unwrap_or_default();

        match self.library.load(save, mark_active) {
            Ok(()) => self
                .message
                .set_message_with_timeout(&format!("Loaded {path}"), 5),
            Err(Error::LoadNotRecorded { source }) => {
                let reason = describe(&source, &self.state_dir);
                self.message.set_warning(&format!(
                    "loaded {path}, but couldn't make it active: {reason}"
                ));
            }
            Err(error) => self.show_error(&error),
        }
    }

    pub fn load_selected_save_file(&mut self) {
        if let Some(save) = self.selected_save() {
            self.load(save, true);
        }
    }

    pub fn load_random_save_file(&mut self) {
        let Some(entries) = self.entries() else {
            return;
        };

        let saves: Vec<EntryId> = (entries.iter())
            .filter(|id| entries.get(*id).is_some_and(|entry| !entry.is_folder()))
            .collect();

        match fastrand::choice(saves) {
            Some(save) => {
                self.select_entry(save);
                self.load(save, true);
            }
            None => self
                .message
                .set_warning("the selected profile contains no save files"),
        }
    }

    pub fn load_active_save_file(&mut self) {
        match self.entries().and_then(|entries| entries.active_save()) {
            Some(save) => self.load(save, false),
            None => self
                .message
                .set_warning("no active save file exists for the selected profile"),
        }
    }

    pub fn mark_selected_save_file(&mut self) {
        if let Some(save) = self.selected_save() {
            let result = self.library.set_active_save(save);
            self.show_result(result);
        }
    }

    /// Makes the selected save active, if the `auto_mark_save_file` option is
    /// on. Each time takes the state directory's lock, reads the profile
    /// again and, unless the save is already active, writes the profile's
    /// state file.
    pub fn auto_mark_save_file(&mut self) {
        if OPTIONS.auto_mark_save_file {
            self.mark_selected_save_file();
        }
    }

    /// Copies the game's save file into the selected folder, or the folder of
    /// the selected save, or with `top_level` to the top level.
    pub fn import_save_file(&mut self, top_level: bool) {
        let Some(parent) = self.context_parent(top_level) else {
            return;
        };

        match self.library.import_save(Position::Last(parent)) {
            Ok(save) => self.select_entry(save),
            Err(error) => self.show_error(&error),
        }
    }

    /// Lists the saves of the profile shown, or with `global` of every
    /// profile of the active game, in the fuzzy finder.
    pub fn open_fuzzy_finder(&mut self, global: bool) {
        let items = if global {
            self.saves_in_every_profile()
        } else {
            (self.entries().as_ref())
                .map(picker::saves)
                .unwrap_or_default()
        };

        self.fuzzy_finder.set_items(items);
        self.fuzzy_finder.update_matches();
    }

    /// Lists the saves of every profile of the active game, reading the
    /// profiles that weren't read.
    fn saves_in_every_profile(&mut self) -> Vec<(nucleo_matcher::Utf32String, EntryId)> {
        let profiles: Vec<ProfileId> = (self.library.active_game())
            .and_then(|game| self.library.game(game).ok()?.profiles())
            .into_iter()
            .flatten()
            .map(Profile::id)
            .collect();
        let mut items = Vec::new();

        for profile in profiles {
            if self.library.profile(profile).is_ok_and(|p| !p.is_read())
                && let Err(error) = self.library.read_profile(profile)
            {
                self.show_error(&error);
                continue;
            }

            if let Ok(entries) = self.library.entries(profile)
                && let Ok(name) = self.library.profile(profile).map(Profile::name)
            {
                items.extend(picker::saves_in_profile(&entries, &name.to_string_lossy()));
            }
        }

        items
    }

    /// Selects the entry picked in the fuzzy finder, showing its profile
    /// first if it's another one.
    pub fn jump_to_entry(&mut self) {
        let Some(&id) = self.fuzzy_finder.selected_target() else {
            return;
        };
        let profile = id.profile();

        if self.shown_profile() != Some(profile) {
            if let Err(error) = self.library.set_active_profile(profile) {
                return self.show_error(&error);
            }

            self.sync();
        }

        if let Some(tree) = self.trees.get_mut(&profile) {
            tree.selected = Some(id);
        }
    }

    pub fn mark_entry(&mut self) {
        if let Some(tree) = self.tree_mut()
            && let Some(id) = tree.selected
        {
            tree.toggle_mark(id);
            self.on_down();
        }
    }
}

/// The selected item of a list of games or profiles, kept by id, so it stays
/// selected when items are added or removed before it.
pub struct ListSelection<Id> {
    pub selected: Option<Id>,
    /// The ids listed, as of the last [`sync`](Self::sync).
    ids: Vec<Id>,
    /// Keeps the list's scroll offset between frames. Its selected index
    /// follows `selected`.
    pub state: ListState,
}

impl<Id> Default for ListSelection<Id> {
    fn default() -> Self {
        Self {
            selected: None,
            ids: Vec::new(),
            state: ListState::default(),
        }
    }
}

impl<Id: Copy + Eq> ListSelection<Id> {
    /// Brings the selection up to date with `ids`, the items listed now, in
    /// order. If the selected item is gone, the item now at its position is
    /// selected, or the last one; if nothing is selected, the first one is.
    pub fn sync(&mut self, ids: impl IntoIterator<Item = Id>) {
        let ids: Vec<Id> = ids.into_iter().collect();

        if let Some(selected) = self.selected
            && !ids.contains(&selected)
        {
            self.selected = (self.position(selected))
                .and_then(|index| ids.get(index).or(ids.last()))
                .copied();
        }

        self.ids = ids;
        self.selected = self.selected.or(self.ids.first().copied());
        self.state.select(self.index());
    }

    /// Returns the index of the item with the given id.
    pub fn position(&self, id: Id) -> Option<usize> {
        self.ids.iter().position(|listed| *listed == id)
    }

    pub fn index(&self) -> Option<usize> {
        self.position(self.selected?)
    }

    pub fn select(&mut self, id: Id) {
        self.selected = Some(id);
        self.state.select(self.index());
    }

    pub fn select_index(&mut self, index: usize) {
        if let Some(&id) = self.ids.get(index) {
            self.select(id);
        }
    }

    /// Selects the next item, or the first one after the last.
    pub fn next(&mut self) {
        let next = self.index().map_or(0, |index| index + 1);
        self.select_index(if next < self.ids.len() { next } else { 0 });
    }

    /// Selects the previous item, or the last one before the first.
    pub fn previous(&mut self) {
        let last = self.ids.len().saturating_sub(1);
        let previous = self
            .index()
            .map_or(0, |index| index.checked_sub(1).unwrap_or(last));
        self.select_index(previous);
    }

    pub fn select_first(&mut self) {
        self.select_index(0);
    }

    pub fn select_last(&mut self) {
        self.select_index(self.ids.len().saturating_sub(1));
    }
}

#[derive(Debug)]
pub struct StatefulList<T> {
    pub state: ListState,
    pub items: Vec<T>,
}

impl<T> StatefulList<T> {
    pub fn with_items(items: Vec<T>) -> Self {
        let mut stateful_list = StatefulList {
            state: ListState::default(),
            items,
        };

        stateful_list.select_first();

        stateful_list
    }

    pub fn push(&mut self, item: T) {
        self.items.push(item);

        if self.state.selected().is_none() {
            self.select_first();
        }
    }

    fn select_with_index(&mut self, index: usize) {
        self.state.select(if self.items.is_empty() {
            None
        } else {
            Some(index)
        });
    }

    pub fn next(&mut self) {
        let i = match self.state.selected() {
            Some(i) => {
                if i >= self.items.len() - 1 {
                    0
                } else {
                    i + 1
                }
            }
            None => 0,
        };
        self.select_with_index(i);
    }

    pub fn previous(&mut self) {
        let i = match self.state.selected() {
            Some(i) => {
                if i == 0 {
                    self.items.len() - 1
                } else {
                    i - 1
                }
            }
            None => 0,
        };
        self.select_with_index(i);
    }

    pub fn select_first(&mut self) {
        self.select_with_index(0);
    }

    pub fn select_last(&mut self) {
        self.select_with_index(self.items.len().checked_sub(1).unwrap_or_default());
    }

    pub fn get_selected(&self) -> Option<&T> {
        self.state.selected().and_then(|idx| self.items.get(idx))
    }

    pub fn get_selected_mut(&mut self) -> Option<&mut T> {
        self.state
            .selected()
            .and_then(|idx| self.items.get_mut(idx))
    }
}

#[cfg(test)]
mod tests {
    use super::App;
    use bawa_core::SaveLibrary;
    use std::fs;
    use tempfile::TempDir;

    #[tokio::test]
    async fn confirming_a_deletion_deletes_only_what_the_prompt_showed() {
        let dir = TempDir::new().unwrap();
        let saves = TempDir::new().unwrap();
        let mut library = SaveLibrary::open(dir.path()).unwrap();

        for name in ["a", "b", "c"] {
            library
                .create_game(name, &saves.path().join("save.sl2"))
                .unwrap();
        }

        let mut app = App::new(library, dir.path().to_owned());
        let b = app.library.game_by_name("b").unwrap().id();
        app.games.select(b);
        app.confirm_game_deletion();

        // Another process deletes the game while the prompt is open, and the
        // selection moves on to the next game.
        fs::remove_dir_all(dir.path().join("b")).unwrap();
        app.library.read_games().unwrap();
        app.sync();
        app.on_confirmation();

        assert!(app.library.game_by_name("a").is_some());
        assert!(app.library.game_by_name("c").is_some());
    }
}
