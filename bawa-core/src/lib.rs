pub use entries::{Entries, WalkItem};
pub use entry::Entry;
pub use error::{Error, IdKind, Problem, ProblemKind, Result};
pub use game::{Game, Profile};
pub use id::{EntryId, GameId, ProfileId};
pub use library::{SaveLibrary, default_state_dir};

mod entries;
mod entry;
mod error;
mod format;
mod fs;
mod game;
mod id;
mod library;
// The tree isn't part of the public API yet. It's public, but hidden, so
// its doctests keep running as examples.
#[doc(hidden)]
pub mod tree;
