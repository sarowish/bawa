use crate::id::EntryId;
use snafu::Snafu;
use std::{ffi::OsString, fmt, io, path::PathBuf, sync::Arc};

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

    /// Parsing a [`StoredEntryId`](crate::StoredEntryId) from text that isn't
    /// one.
    #[snafu(display("{text} isn't a stored entry id"))]
    InvalidStoredEntryId { text: String },

    /// Finding a preset's save files: the system doesn't say where one of
    /// the user's folders is.
    #[snafu(display("couldn't find the user's {folder} folder"))]
    FindUserFolder { folder: &'static str },

    /// The operation needs the profile's entries, which haven't been read.
    #[snafu(display("the entries of the profile {} haven't been read", profile.display()))]
    NotRead { profile: OsString },

    /// Opening or locking the state directory's lock file, which keeps
    /// processes from changing the state directory at the same time.
    #[snafu(display("couldn't lock the state directory with {}", path.display()))]
    Lock { path: PathBuf, source: io::Error },

    /// Another process kept the state directory locked for too long.
    #[snafu(display("another process is changing the state directory"))]
    Busy,

    #[snafu(display("couldn't write the state file {}", path.display()))]
    WriteStateFile { path: PathBuf, source: io::Error },

    /// The state file would nest more deeply than JSON readers accept, most
    /// likely because of the metadata or unknown fields of an entry in a
    /// deeply nested folder. The state file was left as it was.
    #[snafu(display("the state file {} would nest too deeply to be read", path.display()))]
    StateTooDeep { path: PathBuf },

    /// The operation would write a state file with a problem, listed by
    /// [`SaveLibrary::problems`](crate::SaveLibrary::problems). Nothing was
    /// changed.
    #[snafu(display("the state file {} has a problem, so it isn't changed", file.display()))]
    StateNotWritable { file: PathBuf },

    #[snafu(display("{} already exists", path.display()))]
    NameTaken { path: PathBuf },

    /// Only names that are valid UTF-8 can be stored in a state file: as the
    /// active game, profile or save, or on the path of an entry whose metadata
    /// is set.
    #[snafu(display("{} isn't valid UTF-8, so it can't be stored", name.display()))]
    NotUtf8 { name: OsString },

    /// A profile's state file only lists entries down to 32 folders deep, so
    /// nothing can be stored for the entries in a folder that's 32 folders
    /// deep.
    #[snafu(display(
        "nothing can be stored for entries in {}, since it's 32 folders deep",
        folder.display()
    ))]
    TooDeepToList { folder: PathBuf },

    #[snafu(display("couldn't create the folder {}", path.display()))]
    CreateFolder { path: PathBuf, source: io::Error },

    #[snafu(display("couldn't rename {} to {}", from.display(), to.display()))]
    Rename {
        from: PathBuf,
        to: PathBuf,
        source: io::Error,
    },

    #[snafu(display("couldn't remove {}", path.display()))]
    Remove { path: PathBuf, source: io::Error },

    /// The entry was given as a folder to put entries in, but it's a save.
    #[snafu(display("{} isn't a folder", path.display()))]
    NotAFolder { path: PathBuf },

    /// The entry was given as a save, but it's a folder.
    #[snafu(display("{} isn't a save", path.display()))]
    NotASave { path: PathBuf },

    /// The folder was to be moved into itself, or into a folder inside it.
    #[snafu(display("{} can't be moved into itself", path.display()))]
    MoveIntoItself { path: PathBuf },

    /// The entry is in another profile than where it was to be moved.
    #[snafu(display("moving entries between profiles isn't supported yet"))]
    OtherProfile,

    /// Some of the entries an operation was given failed, each for its own
    /// reason; the others were changed.
    #[snafu(display(
        "couldn't change {} {}",
        failed.len(),
        if failed.len() == 1 { "entry" } else { "entries" },
    ))]
    EntriesFailed { failed: Vec<(EntryId, Error)> },

    /// The operation needs the game's save file, but no path is set for it.
    #[snafu(display("no save file path is set for the game {}", game.display()))]
    NoSaveFilePath { game: OsString },

    /// Copying a save into the state directory, or over a save in it. The
    /// save that was there, if any, is unchanged.
    #[snafu(display("couldn't copy {} to {}", from.display(), to.display()))]
    Copy {
        from: PathBuf,
        to: PathBuf,
        source: io::Error,
    },

    /// Copying a save to the game's save file at `path`, which may be left
    /// incomplete. Loading again fixes it.
    #[snafu(display(
        "couldn't write the game's save file {}, which may be incomplete; loading again fixes it",
        path.display()
    ))]
    Load { path: PathBuf, source: io::Error },

    /// The save was loaded, but couldn't be made active, for the reason in
    /// `source`.
    #[snafu(display("the save was loaded, but couldn't be made active"))]
    LoadNotRecorded {
        #[snafu(source(from(Error, Box::new)))]
        source: Box<Error>,
    },

    /// Watching the state directory for changes, or a problem the watch ran
    /// into later. The system's limit on watched folders shows as a `source`
    /// of kind [`QuotaExceeded`](io::ErrorKind::QuotaExceeded).
    #[snafu(display("couldn't watch {}", path.display()))]
    Watch { path: PathBuf, source: io::Error },

    /// Catching up with the changes made to the state directory failed for
    /// each error in `failed`. The other changes were caught up with. See
    /// [`SaveLibrary::catch_up`](crate::SaveLibrary::catch_up).
    #[snafu(display(
        "{} {} while catching up with changes to the state directory",
        failed.len(),
        if failed.len() == 1 { "error" } else { "errors" },
    ))]
    CatchUpFailed { failed: Vec<Error> },

    /// Opening a state directory written by bawa 0.1, which is converted to
    /// the current format, failed for the reason in `source`. The conversion
    /// continues where it stopped the next time the directory is opened.
    #[snafu(display("couldn't convert the state directory from bawa 0.1's format"))]
    Migrate {
        #[snafu(source(from(Error, Box::new)))]
        source: Box<Error>,
    },

    #[snafu(display("{name:?} can't be used as a name: {reason}"))]
    InvalidName {
        name: String,
        reason: InvalidNameReason,
    },

    #[snafu(display("{} can't be used as a save file path: {reason}", path.display()))]
    InvalidSaveFilePath {
        path: PathBuf,
        reason: InvalidSaveFilePathReason,
    },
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

/// Why a name can't be used for a game, a profile or an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum InvalidNameReason {
    Empty,
    /// The name contains `/`, or on Windows `\` or `:`, which Windows reads
    /// as a drive or as a stream of a file.
    Separator,
    /// Names starting with a dot are hidden: they belong to bawa or to the
    /// system.
    StartsWithDot,
    ControlCharacter,
    /// On Windows only, which drops a trailing dot or space from a name
    /// without saying so.
    EndsWithDotOrSpace,
    /// On Windows only: a name like `CON` or `NUL.txt` refers to a device.
    Reserved,
}

impl fmt::Display for InvalidNameReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "names can't be empty",
            Self::Separator if cfg!(windows) => r"names can't contain /, \ or :",
            Self::Separator => "names can't contain /",
            Self::StartsWithDot => "names can't start with a dot",
            Self::ControlCharacter => "names can't contain control characters",
            Self::EndsWithDotOrSpace => "names can't end with a dot or a space",
            Self::Reserved => "the name is reserved by Windows",
        })
    }
}

/// Why a path can't be used as a game's save file path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum InvalidSaveFilePathReason {
    /// The path isn't absolute, so it would depend on the working directory.
    Relative,
    /// The path isn't valid UTF-8, which state files can't store.
    NotUtf8,
    /// The path ends in a root, a prefix or `..`.
    NoFileName,
    /// Loading a save would write into the state directory.
    InsideStateDir,
    Folder,
}

impl fmt::Display for InvalidSaveFilePathReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Relative => "the path must be absolute",
            Self::NotUtf8 => "the path must be valid UTF-8",
            Self::NoFileName => "the path must end in a file name",
            Self::InsideStateDir => "the path can't be inside the state directory",
            Self::Folder => "the path is a folder, not a file",
        })
    }
}

/// Something that keeps the library from working as usual, without keeping
/// it from working. Most often, a state file the library can't use as it is,
/// and never writes while the problem lasts.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Problem {
    /// The state file, the lock file for
    /// [`LockingUnavailable`](ProblemKind::LockingUnavailable), or the
    /// renamed file for [`MigrationSkipped`](ProblemKind::MigrationSkipped).
    pub file: PathBuf,
    pub kind: ProblemKind,
}

#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum ProblemKind {
    /// The file couldn't be read or parsed. The folder it belongs to is
    /// shown in the order found on disk.
    Unreadable(Arc<Error>),
    /// The file was written by a version of bawa with a newer, incompatible
    /// format. Whatever this version understands of it is still used.
    NewerVersion { major: u32 },
    /// The system can't lock the lock file, so the library changes the state
    /// directory without keeping other processes from changing it at the same
    /// time.
    LockingUnavailable,
    /// A `.state` file written by bawa 0.1 couldn't be read while the state
    /// directory was converted to the current format. It was renamed to
    /// `.state.unreadable-v0`, the problem's file, and its folder started
    /// over: entries in the order found on disk, nothing active. Listed until
    /// the library is dropped.
    MigrationSkipped,
}

impl ProblemKind {
    /// Returns `true` if both are the same kind of problem. Two unreadable
    /// files are, whatever their errors.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::NewerVersion { major: a }, Self::NewerVersion { major: b }) => a == b,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}
