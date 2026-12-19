//! The ids of games, profiles and entries, and the source of the values of
//! the in-process ones.

use crate::{
    error::{Error, InvalidStoredEntryIdSnafu},
    tree::NodeId,
};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    num::NonZeroU64,
    str::FromStr,
    sync::atomic::{AtomicU64, Ordering},
};
use uuid::Uuid;

/// Identifies a game of a library.
///
/// No two games get the same id in a process, even in different libraries.
/// A game keeps its id when it's renamed. An id of a game that's gone, or of
/// another library's game, never finds a game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GameId(NonZeroU64);

impl GameId {
    pub(crate) fn new() -> Self {
        Self(next())
    }
}

/// Identifies a profile of a library. Profile ids follow the same rules as
/// [`GameId`]s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProfileId {
    /// Profiles never move to another game, so a profile's id can hold its
    /// game's id, which finds the profile without searching every game.
    game: GameId,
    value: NonZeroU64,
}

impl ProfileId {
    pub(crate) fn new(game: GameId) -> Self {
        Self {
            game,
            value: next(),
        }
    }

    /// Returns the game the profile belongs to.
    pub(crate) fn game(self) -> GameId {
        self.game
    }
}

/// Identifies an entry of a profile: a save file or a folder. Entry ids
/// follow the same rules as [`GameId`]s, and an entry keeps its id when it's
/// moved inside its profile.
///
/// To identify an entry in another process, or after the library is closed,
/// use its [`StoredEntryId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EntryId {
    profile: ProfileId,
    node: NodeId,
}

impl EntryId {
    pub(crate) fn new(profile: ProfileId, node: NodeId) -> Self {
        Self { profile, node }
    }

    /// Returns the profile the entry belongs to.
    pub fn profile(self) -> ProfileId {
        self.profile
    }

    pub(crate) fn node(self) -> NodeId {
        self.node
    }
}

/// An entry's id as stored in its profile's state file. Unlike an
/// [`EntryId`], it lasts across processes and restarts, so it can be kept or
/// sent to another process, and the entry found again with
/// [`Entries::entry_by_stored_id`](crate::Entries::entry_by_stored_id).
///
/// An entry gets one the first time its profile's state is written with the
/// entry in it, so an entry another program added has none until then; see
/// [`Entry::stored_id`](crate::Entry::stored_id). An entry keeps its id when
/// a library renames or moves it inside its profile, and when another
/// program does while a library [watches](crate::SaveLibrary::watch) the
/// state directory. If nothing watches, the renamed or moved entry gets a
/// new id. A copy made by another program starts without one.
///
/// No two entries of a profile have the same id. A profile's or game's
/// folder copied by hand takes the ids along, though, so two profiles can
/// have entries with the same id.
///
/// [`Display`](fmt::Display) writes the id as a UUID with hyphens, like
/// `01939d5e-7c1a-7e2b-9f00-3b5c2d9e8a41`, and [`FromStr`] reads it back, as
/// well as the other usual forms of UUIDs, like without hyphens. Serde uses
/// that text in human-readable formats like JSON, and 16 bytes in others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StoredEntryId(Uuid);

impl StoredEntryId {
    pub(crate) fn new(id: Uuid) -> Self {
        Self(id)
    }
}

impl fmt::Display for StoredEntryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.hyphenated().fmt(f)
    }
}

impl FromStr for StoredEntryId {
    type Err = Error;

    /// Fails with [`Error::InvalidStoredEntryId`] if `text` isn't a UUID.
    fn from_str(text: &str) -> Result<Self, Error> {
        match Uuid::try_parse(text) {
            Ok(id) => Ok(Self(id)),
            Err(_) => InvalidStoredEntryIdSnafu { text }.fail(),
        }
    }
}

/// The next id to issue. Every kind of id takes its values from here, so no
/// value is ever issued twice in a process.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// Returns a value no earlier call in this process returned.
///
/// # Panics
///
/// If every value was issued. At a billion ids a second, that takes over
/// 500 years.
pub(crate) fn next() -> NonZeroU64 {
    next_from(&NEXT)
}

fn next_from(counter: &AtomicU64) -> NonZeroU64 {
    // The counter isn't changed when there's no next value, so it keeps
    // failing instead of wrapping around and issuing values again.
    let id = counter
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .expect("ran out of ids");

    NonZeroU64::new(id).expect("ids start at 1")
}

#[cfg(test)]
mod tests {
    use super::{StoredEntryId, next_from};
    use crate::Error;
    use serde_json::json;
    use std::{
        panic,
        sync::atomic::{AtomicU64, Ordering},
    };
    use uuid::Uuid;

    #[test]
    fn a_stored_entry_id_is_written_as_a_uuid_with_hyphens_and_read_back() {
        let id = StoredEntryId::new(Uuid::from_u128(0x01939d5e_7c1a_7e2b_9f00_3b5c2d9e8a41));
        let text = "01939d5e-7c1a-7e2b-9f00-3b5c2d9e8a41";

        assert_eq!(id.to_string(), text);
        assert_eq!(text.parse::<StoredEntryId>().unwrap(), id);
        assert_eq!(serde_json::to_value(id).unwrap(), json!(text));
        assert_eq!(
            serde_json::from_value::<StoredEntryId>(json!(text)).unwrap(),
            id
        );

        let result = "01939d5e".parse::<StoredEntryId>();
        assert!(
            matches!(&result, Err(Error::InvalidStoredEntryId { text }) if text == "01939d5e"),
            "{result:?}"
        );
    }

    #[test]
    fn running_out_of_ids_keeps_failing() {
        let counter = AtomicU64::new(u64::MAX - 1);

        assert_eq!(next_from(&counter).get(), u64::MAX - 1);

        for _ in 0..2 {
            assert!(panic::catch_unwind(|| next_from(&counter)).is_err());
            assert_eq!(counter.load(Ordering::Relaxed), u64::MAX);
        }
    }
}
