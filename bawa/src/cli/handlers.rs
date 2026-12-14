use crate::{
    config::THEME,
    fuzzy_finder::{
        FuzzyFinder,
        picker::{self, display_path},
    },
    message::{describe, describe_problem},
    ui::tree::{NAME_SPAN, row_line, rows},
};

use anyhow::{Context, Result, bail};
use bawa_core::{Entries, EntryId, Error, Game, GameId, Parent, Position, ProfileId, SaveLibrary};
use clap::{ArgMatches, parser::ValueSource};
use ratatui::{
    backend::IntoCrossterm,
    crossterm::style::{StyledContent, Stylize},
    text::Line,
};
use std::path::{Path, PathBuf};

/// Runs the subcommand in `args`, if there is one, on `library`, which was
/// opened at `state_dir`. Returns whether there was one.
///
/// Reads only what the subcommand needs: entry commands read the active game
/// and its active profile, profile commands the active game. Prints the
/// problems the library ran into to stderr, whether the subcommand succeeded
/// or not.
pub fn handle_subcommands(
    library: &mut SaveLibrary,
    state_dir: &Path,
    args: &ArgMatches,
) -> Result<bool> {
    let Some((name, args)) = args.subcommand() else {
        return Ok(false);
    };

    let result = match name {
        "list" => handle_list_subcommand(library),
        "load" => handle_load_subcommand(library, state_dir, args),
        "import" => handle_import_subcommand(library),
        "rename" => handle_rename_subcommand(library, args),
        "delete" => handle_delete_subcommand(library, args),
        "game" => handle_game_subcommand(library, args),
        "profile" => handle_profile_subcommand(library, args),
        _ => unreachable!("clap only accepts the subcommands above"),
    };

    for problem in library.problems() {
        eprintln!("warning: {}", describe_problem(problem, state_dir));
    }

    result.map(|()| true)
}

fn handle_list_subcommand(library: &mut SaveLibrary) -> Result<()> {
    for line in list_lines(&read_shown_entries(library)?) {
        for span in line.spans {
            print!(
                "{}",
                StyledContent::new(span.style.into_crossterm(), span.content)
            );
        }

        println!();
    }

    Ok(())
}

/// Writes every entry of the profile as a line, as the TUI shows them with
/// every folder open.
fn list_lines(entries: &Entries) -> Vec<Line<'static>> {
    let active = entries.active_save();

    (rows(entries, |_| true).iter())
        .map(|row| {
            let mut line = row_line(row, Some(row.id) == active);

            if let Some(marker) = line.spans.get_mut(NAME_SPAN + 1) {
                marker.style = THEME.active;
            }

            line
        })
        .collect()
}

fn handle_load_subcommand(
    library: &mut SaveLibrary,
    state_dir: &Path,
    args: &ArgMatches,
) -> Result<()> {
    let entries = read_shown_entries(library)?;

    let (save, mark_active) = if let Some(save) = selected_entry(&entries, args)? {
        (save, true)
    } else if !any_args(args) {
        let save = (entries.active_save())
            .context("no active save file exists for the selected profile")?;
        (save, false)
    } else if args.get_flag("random") {
        let saves: Vec<EntryId> = (entries.iter())
            .filter(|id| entries.get(*id).is_some_and(|entry| !entry.is_folder()))
            .collect();
        let save =
            fastrand::choice(saves).context("the selected profile contains no save files")?;
        (save, true)
    } else {
        bail!("No save file was selected.");
    };

    let path = display_path(&entries, save);

    match library.load(save, mark_active) {
        Ok(()) => println!("Loaded {path}"),
        Err(Error::LoadNotRecorded { source }) => {
            println!("Loaded {path}");
            eprintln!(
                "warning: loaded {path}, but couldn't make it active: {}",
                describe(&source, state_dir)
            );
        }
        Err(error) => return Err(error.into()),
    }

    Ok(())
}

fn handle_import_subcommand(library: &mut SaveLibrary) -> Result<()> {
    let profile = read_shown_profile(library)?;
    library.import_save(Position::Last(Parent::Profile(profile)))?;

    Ok(())
}

fn handle_rename_subcommand(library: &mut SaveLibrary, args: &ArgMatches) -> Result<()> {
    let entry = selected_entry(&read_shown_entries(library)?, args)?
        .context("No save file was selected.")?;
    library.rename_entry(entry, args.get_one::<String>("new_name").unwrap())?;

    Ok(())
}

fn handle_delete_subcommand(library: &mut SaveLibrary, args: &ArgMatches) -> Result<()> {
    let entry = selected_entry(&read_shown_entries(library)?, args)?
        .context("No save file was selected.")?;
    library.delete_entries([entry])?;

    Ok(())
}

fn handle_game_subcommand(library: &mut SaveLibrary, args: &ArgMatches) -> Result<()> {
    match args.subcommand() {
        Some(("create", args)) => {
            let path = args.get_one::<PathBuf>("savefile_path").unwrap();
            let path = std::path::absolute(path)
                .with_context(|| format!("couldn't make {} absolute", path.display()))?;

            library.create_game(args.get_one::<String>("game_name").unwrap(), &path)?;
        }
        Some(("delete", args)) => library.delete_game(selected_game(library, args)?)?,
        Some(("rename", args)) => {
            let game = selected_game(library, args)?;
            library.rename_game(game, args.get_one::<String>("new_name").unwrap())?;
        }
        Some(("list", args)) => {
            let names = library.games().map(Game::name);
            let active = (library.active_game())
                .and_then(|id| library.games().position(|game| game.id() == id));
            print_list(names, active, args);
        }
        Some(("set", args)) => library.set_active_game(selected_game(library, args)?)?,
        _ => (),
    }

    Ok(())
}

fn handle_profile_subcommand(library: &mut SaveLibrary, args: &ArgMatches) -> Result<()> {
    let game = library.active_game().context("No game is selected.")?;
    library.read_game(game)?;

    match args.subcommand() {
        Some(("create", args)) => {
            library.create_profile(game, args.get_one::<String>("profile_name").unwrap())?;
        }
        Some(("delete", args)) => library.delete_profile(selected_profile(library, game, args)?)?,
        Some(("rename", args)) => {
            let profile = selected_profile(library, game, args)?;
            library.rename_profile(profile, args.get_one::<String>("new_name").unwrap())?;
        }
        Some(("list", args)) => {
            let game = library.game(game)?;
            let profiles = game.profiles().into_iter().flatten();
            let active = (game.active_profile()).and_then(|id| {
                (game.profiles().into_iter().flatten()).position(|profile| profile.id() == id)
            });
            print_list(profiles.map(|profile| profile.name()), active, args);
        }
        Some(("set", args)) => {
            library.set_active_profile(selected_profile(library, game, args)?)?;
        }
        _ => (),
    }

    Ok(())
}

/// Prints the names of a game or profile list, with their indices unless
/// `--no-index` is given, marking the active one, at index `active`.
fn print_list<'a>(
    names: impl Iterator<Item = &'a std::ffi::OsStr>,
    active: Option<usize>,
    args: &ArgMatches,
) {
    for (idx, name) in names.enumerate() {
        let index = if args.get_flag("no_index") {
            String::new()
        } else {
            format!("[{idx}] ").bold().to_string()
        };
        let marker = if active == Some(idx) {
            " (*)".yellow().bold().to_string()
        } else {
            String::new()
        };

        println!("{index}{}{marker}", name.to_string_lossy());
    }
}

/// Returns whether any argument was given on the command line.
fn any_args(args: &ArgMatches) -> bool {
    args.ids()
        .filter_map(|id| args.value_source(id.as_str()))
        .any(|value| value == ValueSource::CommandLine)
}

/// Reads the active game and its active profile, and returns the profile.
fn read_shown_profile(library: &mut SaveLibrary) -> Result<ProfileId> {
    let game = library.active_game().context("No profile is selected.")?;
    library.read_game(game)?;

    let profile = (library.game(game)?.active_profile()).context("No profile is selected.")?;
    library.read_profile(profile)?;

    Ok(profile)
}

/// Reads the active game and its active profile, and returns the profile's
/// entries.
fn read_shown_entries(library: &mut SaveLibrary) -> Result<Entries<'_>> {
    let profile = read_shown_profile(library)?;
    Ok(library.entries(profile)?)
}

/// Returns the entry the arguments select: the one at the path given, or with
/// `--fuzzy`, the one picked in the fuzzy finder, which starts with the path
/// given as its input. `None` if neither is given, or nothing was picked.
fn selected_entry(entries: &Entries, args: &ArgMatches) -> Result<Option<EntryId>> {
    let path = args.get_one::<String>("relative_path");

    if args.get_flag("fuzzy") {
        let mut fuzzy_finder = FuzzyFinder::default();
        fuzzy_finder.input.set_text(path.map_or("", String::as_str));
        fuzzy_finder.set_items(picker::saves(entries));

        return Ok(fuzzy_finder.run_inline()?.copied());
    }

    let Some(path) = path else {
        return Ok(None);
    };

    // Entry paths are joined with `/`, but paths on Windows are usually
    // written with `\`.
    #[cfg(windows)]
    let path = &path.replace('\\', "/");

    let entry = entries
        .entry_by_path(path)
        .with_context(|| format!("There is no entry at {path}."))?;

    Ok(Some(entry))
}

/// Returns the game the arguments select: by index, by name, or the active
/// game if neither is given.
fn selected_game(library: &SaveLibrary, args: &ArgMatches) -> Result<GameId> {
    if let Some(&idx) = args.get_one::<usize>("by_index") {
        let game = library.games().nth(idx);
        return Ok(game
            .with_context(|| format!("Game index {idx} is out of range."))?
            .id());
    }

    if let Some(name) = args.get_one::<String>("game_name") {
        let game = library.game_by_name(name);
        return Ok(game
            .with_context(|| format!("No game with the name \"{name}\"."))?
            .id());
    }

    library.active_game().context("No game is selected.")
}

/// Returns the profile of `game` the arguments select: by index, by name, or
/// the game's active profile if neither is given.
fn selected_profile(library: &SaveLibrary, game: GameId, args: &ArgMatches) -> Result<ProfileId> {
    let game = library.game(game)?;
    let mut profiles = game.profiles().into_iter().flatten();

    if let Some(&idx) = args.get_one::<usize>("by_index") {
        let profile = profiles.nth(idx);
        return Ok(
            (profile.with_context(|| format!("Profile index {idx} is out of range.")))?.id(),
        );
    }

    if let Some(name) = args.get_one::<String>("profile_name") {
        let profile = game.profile_by_name(name);
        return Ok(
            (profile.with_context(|| format!("No profile with the name \"{name}\".")))?.id(),
        );
    }

    game.active_profile().context("No profile is selected.")
}

#[cfg(test)]
mod tests {
    use super::{handle_subcommands, list_lines, read_shown_entries};
    use crate::{cli::build_command, testing::profile_with};
    use bawa_core::SaveLibrary;
    use std::{fs, path::Path};
    use tempfile::TempDir;

    fn run(library: &mut SaveLibrary, state_dir: &Path, args: &[&str]) -> anyhow::Result<bool> {
        let args = build_command()
            .try_get_matches_from(std::iter::once("bawa").chain(args.iter().copied()))
            .unwrap();

        handle_subcommands(library, state_dir, &args)
    }

    /// Returns a library with the games a, b and c, with no active game.
    fn three_games() -> (TempDir, SaveLibrary) {
        let dir = TempDir::new().unwrap();

        for name in ["a", "b", "c"] {
            fs::create_dir(dir.path().join(name)).unwrap();
        }

        let library = SaveLibrary::open(dir.path()).unwrap();
        (dir, library)
    }

    fn game_names(library: &SaveLibrary) -> Vec<String> {
        (library.games())
            .map(|game| game.name().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_game_is_selected_by_its_index_in_the_sorted_list() {
        let (dir, mut library) = three_games();

        run(
            &mut library,
            dir.path(),
            &["game", "rename", "-i", "1", "x"],
        )
        .unwrap();

        assert_eq!(game_names(&library), ["a", "c", "x"]);
    }

    #[test]
    fn game_delete_takes_the_active_game_only_without_a_name() {
        let (dir, mut library) = three_games();
        run(&mut library, dir.path(), &["game", "set", "a"]).unwrap();

        assert!(run(&mut library, dir.path(), &["game", "delete", "d"]).is_err());
        assert_eq!(game_names(&library), ["a", "b", "c"]);

        run(&mut library, dir.path(), &["game", "delete"]).unwrap();
        assert_eq!(game_names(&library), ["b", "c"]);
    }

    #[test]
    fn an_entry_is_selected_by_its_path_in_the_profile() {
        let (dir, mut library, _) = profile_with(&["a/", "a/s", "s"]);
        library
            .set_active_game(library.game_by_name("g").unwrap().id())
            .unwrap();
        let profile = library
            .game_by_name("g")
            .unwrap()
            .profile_by_name("p")
            .unwrap()
            .id();
        library.set_active_profile(profile).unwrap();

        run(&mut library, dir.path(), &["delete", "a/s"]).unwrap();

        let entries = read_shown_entries(&mut library).unwrap();
        assert!(entries.entry_by_path("a/s").is_none());
        assert!(entries.entry_by_path("s").is_some());
    }

    #[cfg(unix)]
    #[test]
    fn game_and_profile_commands_dont_need_the_active_profile() {
        use std::os::unix::fs::PermissionsExt;

        let (dir, mut library, profile) = profile_with(&[]);
        fs::create_dir(dir.path().join("h")).unwrap();
        library.read_games().unwrap();
        library
            .set_active_game(library.game_by_name("g").unwrap().id())
            .unwrap();
        library.set_active_profile(profile).unwrap();

        let profile_dir = dir.path().join("g/p");
        fs::set_permissions(&profile_dir, fs::Permissions::from_mode(0o000)).unwrap();

        let created = run(&mut library, dir.path(), &["profile", "create", "q"]);
        let set = run(&mut library, dir.path(), &["game", "set", "h"]);

        fs::set_permissions(&profile_dir, fs::Permissions::from_mode(0o755)).unwrap();
        created.unwrap();
        set.unwrap();
    }

    #[test]
    fn list_marks_the_active_save() {
        let (_dir, mut library, profile) = profile_with(&["a", "b"]);
        let b = library
            .entries(profile)
            .unwrap()
            .entry_by_path("b")
            .unwrap();
        library.set_active_save(b).unwrap();

        let lines: Vec<String> = list_lines(&library.entries(profile).unwrap())
            .iter()
            .map(ToString::to_string)
            .collect();

        assert!(!lines[0].ends_with(" (*)"));
        assert!(lines[1].ends_with("b (*)"));
    }
}
