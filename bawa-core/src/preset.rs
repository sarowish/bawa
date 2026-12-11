//! Presets: where the games bawa knows keep their save files.

use crate::{
    error::{FindUserFolderSnafu, Result},
    fs,
};
#[cfg(any(target_os = "linux", windows))]
use snafu::OptionExt;
use std::{fmt, path::PathBuf};

/// A game whose save files bawa can find.
///
/// Presets find the save files of the Windows versions of the games, which
/// run on Windows and, through Proton, on Linux.
pub struct Preset {
    name: &'static str,
    #[cfg_attr(
        not(target_os = "linux"),
        expect(dead_code, reason = "only Proton prefixes are named after it")
    )]
    steam_app_id: &'static str,
    /// The game's folder in `windows_folder`, holding a folder for each
    /// Steam account.
    folder_name: &'static str,
    /// The name of the save file in an account's folder.
    file_name: &'static str,
    #[cfg_attr(
        not(any(target_os = "linux", windows)),
        expect(dead_code, reason = "presets are only offered on Linux and Windows")
    )]
    windows_folder: WindowsFolder,
}

/// A folder in a Windows user's profile that games keep their saves in.
#[derive(Clone, Copy)]
enum WindowsFolder {
    RoamingAppData,
    Documents,
}

/// Returns the presets, or none on systems other than Linux and Windows.
pub fn presets() -> &'static [Preset] {
    if cfg!(any(target_os = "linux", windows)) {
        PRESETS
    } else {
        &[]
    }
}

impl Preset {
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Returns the path of the game's save file for each Steam account that
    /// has one, sorted by the account's folder name.
    pub fn save_files(&self) -> Result<Vec<PathBuf>> {
        let folder = self.user_folder()?.join(self.folder_name);

        let mut accounts = fs::read_folder(&folder)?;
        accounts.retain(|item| item.is_folder && item.name.to_str().is_some_and(is_steam_id));
        fs::sort_by_name(&mut accounts, |item| &item.name);

        Ok((accounts.into_iter())
            .map(|item| folder.join(item.name).join(self.file_name))
            .collect())
    }

    /// Finds the user folder the game keeps its saves in, in the game's
    /// Proton prefix.
    #[cfg(target_os = "linux")]
    fn user_folder(&self) -> Result<PathBuf> {
        let user_dir = dirs::data_dir()
            .context(FindUserFolderSnafu { folder: "data" })?
            .join("Steam/steamapps/compatdata")
            .join(self.steam_app_id)
            .join("pfx/drive_c/users/steamuser");

        Ok(user_dir.join(match self.windows_folder {
            WindowsFolder::RoamingAppData => "AppData/Roaming",
            WindowsFolder::Documents => "Documents",
        }))
    }

    /// Finds the user folder the game keeps its saves in.
    #[cfg(windows)]
    fn user_folder(&self) -> Result<PathBuf> {
        match self.windows_folder {
            WindowsFolder::RoamingAppData => dirs::data_dir().context(FindUserFolderSnafu {
                folder: "Roaming AppData",
            }),
            WindowsFolder::Documents => dirs::document_dir().context(FindUserFolderSnafu {
                folder: "Documents",
            }),
        }
    }

    /// There are no presets on other systems, so nothing calls this.
    #[cfg(not(any(target_os = "linux", windows)))]
    fn user_folder(&self) -> Result<PathBuf> {
        FindUserFolderSnafu { folder: "Windows" }.fail()
    }
}

impl fmt::Display for Preset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name)
    }
}

const PRESETS: &[Preset] = &[
    Preset {
        name: "Dark Souls Remastered",
        steam_app_id: "570940",
        #[cfg(unix)]
        folder_name: "NBGI/DARK SOULS REMASTERED",
        #[cfg(windows)]
        folder_name: "NBGI\\DARK SOULS REMASTERED",
        file_name: "DRAKS0005.sl2",
        windows_folder: WindowsFolder::Documents,
    },
    Preset {
        name: "Dark Souls II",
        steam_app_id: "236430",
        folder_name: "DarkSoulsII",
        file_name: "DARKSII0000.sl2",
        windows_folder: WindowsFolder::RoamingAppData,
    },
    Preset {
        name: "Dark Souls II: SotFS",
        steam_app_id: "335300",
        folder_name: "DarkSoulsII",
        file_name: "DS2SOFS0000.sl2",
        windows_folder: WindowsFolder::RoamingAppData,
    },
    Preset {
        name: "Dark Souls III",
        steam_app_id: "374320",
        folder_name: "DarkSoulsIII",
        file_name: "DS30000.sl2",
        windows_folder: WindowsFolder::RoamingAppData,
    },
    Preset {
        name: "Sekiro",
        steam_app_id: "814380",
        folder_name: "Sekiro",
        file_name: "S0000.sl2",
        windows_folder: WindowsFolder::RoamingAppData,
    },
    Preset {
        name: "Elden Ring",
        steam_app_id: "1245620",
        folder_name: "EldenRing",
        file_name: "ER0000.sl2",
        windows_folder: WindowsFolder::RoamingAppData,
    },
];

fn is_64_bit_steam_id(dir_name: &str) -> bool {
    dir_name.starts_with("76561")
        && dir_name.len() == 17
        && dir_name.chars().all(|c| c.is_ascii_digit())
}

/// Whether `dir_name` names a Steam account the way the games name their
/// save folders: by the account's 64-bit Steam ID in decimal or hexadecimal,
/// or by its 32-bit account ID in hexadecimal.
fn is_steam_id(dir_name: &str) -> bool {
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
