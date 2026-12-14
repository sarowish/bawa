use anyhow::Context;
use bawa::{app, cli, config, ui};
use bawa_core::{SaveLibrary, default_state_dir};
use clap_complete::CompleteEnv;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    CompleteEnv::with_factory(cli::build_command).complete();

    let args = cli::build_command().get_matches();

    if cli::uses_config(&args) {
        config::set(config::Config::load(&args)?);
    }

    let state_dir = default_state_dir().context("couldn't find the state directory")?;
    let mut library = SaveLibrary::open(&state_dir)?;

    if cli::handle_subcommands(&mut library, &state_dir, &args)? {
        return Ok(());
    }

    let res = app::App::new(library, state_dir).run().await;
    ui::restore();

    if let Err(e) = res {
        eprintln!("{e:?}");
    }

    Ok(())
}
