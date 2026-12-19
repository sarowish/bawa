pub use change::{Change, EntryRef, GameRef, LoadOrigin, ProfileRef};
pub use entries::{Entries, WalkItem};
pub use entry::Entry;
pub use error::{
    Error, IdKind, InvalidNameReason, InvalidSaveFilePathReason, Problem, ProblemKind, Result,
};
pub use game::{Game, Profile};
pub use id::{EntryId, GameId, ProfileId, StoredEntryId};
pub use import::ImportOptions;
pub use library::{SaveLibrary, default_state_dir};
pub use position::{Parent, Position};
pub use preset::{Preset, presets};
pub use validate::validate_name;

mod change;
mod entries;
mod entry;
mod error;
mod format;
mod fs;
mod game;
mod id;
mod import;
mod library;
mod lock;
mod migrate_v0;
mod patch;
mod position;
mod preset;
// The tree isn't part of the public API yet. It's public, but hidden, so
// its doctests keep running as examples.
#[doc(hidden)]
pub mod tree;
mod validate;
mod watch;
