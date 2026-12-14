pub mod keys;
pub mod options;
pub mod theme;

use self::{
    keys::{KeyBindings, UserKeyBindings},
    options::{Options, UserOptions},
};
use anyhow::{Context, Result};
use clap::ArgMatches;
use serde::Deserialize;
use std::{
    fs, io,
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
    /// Loads the configuration file selected by the command line arguments.
    ///
    /// Returns the defaults with `--no-config`, or when there's no file at
    /// the default location. A file given with `--config` must be readable.
    pub fn load(args: &ArgMatches) -> Result<Self> {
        if args.get_flag("no_config") {
            return Ok(Self::default());
        }

        let (path, is_default_path) = match args.get_one::<PathBuf>("config") {
            Some(path) => (path.to_owned(), false),
            None => (config_dir()?.join(CONFIG_FILE), true),
        };

        let contents = match fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(e) if is_default_path && e.kind() == io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(e) => {
                return Err(e).with_context(|| {
                    format!("Couldn't read the configuration file {}.", path.display())
                });
            }
        };

        let mut config = Self::default();
        config.merge(toml::from_str::<UserConfig>(&contents)?)?;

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

/// The folder the configuration file is read from by default.
fn config_dir() -> Result<PathBuf> {
    let dir = dirs::config_dir().context("Couldn't find config directory")?;
    Ok(dir.join(env!("CARGO_PKG_NAME")))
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

    #[test]
    fn load_fails_on_a_missing_file_given_with_config() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("config.toml");

        let args = cli::build_command()
            .try_get_matches_from(["bawa", "--config", missing.to_str().unwrap()])
            .unwrap();

        assert!(Config::load(&args).is_err());
    }
}
