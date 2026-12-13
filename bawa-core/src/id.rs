//! In-process ids and the source of their values.

use crate::tree::NodeId;
use std::{
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering},
};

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
    use super::next_from;
    use std::{
        panic,
        sync::atomic::{AtomicU64, Ordering},
    };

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
