pub mod keys;
pub mod options;
pub mod theme;

use self::{
    keys::{KeyBindings, UserKeyBindings},
    options::{Options, UserOptions},
};
use crate::utils;
use anyhow::Result;
use clap::ArgMatches;
use serde::Deserialize;
use std::{
    fs,
    path::PathBuf,
    sync::{LazyLock, OnceLock},
};
use theme::{Theme, UserTheme};

static CONFIG: OnceLock<Config> = OnceLock::new();
pub static OPTIONS: LazyLock<&Options> = LazyLock::new(|| &config().options);
pub static KEY_BINDINGS: LazyLock<&KeyBindings> = LazyLock::new(|| &config().key_bindings);
pub static THEME: LazyLock<&Theme> = LazyLock::new(|| &config().theme);
const CONFIG_FILE: &str = "config.toml";

#[derive(Deserialize)]
struct UserConfig {
    #[serde(flatten)]
    options: UserOptions,
    theme: Option<UserTheme>,
    key_bindings: Option<UserKeyBindings>,
}

#[derive(Default)]
pub struct Config {
    pub options: Options,
    pub theme: Theme,
    pub key_bindings: KeyBindings,
}

/// Makes `config` the configuration that `OPTIONS`, `KEY_BINDINGS` and `THEME`
/// read from.
///
/// # Panics
///
/// If the configuration was already set, or already read, which locks in the
/// defaults.
pub fn set(config: Config) {
    assert!(
        CONFIG.set(config).is_ok(),
        "the configuration was set twice, or was read before it was set and fell back to the defaults"
    );
}

/// Returns the configuration that was set, or the defaults if none was.
fn config() -> &'static Config {
    CONFIG.get_or_init(Config::default)
}

impl Config {
    /// Loads the configuration file selected by the command line arguments,
    /// or returns the defaults if it's disabled or can't be read.
    pub fn load(args: &ArgMatches) -> Result<Self> {
        let mut config = Self::default();

        let config_path =
            (!args.get_flag("no_config")).then_some(match args.get_one::<PathBuf>("config") {
                Some(path) => path.to_owned(),
                None => utils::get_config_dir()?.join(CONFIG_FILE),
            });

        let config_str = config_path.as_ref().map(fs::read_to_string);

        if let Some(Ok(user_config)) = &config_str {
            let user_config = toml::from_str::<UserConfig>(user_config)?;
            config.merge(user_config)?;
        }

        Ok(config)
    }
}

impl MergeConfig for Config {
    type Other = UserConfig;

    fn merge(&mut self, user_config: Self::Other) -> Result<()> {
        self.options.merge(user_config.options)?;

        if let Some(theme) = user_config.theme {
            self.theme.merge(theme)?;
        }

        if let Some(key_bindings) = user_config.key_bindings {
            self.key_bindings.merge(key_bindings)?;
        }

        Ok(())
    }
}

trait MergeConfig {
    type Other;

    fn merge(&mut self, user_config: Self::Other) -> Result<()>;
}

#[cfg(test)]
mod tests {
    use super::{Config, UserConfig};
    use crate::cli;
    use std::{fs, io::Write, path::PathBuf};
    use tempfile::NamedTempFile;

    pub fn read_example_config() -> UserConfig {
        let config_path = PathBuf::from("example/config.toml");
        let config_str = fs::read_to_string(config_path).unwrap();
        toml::from_str::<UserConfig>(&config_str).unwrap()
    }

    fn load_from(contents: &str) -> anyhow::Result<Config> {
        let mut file = NamedTempFile::new().unwrap();
        file.write_all(contents.as_bytes()).unwrap();

        let args = cli::build_command()
            .try_get_matches_from(["bawa", "--config", file.path().to_str().unwrap()])
            .unwrap();

        Config::load(&args)
    }

    #[test]
    fn load_reads_the_file_given_with_config() {
        let config = load_from("hide_extensions = true").unwrap();

        assert!(config.options.hide_extensions);
    }

    #[test]
    fn load_fails_on_an_invalid_file() {
        assert!(load_from("hide_extensions = ").is_err());
    }
}
