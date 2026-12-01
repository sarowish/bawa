use clap::{Arg, ArgAction, ArgMatches, Command, builder::ValueParser};
pub use handlers::handle_subcommands;
use std::env;

mod commands;
mod completion;
mod handlers;

pub fn build_command() -> Command {
    Command::new(env!("CARGO_PKG_NAME"))
        .version(env!("CARGO_PKG_VERSION"))
        .about(env!("CARGO_PKG_DESCRIPTION"))
        .arg(
            Arg::new("config")
                .short('c')
                .long("config")
                .help("Path to configuration file")
                .value_parser(ValueParser::path_buf())
                .value_name("FILE"),
        )
        .arg(
            Arg::new("no_config")
                .long("no-config")
                .help("Ignore configuration file")
                .conflicts_with("config")
                .action(ArgAction::SetTrue),
        )
        .subcommands(commands::create_entry_subcommands())
        .subcommand(commands::create_game_subcommand())
        .subcommand(commands::create_profile_subcommand())
}

/// Returns whether running the command line `args` reads the configuration.
///
/// Only the TUI and output drawn with its widgets use it: `list`, and the
/// inline fuzzy finder. Other commands run without loading it, so a broken
/// configuration file doesn't stop them, such as when they're bound to
/// global key bindings.
pub fn uses_config(args: &ArgMatches) -> bool {
    match args.subcommand() {
        None => true,
        Some(("list", _)) => true,
        Some((_, args)) => args
            .try_get_one::<bool>("fuzzy")
            .is_ok_and(|fuzzy| fuzzy == Some(&true)),
    }
}

#[cfg(test)]
mod tests {
    use super::{build_command, uses_config};

    fn uses_config_for(args: &[&str]) -> bool {
        let args = build_command()
            .try_get_matches_from(std::iter::once("bawa").chain(args.iter().copied()))
            .unwrap();

        uses_config(&args)
    }

    #[test]
    fn tui_and_commands_drawing_with_its_widgets_use_config() {
        assert!(uses_config_for(&[]));
        assert!(uses_config_for(&["list"]));
        assert!(uses_config_for(&["load", "--fuzzy"]));
        assert!(uses_config_for(&["delete", "--fuzzy"]));
    }

    #[test]
    fn other_commands_dont_use_config() {
        assert!(!uses_config_for(&["load"]));
        assert!(!uses_config_for(&["load", "--random"]));
        assert!(!uses_config_for(&["import"]));
        assert!(!uses_config_for(&["game", "list"]));
        assert!(!uses_config_for(&["profile", "set", "name"]));
    }
}
