use snafu::Snafu;
use std::{ffi::OsString, fmt, io, path::PathBuf};

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// An error from an operation of this crate.
///
/// Each variant is named after what was being done when it happened and
/// carries the path it was done to, if any.
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(crate)))]
#[non_exhaustive]
pub enum Error {
    #[snafu(display("couldn't create the state directory {}", path.display()))]
    CreateStateDir { path: PathBuf, source: io::Error },

    /// Listing a folder: the state directory, a game's folder, a folder
    /// inside a profile, or the folder a game keeps its saves in.
    #[snafu(display("couldn't read the folder {}", path.display()))]
    ReadFolder { path: PathBuf, source: io::Error },

    #[snafu(display("couldn't read the state file {}", path.display()))]
    ReadStateFile { path: PathBuf, source: io::Error },

    /// The state file isn't valid JSON, or doesn't have the structure its
    /// version describes.
    #[snafu(display("couldn't parse the state file {}", path.display()))]
    ParseStateFile {
        path: PathBuf,
        source: serde_json::Error,
    },

    /// The id belongs to something that was removed, or to another library.
    #[snafu(display("the {kind} no longer exists"))]
    StaleId { kind: IdKind },

    /// Finding a preset's save files: the system doesn't say where one of
    /// the user's folders is.
    #[snafu(display("couldn't find the user's {folder} folder"))]
    FindUserFolder { folder: &'static str },

    /// The operation needs the profile's entries, which haven't been read.
    #[snafu(display("the entries of the profile {} haven't been read", profile.display()))]
    NotRead { profile: OsString },
}

/// The kind of thing an id identifies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdKind {
    Game,
    Profile,
    Entry,
}

impl fmt::Display for IdKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Game => "game",
            Self::Profile => "profile",
            Self::Entry => "entry",
        })
    }
}

/// A state file the library can't use as it is. The library never writes
/// the file while the problem lasts.
#[derive(Debug)]
#[non_exhaustive]
pub struct Problem {
    pub file: PathBuf,
    pub kind: ProblemKind,
}

#[derive(Debug)]
#[non_exhaustive]
pub enum ProblemKind {
    /// The file couldn't be read or parsed. The folder it belongs to is
    /// shown in the order found on disk.
    Unreadable(Error),
    /// The file was written by a version of bawa with a newer, incompatible
    /// format. Whatever this version understands of it is still used.
    NewerVersion { major: u32 },
}
