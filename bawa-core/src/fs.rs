//! Helpers for the folders and files of a state directory.

use crate::error::{ReadFolderSnafu, Result};
use snafu::ResultExt;
use std::{
    ffi::{OsStr, OsString},
    fs,
    path::Path,
};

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

#[cfg(test)]
mod tests {
    use super::sort_by_name;
    use std::ffi::OsStr;

    #[test]
    fn sorting_ignores_case_and_breaks_ties_by_exact_name() {
        let mut names = ["b", "a", "B", "c", "A"].map(OsStr::new);
        sort_by_name(&mut names, |name| name);

        assert_eq!(names, ["A", "a", "B", "b", "c"].map(OsStr::new));
    }
}
