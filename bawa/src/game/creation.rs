use crate::app::StatefulList;
#[cfg(any(target_os = "linux", windows))]
use anyhow::Context;
use anyhow::Result;
use std::{
    fmt::Display,
    path::{Path, PathBuf},
};

/// Whether this system has presets. Presets find the save files of the
/// Windows versions of the games, which run on Windows and, through Proton,
/// on Linux.
pub const PRESETS_AVAILABLE: bool = cfg!(any(target_os = "linux", windows));

pub struct Preset {
    name: &'static str,
    #[cfg_attr(
        not(target_os = "linux"),
        expect(dead_code, reason = "only Proton prefixes are named after it")
    )]
    steam_app_id: &'static str,
    folder_name: &'static str,
    file_name: &'static str,
}

/// A folder in a Windows user's profile that games keep their saves in.
#[derive(Clone, Copy)]
enum WindowsFolder {
    RoamingAppData,
    Documents,
}

impl Preset {
    pub fn get_from_data_dir(&self) -> Result<Vec<String>> {
        self.get_savefiles(&self.windows_folder(WindowsFolder::RoamingAppData)?)
    }

    pub fn get_from_documents_dir(&self) -> Result<Vec<String>> {
        self.get_savefiles(&self.windows_folder(WindowsFolder::Documents)?)
    }

    /// Finds `folder` in the game's Proton prefix.
    #[cfg(target_os = "linux")]
    fn windows_folder(&self, folder: WindowsFolder) -> Result<PathBuf> {
        let user_dir = dirs::data_dir()
            .context("Couldn't find data directory")?
            .join("Steam/steamapps/compatdata")
            .join(self.steam_app_id)
            .join("pfx/drive_c/users/steamuser");

        Ok(user_dir.join(match folder {
            WindowsFolder::RoamingAppData => "AppData/Roaming",
            WindowsFolder::Documents => "Documents",
        }))
    }

    #[cfg(windows)]
    fn windows_folder(&self, folder: WindowsFolder) -> Result<PathBuf> {
        match folder {
            WindowsFolder::RoamingAppData => {
                dirs::data_dir().context("Couldn't find data directory")
            }
            WindowsFolder::Documents => {
                dirs::document_dir().context("Couldn't find documents directory")
            }
        }
    }

    #[cfg(not(any(target_os = "linux", windows)))]
    fn windows_folder(&self, _folder: WindowsFolder) -> Result<PathBuf> {
        anyhow::bail!("Presets are only available on Linux and Windows.")
    }

    fn get_savefiles(&self, windows_folder: &Path) -> Result<Vec<String>> {
        let directory = windows_folder.join(self.folder_name);
        let mut paths = Vec::new();
        for entry in directory.read_dir()? {
            let mut path = entry?.path();
            if path.is_dir() && is_steam_id(&path.file_name().unwrap_or_default().to_string_lossy())
            {
                path.push(self.file_name);
                paths.push(path.to_string_lossy().into_owned());
            }
        }
        Ok(paths)
    }
}

impl Display for Preset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name)
    }
}

const DARK_SOULS_REMASTERED: Preset = Preset {
    name: "Dark Souls Remastered",
    steam_app_id: "570940",
    #[cfg(unix)]
    folder_name: "NBGI/DARK SOULS REMASTERED",
    #[cfg(windows)]
    folder_name: "NBGI\\DARK SOULS REMASTERED",
    file_name: "DRAKS0005.sl2",
};

const DARK_SOULS2: Preset = Preset {
    name: "Dark Souls II",
    steam_app_id: "236430",
    folder_name: "DarkSoulsII",
    file_name: "DARKSII0000.sl2",
};

const DARK_SOULS2_SOTFS: Preset = Preset {
    name: "Dark Souls II: SotFS",
    steam_app_id: "335300",
    folder_name: "DarkSoulsII",
    file_name: "DS2SOFS0000.sl2",
};

const DARK_SOULS3: Preset = Preset {
    name: "Dark Souls III",
    steam_app_id: "374320",
    folder_name: "DarkSoulsIII",
    file_name: "DS30000.sl2",
};

const SEKIRO: Preset = Preset {
    name: "Sekiro",
    steam_app_id: "814380",
    folder_name: "Sekiro",
    file_name: "S0000.sl2",
};

const ELDEN_RING: Preset = Preset {
    name: "Elden Ring",
    steam_app_id: "1245620",
    folder_name: "EldenRing",
    file_name: "ER0000.sl2",
};

pub fn is_64_bit_steam_id(dir_name: &str) -> bool {
    dir_name.starts_with("76561")
        && dir_name.len() == 17
        && dir_name.chars().all(|c| c.is_ascii_digit())
}

/// Whether `dir_name` names a Steam account the way the games name their
/// save folders: by the account's 64-bit Steam ID in decimal or hexadecimal,
/// or by its 32-bit account ID in hexadecimal.
pub fn is_steam_id(dir_name: &str) -> bool {
    const INDIVIDUAL_IDENTIFIER: u64 = 0x0110000100000000;

    if is_64_bit_steam_id(dir_name) {
        return true;
    }

    // `from_str_radix` also accepts a leading `+`.
    if !dir_name.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return false;
    }
    let Ok(hex) = u64::from_str_radix(dir_name, 16) else {
        return false;
    };

    is_64_bit_steam_id(&hex.to_string())
        || u32::try_from(hex).is_ok_and(|account| {
            is_64_bit_steam_id(&(u64::from(account) + INDIVIDUAL_IDENTIFIER).to_string())
        })
}

#[derive(Default)]
pub enum Step {
    #[default]
    EnterName,
    PresetOrManual(bool),
    Presets(StatefulList<Preset>),
    SaveFileLocations(StatefulList<String>),
    EnterPath,
}

#[derive(Default)]
pub struct CreatingGame {
    pub name: Option<String>,
    pub edit: bool,
    pub step: Step,
}

impl CreatingGame {
    /// Starts editing the selected game's save-file path. Follow it with
    /// `App::choose_save_file_path`.
    pub fn edit_path() -> Self {
        Self {
            edit: true,
            ..Self::default()
        }
    }

    pub fn load_presets(&mut self) {
        let presets = vec![
            DARK_SOULS_REMASTERED,
            DARK_SOULS2,
            DARK_SOULS2_SOTFS,
            DARK_SOULS3,
            SEKIRO,
            ELDEN_RING,
        ];

        self.step = Step::Presets(StatefulList::with_items(presets));
    }
}

#[cfg(test)]
mod tests {
    use super::is_steam_id;

    // 0x0110000100000000 + 10 = 76561197960265738, the Steam ID of the
    // account with ID 10.

    #[test]
    fn is_steam_id_accepts_each_naming() {
        assert!(is_steam_id("76561197960265738"));
        assert!(is_steam_id("011000010000000a"));
        assert!(is_steam_id("a"));
    }

    #[test]
    fn is_steam_id_rejects_names_that_are_not_hexadecimal() {
        assert!(!is_steam_id("Logs"));
        assert!(!is_steam_id("+a"));
    }

    #[test]
    fn is_steam_id_rejects_hexadecimal_too_large_for_an_account() {
        assert!(!is_steam_id("ffffffffffffffff"));
    }
}
