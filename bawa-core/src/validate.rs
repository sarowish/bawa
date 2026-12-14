//! Checks for names and paths given to the library.

use crate::{
    error::{
        InvalidNameReason, InvalidNameSnafu, InvalidSaveFilePathReason, InvalidSaveFilePathSnafu,
        Result,
    },
    fs::real_path,
};
use std::{fs, path::Path};

/// Checks that `name` can be used for a new game, profile or entry, and
/// fails with [`Error::InvalidName`](crate::Error::InvalidName) if it can't.
/// Operations that take a name check it too; this lets a frontend check a
/// name as soon as it's entered. Whether the name is taken isn't checked.
///
/// Besides the rules of every system, it applies the ones for names that
/// Windows would change or read as something else without failing. The
/// characters Windows refuses outright are left to Windows.
pub fn validate_name(name: &str) -> Result<()> {
    match check_name(name, cfg!(windows)) {
        Some(reason) => InvalidNameSnafu { name, reason }.fail(),
        None => Ok(()),
    }
}

/// Returns why `name` can't be used, if it can't, applying Windows' rules
/// too if `windows` is `true`.
fn check_name(name: &str, windows: bool) -> Option<InvalidNameReason> {
    let is_separator = |c| c == '/' || (windows && (c == '\\' || c == ':'));

    if name.is_empty() {
        Some(InvalidNameReason::Empty)
    } else if name.contains(is_separator) {
        Some(InvalidNameReason::Separator)
    } else if name.starts_with('.') {
        // Also rules out `.` and `..`.
        Some(InvalidNameReason::StartsWithDot)
    } else if name.contains(char::is_control) {
        Some(InvalidNameReason::ControlCharacter)
    } else if windows && name.ends_with(['.', ' ']) {
        Some(InvalidNameReason::EndsWithDotOrSpace)
    } else if windows && is_reserved_on_windows(name) {
        Some(InvalidNameReason::Reserved)
    } else {
        None
    }
}

/// Returns `true` for the names of Windows devices, which Windows also
/// reads into names that add an extension, like `NUL.txt`.
fn is_reserved_on_windows(name: &str) -> bool {
    const DEVICES: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    const NUMBERED: [&str; 2] = ["COM", "LPT"];
    const DIGITS: [&str; 13] = [
        "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "¹", "²", "³",
    ];

    let stem = name.split('.').next().unwrap_or(name);

    DEVICES
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
        || NUMBERED.iter().any(|device| {
            stem.get(..device.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(device))
                && DIGITS.contains(&&stem[device.len()..])
        })
}

/// Checks that `path` can be used as the save file path of a game in the
/// state directory at `state_dir`. The file doesn't have to exist yet: a game
/// may not have saved anything.
pub(crate) fn validate_save_file_path(path: &Path, state_dir: &Path) -> Result<()> {
    let fail = |reason| InvalidSaveFilePathSnafu { path, reason }.fail();

    if !path.is_absolute() {
        return fail(InvalidSaveFilePathReason::Relative);
    }

    if path.to_str().is_none() {
        return fail(InvalidSaveFilePathReason::NotUtf8);
    }

    if path.file_name().is_none() {
        return fail(InvalidSaveFilePathReason::NoFileName);
    }

    ensure_outside_state_dir(path, state_dir)?;

    if fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()) {
        return fail(InvalidSaveFilePathReason::Folder);
    }

    Ok(())
}

/// Checks that the save file path `path` isn't inside the state directory at
/// `state_dir`, where loading a save would overwrite part of the library.
/// Symbolic links and `..` can't hide it, unless they're created after the
/// check.
pub(crate) fn ensure_outside_state_dir(path: &Path, state_dir: &Path) -> Result<()> {
    if real_path(path).starts_with(real_path(state_dir)) {
        let reason = InvalidSaveFilePathReason::InsideStateDir;
        return InvalidSaveFilePathSnafu { path, reason }.fail();
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{check_name, validate_save_file_path};
    use crate::error::{Error, InvalidNameReason, InvalidSaveFilePathReason};
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn names_that_would_break_something_are_refused() {
        use InvalidNameReason::*;

        let cases = [
            ("", false, Empty),
            ("a/b", false, Separator),
            (r"a\b", true, Separator),
            ("Phase 2: Malenia", true, Separator),
            ("C:save", true, Separator),
            (".save", false, StartsWithDot),
            ("..", false, StartsWithDot),
            ("a\nb", false, ControlCharacter),
            ("a\u{7f}", false, ControlCharacter),
            ("save.", true, EndsWithDotOrSpace),
            ("save ", true, EndsWithDotOrSpace),
            ("con", true, Reserved),
            ("NUL.txt", true, Reserved),
            ("LPT9", true, Reserved),
            ("COM²", true, Reserved),
        ];

        for (name, windows, reason) in cases {
            assert_eq!(check_name(name, windows), Some(reason), "{name:?}");
        }
    }

    #[test]
    fn names_only_windows_refuses_are_fine_elsewhere() {
        let names = [
            r"a\b",
            "Phase 2: Malenia",
            "save.",
            "save ",
            "CON",
            "Malenia, before phase 2",
        ];

        for name in names {
            assert_eq!(check_name(name, false), None, "{name:?}");
        }

        for name in ["CONSOLE", "COM10", "LPT", "Malenia, before phase 2"] {
            assert_eq!(check_name(name, true), None, "{name:?}");
        }
    }

    #[test]
    fn save_file_paths_that_would_break_loading_are_refused() {
        use InvalidSaveFilePathReason::*;

        let dir = TempDir::new().unwrap();
        let state_dir = dir.path().join("state");
        let game = dir.path().join("game");
        fs::create_dir_all(state_dir.join("Elden Ring")).unwrap();
        fs::create_dir_all(game.join("saves")).unwrap();

        let cases = [
            ("save.sl2".into(), Relative),
            (dir.path().join(".."), NoFileName),
            (state_dir.join("Elden Ring/save.sl2"), InsideStateDir),
            (game.join("../state/save.sl2"), InsideStateDir),
            (game.join("saves"), Folder),
        ];

        for (path, reason) in cases {
            let Err(Error::InvalidSaveFilePath { reason: found, .. }) =
                validate_save_file_path(&path, &state_dir)
            else {
                panic!("{} should be refused", path.display());
            };

            assert_eq!(found, reason, "{}", path.display());
        }

        // The file doesn't have to exist yet.
        validate_save_file_path(&game.join("saves/ER0000.sl2"), &state_dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_save_file_path_that_isnt_utf8_is_refused() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

        let path = Path::new("/saves").join(OsStr::from_bytes(b"\xff.sl2"));
        let error = validate_save_file_path(&path, Path::new("/state")).unwrap_err();

        assert!(matches!(
            error,
            Error::InvalidSaveFilePath {
                reason: InvalidSaveFilePathReason::NotUtf8,
                ..
            }
        ));
    }

    #[cfg(unix)]
    #[test]
    fn the_state_dir_is_found_behind_symbolic_links_and_missing_folders() {
        use std::os::unix::fs::symlink;

        let dir = TempDir::new().unwrap();
        fs::create_dir_all(dir.path().join("real/state")).unwrap();
        fs::create_dir(dir.path().join("game")).unwrap();
        symlink(dir.path().join("real"), dir.path().join("home")).unwrap();
        fs::write(dir.path().join("real/state/kept.sl2"), "").unwrap();
        symlink(
            dir.path().join("real/state/kept.sl2"),
            dir.path().join("game/save.sl2"),
        )
        .unwrap();

        // The state dir is opened through the link, like a home folder that's
        // a link to another place.
        let state_dir = dir.path().join("home/state");
        let paths = [
            state_dir.join("Elden Ring/saves/ER0000.sl2"),
            dir.path().join("game/missing/../../real/state/save.sl2"),
            dir.path().join("game/save.sl2"),
        ];

        for path in paths {
            let error = validate_save_file_path(&path, &state_dir).unwrap_err();

            assert!(
                matches!(
                    error,
                    Error::InvalidSaveFilePath {
                        reason: InvalidSaveFilePathReason::InsideStateDir,
                        ..
                    }
                ),
                "{}",
                path.display()
            );
        }
    }
}
