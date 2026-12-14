use std::path::Path;

use super::Mode;
use crate::{
    app::{App, StatefulList},
    commands::{
        Command, ConfirmationCommand, GameSelectionCommand, HelpCommand, ProfileSelectionCommand,
    },
    config::{KEY_BINDINGS, OPTIONS},
    fuzzy_finder::FuzzyFinder,
    game_creation::{CreatingGame, Step},
    help::Help,
    search::Direction,
};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

pub fn handle_event(key: KeyEvent, app: &mut App) -> bool {
    if key.kind == KeyEventKind::Release {
        return false;
    }

    if app.help.visible {
        return handle_key_help_mode(key, &mut app.help);
    }

    match &app.mode {
        Mode::Normal if !app.fuzzy_finder.is_active() => return handle_key_normal_mode(key, app),
        Mode::ProfileSelection => return handle_key_profile_selection_mode(key, app),
        Mode::GameSelection => return handle_key_game_selection_mode(key, app),
        Mode::GameCreation => return handle_key_game_creation_mode(key, app),
        Mode::Confirmation(_) => return handle_key_confirmation_mode(key, app),
        _ => handle_key_editing_mode(key, app),
    }

    false
}

fn handle_key_normal_mode(key: KeyEvent, app: &mut App) -> bool {
    if let Some(command) = KEY_BINDINGS.get(&key) {
        match command {
            Command::OnDown => app.on_down(),
            Command::OnUp => app.on_up(),
            Command::OnLeft => app.on_left(),
            Command::OnRight => app.on_right(),
            Command::SelectFirst => app.select_first(),
            Command::SelectLast => app.select_last(),
            Command::DownDirectory => app.down_directory(),
            Command::UpDirectory => app.up_directory(),
            Command::JumpToParent => app.jump_to_parent(),
            Command::LoadSaveFile => app.load_selected_save_file(),
            Command::LoadRandomSaveFile => app.load_random_save_file(),
            Command::LoadActiveSaveFile => app.load_active_save_file(),
            Command::MarkSaveFile => app.mark_selected_save_file(),
            Command::ImportSaveFile => app.import_save_file(false),
            Command::ImportSaveFileTopLevel => app.import_save_file(true),
            Command::ReplaceSaveFile => app.confirm_replacing(),
            Command::DeleteFile => app.confirm_deletion(),
            Command::CreateFolder => app.take_input(Mode::FolderCreation(false)),
            Command::CreateFolderTopLevel => app.take_input(Mode::FolderCreation(true)),
            Command::Rename => app.enter_renaming(),
            Command::MoveEntries => app.move_entries(false),
            Command::MoveEntriesTopLevel => app.move_entries(true),
            Command::MoveUp => app.move_up(),
            Command::MoveDown => app.move_down(),
            Command::OpenAllFolds => app.open_all_folds(),
            Command::CloseAllFolds => app.close_all_folds(),
            Command::OpenGameWindow => app.open_game_window(),
            Command::OpenProfileWindow => app.open_profile_window(),
            Command::ToggleHelp => app.help.toggle(),
            Command::EnterSearch => app.search_new_pattern(),
            Command::RepeatLastSearch => app.repeat_search(),
            Command::RepeatLastSearchBackward => app.repeat_search_reverse(),
            Command::OpenFuzzyFinder => app.open_fuzzy_finder(false),
            Command::OpenFuzzyFinderGlobal => app.open_fuzzy_finder(true),
            Command::MarkEntry => app.mark_entry(),
            Command::Reset => {
                if let Some(tree) = app.tree_mut() {
                    tree.marked.clear();
                }
            }
            Command::Quit => return true,
        }
    }

    false
}

fn handle_key_game_selection_mode(key: KeyEvent, app: &mut App) -> bool {
    if let Some(command) = KEY_BINDINGS.game_selection.get(&key) {
        match command {
            GameSelectionCommand::Create => {
                app.game_creation = CreatingGame::default();
                app.take_input(Mode::GameCreation);
            }
            GameSelectionCommand::Rename => {
                if let Some(game) = app.games.selected.and_then(|id| app.library.game(id).ok()) {
                    let name = game.name().to_string_lossy().into_owned();
                    app.take_input(Mode::GameRenaming);
                    app.footer_input.as_mut().unwrap().set_text(&name);
                }
            }
            GameSelectionCommand::Delete => app.confirm_game_deletion(),
            GameSelectionCommand::Select => app.confirm_game_selection(),
            GameSelectionCommand::SetSaveFile => {
                if app.games.selected.is_some() {
                    app.mode = Mode::GameCreation;
                    app.game_creation = CreatingGame::edit_path();
                    app.choose_save_file_path();
                }
            }
            GameSelectionCommand::Abort => abort(app),
        }
    } else if let Some(command) = KEY_BINDINGS.get(&key) {
        match command {
            Command::OnDown => app.games.next(),
            Command::OnUp => app.games.previous(),
            Command::SelectFirst => app.games.select_first(),
            Command::SelectLast => app.games.select_last(),
            Command::EnterSearch => app.search_new_pattern(),
            Command::RepeatLastSearch => app.repeat_search(),
            Command::RepeatLastSearchBackward => app.repeat_search_reverse(),
            Command::OpenProfileWindow if app.library.active_game().is_some() => {
                app.open_profile_window();
            }
            Command::Quit => return true,
            _ => (),
        }
    }

    false
}

fn handle_key_game_creation_mode(key: KeyEvent, app: &mut App) -> bool {
    let state = &mut app.game_creation;

    match &mut state.step {
        Step::EnterName | Step::EnterPath => handle_key_editing_mode(key, app),
        Step::PresetOrManual(use_preset) => {
            if let Some(command) = KEY_BINDINGS.game_selection.get(&key) {
                match command {
                    GameSelectionCommand::Select => {
                        if *use_preset {
                            state.load_presets();
                        } else {
                            app.enter_save_file_path();
                        }
                    }
                    GameSelectionCommand::Abort => app.leave_save_file_path(),
                    _ => (),
                }
            } else if let Some(command) = KEY_BINDINGS.get(&key) {
                match command {
                    Command::OnLeft | Command::OnRight => *use_preset = !*use_preset,
                    Command::Quit => return true,
                    _ => (),
                }
            }
        }
        Step::Presets(presets) => {
            if let Some(command) = KEY_BINDINGS.game_selection.get(&key) {
                match command {
                    GameSelectionCommand::Select => {
                        match presets.get_selected().unwrap().save_files() {
                            Ok(paths) => {
                                let paths = (paths.iter())
                                    .map(|path| path.to_string_lossy().into_owned())
                                    .collect();
                                state.step =
                                    Step::SaveFileLocations(StatefulList::with_items(paths));
                            }
                            Err(_) => app
                                .message
                                .set_error("Couldn't find a savefile location for the game."),
                        }
                    }
                    GameSelectionCommand::Abort => state.step = Step::PresetOrManual(true),
                    _ => (),
                }
            } else if let Some(command) = KEY_BINDINGS.get(&key) {
                match command {
                    Command::OnDown => presets.next(),
                    Command::OnUp => presets.previous(),
                    Command::SelectFirst => presets.select_first(),
                    Command::SelectLast => presets.select_last(),
                    Command::EnterSearch => app.search_new_pattern(),
                    Command::RepeatLastSearch => app.repeat_search(),
                    Command::RepeatLastSearchBackward => app.repeat_search_reverse(),
                    Command::Quit => return true,
                    _ => (),
                }
            }
        }
        Step::SaveFileLocations(paths) => {
            if let Some(command) = KEY_BINDINGS.game_selection.get(&key) {
                match command {
                    GameSelectionCommand::Select => {
                        if let Some(path) = paths.get_selected().cloned() {
                            let path = Path::new(&path);
                            let result = if state.edit {
                                app.set_save_file_path(path)
                            } else {
                                app.create_game(path)
                            };

                            match result {
                                Ok(()) => app.mode.select_previous(),
                                Err(error) => app.show_error(&error),
                            }
                        }
                    }
                    GameSelectionCommand::Abort => state.load_presets(),
                    _ => (),
                }
            } else if let Some(command) = KEY_BINDINGS.get(&key) {
                match command {
                    Command::OnDown => paths.next(),
                    Command::OnUp => paths.previous(),
                    Command::SelectFirst => paths.select_first(),
                    Command::SelectLast => paths.select_last(),
                    Command::EnterSearch => app.search_new_pattern(),
                    Command::RepeatLastSearch => app.repeat_search(),
                    Command::RepeatLastSearchBackward => app.repeat_search_reverse(),
                    Command::Quit => return true,
                    _ => (),
                }
            }
        }
    }

    false
}

fn handle_key_profile_selection_mode(key: KeyEvent, app: &mut App) -> bool {
    if let Some(command) = KEY_BINDINGS.profile_selection.get(&key) {
        match command {
            ProfileSelectionCommand::Create => app.take_input(Mode::ProfileCreation),
            ProfileSelectionCommand::Rename => {
                if let Some(profile) =
                    (app.profiles.selected).and_then(|id| app.library.profile(id).ok())
                {
                    let name = profile.name().to_string_lossy().into_owned();
                    app.take_input(Mode::ProfileRenaming);
                    app.footer_input.as_mut().unwrap().set_text(&name);
                }
            }
            ProfileSelectionCommand::Delete => app.confirm_profile_deletion(),
            ProfileSelectionCommand::Select => app.confirm_profile_selection(),
            ProfileSelectionCommand::Abort => abort(app),
        }
    } else if let Some(command) = KEY_BINDINGS.get(&key) {
        match command {
            Command::OnDown => app.profiles.next(),
            Command::OnUp => app.profiles.previous(),
            Command::SelectFirst => app.profiles.select_first(),
            Command::SelectLast => app.profiles.select_last(),
            Command::EnterSearch => app.search_new_pattern(),
            Command::RepeatLastSearch => app.repeat_search(),
            Command::RepeatLastSearchBackward => app.repeat_search_reverse(),
            Command::OpenGameWindow => app.open_game_window(),
            Command::Quit => return true,
            _ => (),
        }
    }

    false
}

fn handle_key_help_mode(key: KeyEvent, help: &mut Help) -> bool {
    if let Some(command) = KEY_BINDINGS.help.get(&key) {
        match command {
            HelpCommand::ScrollUp => help.scroller.scroll_up(),
            HelpCommand::ScrollDown => help.scroller.scroll_down(),
            HelpCommand::GoToTop => help.scroller.scroll_top(),
            HelpCommand::GoToBottom => help.scroller.scroll_bottom(),
            HelpCommand::Abort => help.toggle(),
        }
    } else if let Some(command) = KEY_BINDINGS.get(&key) {
        match command {
            Command::OnDown => help.scroller.scroll_down(),
            Command::OnUp => help.scroller.scroll_up(),
            Command::SelectFirst => help.scroller.scroll_top(),
            Command::SelectLast => help.scroller.scroll_bottom(),
            Command::ToggleHelp => help.toggle(),
            Command::Quit => return true,
            _ => (),
        }
    }

    false
}

fn handle_key_confirmation_mode(key: KeyEvent, app: &mut App) -> bool {
    let Mode::Confirmation(prompt) = &mut app.mode else {
        unreachable!();
    };

    if let Some(command) = KEY_BINDINGS.confirmation.get(&key) {
        match command {
            ConfirmationCommand::Confirm => app.on_confirmation(),
            ConfirmationCommand::Cancel => app.mode.select_previous(),
            ConfirmationCommand::ScrollUp => prompt.scroller.scroll_up(),
            ConfirmationCommand::ScrollDown => prompt.scroller.scroll_down(),
            ConfirmationCommand::GoToTop => prompt.scroller.scroll_top(),
            ConfirmationCommand::GoToBottom => prompt.scroller.scroll_bottom(),
        }
    } else if let Some(command) = KEY_BINDINGS.get(&key) {
        match command {
            Command::OnDown => prompt.scroller.scroll_down(),
            Command::OnUp => prompt.scroller.scroll_up(),
            Command::SelectFirst => prompt.scroller.scroll_top(),
            Command::SelectLast => prompt.scroller.scroll_bottom(),
            Command::Quit => return true,
            _ => (),
        }
    }

    false
}

pub fn handle_key_fuzzy_mode<T>(key: KeyEvent, fuzzy_finder: &mut FuzzyFinder<T>) {
    let input = &mut fuzzy_finder.input;

    match (key.code, key.modifiers) {
        (KeyCode::Down | KeyCode::Tab, _) | (KeyCode::Char('n'), KeyModifiers::CONTROL) => {
            fuzzy_finder.matched.next();
        }
        (KeyCode::Up | KeyCode::BackTab, _) | (KeyCode::Char('p'), KeyModifiers::CONTROL) => {
            fuzzy_finder.matched.previous();
        }
        _ if input.update(key) => fuzzy_finder.update_matches(),
        _ => {}
    }
}

fn handle_key_editing_mode(key: KeyEvent, app: &mut App) {
    match key.code {
        KeyCode::Enter => complete(app),
        KeyCode::Esc => abort(app),
        _ => {
            if app.fuzzy_finder.is_active() {
                handle_key_fuzzy_mode(key, &mut app.fuzzy_finder);
            } else if let Some(input) = &mut app.footer_input {
                let changed = input.update(key);

                if changed && matches!(app.mode, Mode::Search(_)) && OPTIONS.incremental_search {
                    app.search.pattern = app.footer_input.as_ref().unwrap().text.clone();
                    app.run_search(Direction::Forward);
                }
            }
        }
    }
}

fn complete(app: &mut App) {
    // A failure sets a new message, so an error from an earlier attempt with
    // the input doesn't outlive a successful one.
    app.message.clear();

    let res = match &app.mode {
        Mode::EntryRenaming => app.submit_input(App::rename_selected_entry),
        Mode::FolderCreation(top_level) => {
            let top_level = *top_level;
            app.submit_input(|app, name| app.create_folder(name, top_level))
        }
        Mode::GameCreation if app.game_creation.edit => {
            app.submit_input(|app, path| app.set_save_file_path(Path::new(path)))
        }
        Mode::GameCreation => app.handle_game_creation(),
        Mode::GameRenaming => app.submit_input(App::rename_selected_game),
        Mode::ProfileCreation => app.submit_input(App::create_profile),
        Mode::ProfileRenaming => app.submit_input(App::rename_selected_profile),
        Mode::Search(..) => {
            app.complete_search();
            Ok(())
        }
        Mode::Normal
            if app.fuzzy_finder.is_active() && !app.fuzzy_finder.matched.items.is_empty() =>
        {
            app.jump_to_entry();
            app.fuzzy_finder.reset();
            Ok(())
        }
        _ => Ok(()),
    };

    if let Err(error) = res {
        app.show_error(&error);
    }
}

fn abort(app: &mut App) {
    match &mut app.mode {
        Mode::GameSelection => {
            if app.library.active_game().is_none() {
                app.message
                    .set_warning("Can't abort while no game is selected");
            } else if app.shown_profile().is_none() {
                app.open_profile_window();
            } else {
                app.mode.select_previous();
            }
        }
        Mode::ProfileSelection => {
            if app.shown_profile().is_some() {
                app.mode.select_previous();
            } else {
                app.message
                    .set_warning("Can't abort while no profile is selected");
            }
        }
        Mode::GameCreation => match app.game_creation.step {
            Step::EnterName => app.close_input(),
            Step::EnterPath => {
                app.footer_input = None;

                if !bawa_core::presets().is_empty() {
                    app.game_creation.step = Step::PresetOrManual(false);
                } else {
                    app.leave_save_file_path();
                }
            }
            _ => unreachable!(),
        },
        Mode::EntryRenaming
        | Mode::FolderCreation(..)
        | Mode::ProfileCreation
        | Mode::ProfileRenaming
        | Mode::GameRenaming => app.close_input(),
        Mode::Search(_) => app.abort_search(),
        Mode::Normal => app.fuzzy_finder.reset(),
        Mode::Confirmation(_) => (),
    }
}
