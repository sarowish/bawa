use bawa::{app, cli, config, ui};
use clap_complete::CompleteEnv;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    CompleteEnv::with_factory(cli::build_command).complete();

    let args = cli::build_command().get_matches();

    if cli::uses_config(&args) {
        config::set(config::Config::load(&args)?);
    }

    let mut app = app::App::new()?;

    if cli::handle_subcommands(&mut app, &args)? {
        return Ok(());
    }

    let res = app.run().await;
    ui::restore();

    if let Err(e) = res {
        eprintln!("{e:?}");
    }

    Ok(())
}
