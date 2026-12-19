//! Helpers for the folders and files of a state directory.

use crate::error::{ReadFolderSnafu, Result};
use snafu::ResultExt;
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    iter,
    path::{Component, Path, PathBuf},
};
use tempfile::NamedTempFile;

/// A file or folder found in a folder.
pub(crate) struct FolderItem {
    pub name: OsString,
    pub is_folder: bool,
}

/// Lists the files and folders in the folder at `path`. Leaves out hidden
/// ones (see [`is_hidden`]) and ones whose type can't be found, which happens
/// when they're removed while the folder is read.
///
/// The order is whatever the system lists them in, which can change between
/// reads, so callers that show or store the items sort them with
/// [`sort_by_name`].
///
/// A symbolic link counts as a folder if it points to one.
pub(crate) fn read_folder(path: &Path) -> Result<Vec<FolderItem>> {
    let mut items = Vec::new();

    for dir_entry in fs::read_dir(path).context(ReadFolderSnafu { path })? {
        let dir_entry = dir_entry.context(ReadFolderSnafu { path })?;
        let name = dir_entry.file_name();

        if is_hidden(&name) {
            continue;
        }

        let Ok(file_type) = dir_entry.file_type() else {
            continue;
        };

        let is_folder = file_type.is_dir() || (file_type.is_symlink() && dir_entry.path().is_dir());

        items.push(FolderItem { name, is_folder });
    }

    Ok(items)
}

/// Returns `true` for names starting with a dot. They're left out at every
/// level of the state directory: they belong to bawa (state files, temporary
/// files) or to the system.
pub(crate) fn is_hidden(name: &OsStr) -> bool {
    name.as_encoded_bytes().first() == Some(&b'.')
}

/// Sorts `items` by name, ignoring case. Names that differ only in case are
/// ordered by their exact bytes, so the order never depends on the order the
/// system listed them in.
pub(crate) fn sort_by_name<T>(items: &mut [T], name: impl Fn(&T) -> &OsStr) {
    items.sort_by_cached_key(|item| {
        let name = name(item);
        (name.to_string_lossy().to_lowercase(), name.to_owned())
    });
}

/// Writes `bytes` to the file at `path`, replacing it if it exists, so that
/// the file holds either its old contents or `bytes`, even after a crash.
///
/// The bytes go to a temporary file in the same folder first, hidden by its
/// leading dot, which is then renamed over `path`.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut temp = temp_file_in(parent(path))?;
    temp.write_all(bytes)?;
    // Without this, the rename could reach the disk before the contents.
    temp.as_file().sync_all()?;

    persist(temp, path)
}

/// Writes `bytes` to the file at `path`, replacing it as a whole if it
/// exists, like [`write_atomic`], but without waiting for the disk. After a
/// crash, the file may hold its old contents, `bytes`, or nothing, so it's
/// only for files that can be lost.
pub(crate) fn write_unsynced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut temp = temp_file_in(parent(path))?;
    temp.write_all(bytes)?;
    temp.persist(path).map_err(|error| error.error)?;

    Ok(())
}

/// Copies the file at `from` to a new temporary file in `folder`, hidden by
/// its leading dot, and waits for the copy to reach the disk. Moving it into
/// place then gives a whole copy, or none, even after a crash.
pub(crate) fn stage_copy(from: &Path, folder: &Path) -> io::Result<NamedTempFile> {
    let mut source = fs::File::open(from)?;
    let mut temp = temp_file_in(folder)?;
    io::copy(&mut source, temp.as_file_mut())?;
    temp.as_file().sync_all()?;

    Ok(temp)
}

/// Moves `temp` to `path`, replacing what's there, and waits for the move
/// to reach the disk. `temp` must be in the same folder as `path`.
pub(crate) fn persist(temp: NamedTempFile, path: &Path) -> io::Result<()> {
    temp.persist(path).map_err(|error| error.error)?;
    sync_folder(parent(path))
}

/// Moves `temp` into `folder`, which holds it, under the first of `names`
/// that's free, and waits for the move to reach the disk. Returns the name
/// used.
///
/// Nothing is replaced, even if another process creates a file under one of
/// the names meanwhile: the next name is tried instead. Fails with
/// [`io::ErrorKind::AlreadyExists`] if every name is taken. If the move can't
/// be made to reach the disk, the moved file is removed again, if it can be,
/// so a failure leaves nothing behind.
pub(crate) fn persist_under_free_name(
    mut temp: NamedTempFile,
    folder: &Path,
    names: impl IntoIterator<Item = String>,
) -> io::Result<String> {
    for name in names {
        match temp.persist_noclobber(folder.join(&name)) {
            Ok(_) => {
                if let Err(error) = sync_folder(folder) {
                    let _ = fs::remove_file(folder.join(&name));
                    return Err(error);
                }
                return Ok(name);
            }
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => temp = error.file,
            Err(error) => return Err(error.error),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "every name is taken",
    ))
}

/// Returns the names a file named `name` can take, so it doesn't replace
/// another: `name` itself, then `name (2)`, `name (3)`, and so on, with the
/// number before the last extension, like `ER0000 (2).sl2`.
pub(crate) fn numbered_names(name: &str) -> impl Iterator<Item = String> + '_ {
    let numbered = (2..).map(move |n: u64| match name.rsplit_once('.') {
        Some((stem, extension)) => format!("{stem} ({n}).{extension}"),
        None => format!("{name} ({n})"),
    });

    iter::once(name.to_owned()).chain(numbered)
}

/// Returns a new temporary file in `folder`, hidden by its leading dot.
fn temp_file_in(folder: &Path) -> io::Result<NamedTempFile> {
    tempfile::Builder::new().prefix(".tmp").tempfile_in(folder)
}

fn parent(path: &Path) -> &Path {
    path.parent().expect("a file path has a parent")
}

/// Waits for the changes to the names in `folder` to reach the disk. On
/// Unix, a rename is only on the disk once its folder is; elsewhere, it is
/// with the file.
fn sync_folder(folder: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(folder)?.sync_all()?;

    #[cfg(not(unix))]
    let _ = folder;

    Ok(())
}

/// Renames the file or folder at `from` to `to`, failing with
/// [`io::ErrorKind::AlreadyExists`] instead of replacing something at `to`.
///
/// A rename that only changes the case of the name works on systems that
/// ignore case, where `to` is `from` itself.
pub(crate) fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    if same_file::is_same_file(from, to).unwrap_or(false) {
        return fs::rename(from, to);
    }

    rename_exclusive(from, to)
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::{
        fs::{CWD, RenameFlags, renameat_with},
        io::Errno,
    };

    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        // The system or the file system doesn't support the flag.
        Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => check_then_rename(from, to),
        Err(error) => Err(error.into()),
    }
}

#[cfg(windows)]
fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::{iter, os::windows::ffi::OsStrExt};
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    let wide = |path: &Path| {
        (path.as_os_str().encode_wide())
            .chain(iter::once(0))
            .collect::<Vec<_>>()
    };
    let (from, to) = (wide(from), wide(to));

    // Without `MOVEFILE_REPLACE_EXISTING`, it fails if `to` exists.
    // SAFETY: both paths are NUL-terminated and outlive the call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(())
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    windows
)))]
fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    check_then_rename(from, to)
}

/// Renames `from` to `to` if nothing is at `to`. Something created at `to`
/// between the check and the rename is replaced, so this is only for systems
/// that can't rename without replacing.
#[cfg(not(windows))]
fn check_then_rename(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(to).is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }

    fs::rename(from, to)
}

/// Returns the path that `path` leads to, without symbolic links, `.` or
/// `..`, as far as it exists. The part that doesn't exist yet is added as if
/// it were made of plain folders.
pub(crate) fn real_path(path: &Path) -> PathBuf {
    for ancestor in path.ancestors() {
        let Ok(mut real) = fs::canonicalize(ancestor) else {
            continue;
        };

        let rest = path
            .strip_prefix(ancestor)
            .expect("a path starts with its ancestors");
        for component in rest.components() {
            match component {
                Component::ParentDir => {
                    real.pop();
                }
                Component::Normal(name) => real.push(name),
                // Only a path's start can be a root or a prefix, and `.` does
                // nothing.
                _ => {}
            }
        }

        return real;
    }

    // Not even the root exists, which happens for a relative path whose
    // first folder doesn't exist.
    path.to_owned()
}

#[cfg(test)]
mod tests {
    use super::{numbered_names, rename_no_replace, sort_by_name};
    use std::{ffi::OsStr, fs, io};
    use tempfile::TempDir;

    #[test]
    fn sorting_ignores_case_and_breaks_ties_by_exact_name() {
        let mut names = ["b", "a", "B", "c", "A"].map(OsStr::new);
        sort_by_name(&mut names, |name| name);

        assert_eq!(names, ["A", "a", "B", "b", "c"].map(OsStr::new));
    }

    #[test]
    fn numbers_go_before_the_last_extension() {
        let first_three = |name| numbered_names(name).take(3).collect::<Vec<_>>();

        assert_eq!(
            first_three("ER0000.sl2"),
            ["ER0000.sl2", "ER0000 (2).sl2", "ER0000 (3).sl2"]
        );
        assert_eq!(first_three("SAVE"), ["SAVE", "SAVE (2)", "SAVE (3)"]);
        assert_eq!(
            first_three("a.tar.gz"),
            ["a.tar.gz", "a.tar (2).gz", "a.tar (3).gz"]
        );
    }

    #[test]
    fn renaming_onto_an_existing_name_fails_and_keeps_both() {
        let dir = TempDir::new().unwrap();
        let path = |name| dir.path().join(name);

        fs::write(path("a"), "a").unwrap();
        fs::write(path("b"), "b").unwrap();
        let error = rename_no_replace(&path("a"), &path("b")).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(path("a")).unwrap(), "a");
        assert_eq!(fs::read_to_string(path("b")).unwrap(), "b");

        // A plain rename would replace an empty folder.
        fs::create_dir(path("c")).unwrap();
        fs::write(path("c/save"), "").unwrap();
        fs::create_dir(path("d")).unwrap();
        let error = rename_no_replace(&path("c"), &path("d")).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert!(path("c/save").exists());
    }

    #[test]
    fn a_rename_can_change_only_the_case_of_a_name() {
        let dir = TempDir::new().unwrap();
        let path = |name| dir.path().join(name);
        fs::write(path("save"), "").unwrap();

        // Only systems that ignore case find `SAVE` as `save` itself.
        if !path("SAVE").exists() {
            return;
        }

        rename_no_replace(&path("save"), &path("SAVE")).unwrap();

        let names = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        assert_eq!(names, ["SAVE"]);
    }
}
