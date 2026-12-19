//! Changes to a library, reported to frontends that follow them.

use crate::{
    entry::{self, Entry},
    error::Problem,
    game::Profile,
    id::{EntryId, GameId, ProfileId, StoredEntryId},
    library::SaveLibrary,
    position::Parent,
    tree::{NodeId, Tree},
};
use serde_json::{Map, Value};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    iter,
    path::PathBuf,
};

/// A game as it was when a change happened.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct GameRef {
    pub id: GameId,
    pub name: OsString,
}

/// A profile as it was when a change happened.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProfileRef {
    pub id: ProfileId,
    /// The game the profile belongs to.
    pub game: GameId,
    pub name: OsString,
}

/// An entry as it was when a change happened.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct EntryRef {
    pub id: EntryId,
    pub name: OsString,
    /// The entry's path relative to its profile's folder, joined with `/`, or
    /// `None` if a name on the way isn't valid UTF-8. See
    /// [`Entries::relative_path`](crate::Entries::relative_path).
    pub relative_path: Option<String>,
    /// The id stored for the entry, if it had one. See
    /// [`Entry::stored_id`](crate::Entry::stored_id).
    pub stored_id: Option<StoredEntryId>,
}

/// A change to a library, collected while
/// [`track_changes`](SaveLibrary::track_changes) is on.
///
/// The library reports every change to what it holds, whatever caused it:
/// one of its operations, or reading again what another process changed.
/// Reading something for the first time reports nothing.
///
/// Each change carries the names and paths things had when it happened, so
/// a frontend can still name something renamed or removed since.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Change {
    /// A game was added. It isn't read yet, unless the library created it.
    GameAdded(GameRef),
    /// A game was removed, after its profiles.
    GameRemoved(GameRef),
    GameRenamed {
        game: GameRef,
        old_name: OsString,
    },
    /// The active game changed, or none is active anymore.
    ActiveGameChanged(Option<GameRef>),
    SaveFilePathChanged {
        game: GameRef,
        path: Option<PathBuf>,
    },

    /// A profile was added. It isn't read yet, unless the library created it.
    ProfileAdded(ProfileRef),
    /// A profile was removed, after its entries.
    ProfileRemoved(ProfileRef),
    ProfileRenamed {
        profile: ProfileRef,
        old_name: OsString,
    },
    /// The game's active profile changed, or none is active anymore.
    ActiveProfileChanged {
        game: GameRef,
        profile: Option<ProfileRef>,
    },

    /// An entry was added. It may already have metadata, which
    /// [`Entry::metadata`](crate::Entry::metadata) returns. Only later changes
    /// to it are reported, as [`MetadataChanged`](Self::MetadataChanged).
    EntryAdded(EntryRef),
    /// An entry was removed. A removed folder's entries are removed before
    /// it, deepest first.
    EntryRemoved(EntryRef),
    /// An entry was renamed. The paths of the entries inside it changed too,
    /// without a change of their own.
    EntryRenamed {
        entry: EntryRef,
        old_name: OsString,
    },
    /// An entry was moved into another folder. The paths of the entries
    /// inside it changed too, without a change of their own.
    EntryMoved(EntryRef),
    /// The id stored for an entry changed. It gets one when its profile's
    /// state is first written with it, and loses it only if the state file is
    /// edited by hand. `entry.stored_id` is the new id. An entry that already
    /// has an id when it's added only reports [`EntryAdded`](Self::EntryAdded).
    StoredIdChanged {
        entry: EntryRef,
        old: Option<StoredEntryId>,
    },
    /// The metadata of an entry changed, through
    /// [`SaveLibrary::update_metadata`] or in another library. `metadata` is
    /// the entry's metadata after the change.
    MetadataChanged {
        entry: EntryRef,
        metadata: Map<String, Value>,
    },
    /// The order of the entries that were already there changed.
    EntriesReordered {
        parent: Parent,
    },
    /// The profile's active save changed, or none is active anymore.
    ActiveSaveChanged {
        profile: ProfileRef,
        save: Option<EntryRef>,
    },
    /// The save was copied to its game's save file, after the save was made
    /// active, if it was. `origin` says which library loaded it.
    SaveLoaded {
        save: EntryRef,
        origin: LoadOrigin,
    },
    /// The save's contents were replaced with its game's save file by this
    /// library.
    SaveReplaced {
        save: EntryRef,
    },

    /// A problem was found, or a file's problem changed.
    ProblemFound(Problem),
    /// The problem with a file is gone.
    ProblemCleared {
        file: PathBuf,
    },
}

/// Which library loaded a save, for [`Change::SaveLoaded`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoadOrigin {
    /// This library loaded the save.
    Local,
    /// Another library loaded the save, in this process or another one. This
    /// library found out while catching up with the changes to the state
    /// directory; see [`SaveLibrary::catch_up`].
    Observed,
}

/// The changes collected for a frontend.
#[derive(Debug, Default)]
pub(crate) struct Changes {
    tracking: bool,
    queue: Vec<Change>,
}

impl Changes {
    pub fn is_tracking(&self) -> bool {
        self.tracking
    }

    /// Starts or stops collecting changes. Stopping drops the ones not
    /// drained.
    pub fn track(&mut self, track: bool) {
        self.tracking = track;

        if !track {
            self.queue = Vec::new();
        }
    }

    pub fn drain(&mut self) -> impl Iterator<Item = Change> + '_ {
        self.queue.drain(..)
    }

    /// Adds the changes from `before` to `after`.
    pub fn record(&mut self, before: &Snapshot, after: &Snapshot) {
        diff(before, after, &mut self.queue);
    }

    /// Adds `change`, if changes are tracked, for what leaves nothing in the
    /// library for [`record`](Self::record) to find, like a load.
    pub fn push(&mut self, change: Change) {
        if self.tracking {
            self.queue.push(change);
        }
    }
}

/// What a library holds at one point, to find what changed since.
pub(crate) struct Snapshot {
    games: Vec<GameSnapshot>,
    active_game: Option<GameId>,
    problems: Vec<Problem>,
}

struct GameSnapshot {
    game: GameRef,
    /// `None` if the game isn't read.
    contents: Option<GameContentsSnapshot>,
}

struct GameContentsSnapshot {
    save_file_path: Option<PathBuf>,
    active_profile: Option<ProfileId>,
    profiles: Vec<ProfileSnapshot>,
}

struct ProfileSnapshot {
    profile: ProfileRef,
    /// `None` if the profile isn't read.
    entries: Option<EntriesSnapshot>,
}

struct EntriesSnapshot {
    root: NodeId,
    /// Depth-first, so each entry comes after its parent and siblings come in
    /// their order.
    entries: Vec<EntrySnapshot>,
    active_save: Option<NodeId>,
}

struct EntrySnapshot {
    entry: EntryRef,
    node: NodeId,
    parent: NodeId,
    metadata: Map<String, Value>,
}

impl Snapshot {
    pub fn take(library: &SaveLibrary) -> Self {
        let games = (library.games())
            .map(|game| GameSnapshot {
                game: GameRef {
                    id: game.id(),
                    name: game.name().to_owned(),
                },
                contents: game.profiles().map(|profiles| GameContentsSnapshot {
                    save_file_path: game.save_file_path().map(ToOwned::to_owned),
                    active_profile: game.active_profile(),
                    profiles: profiles.map(ProfileSnapshot::take).collect(),
                }),
            })
            .collect();

        Self {
            games,
            active_game: library.active_game(),
            problems: library.problems().to_vec(),
        }
    }
}

impl ProfileSnapshot {
    fn take(profile: &Profile) -> Self {
        let entries = profile.contents().map(|contents| {
            let tree = &contents.entries;
            let root = tree.root().expect("a profile's tree has a root");

            EntriesSnapshot {
                root,
                entries: (tree.iter_ids().skip(1))
                    .map(|node| EntrySnapshot {
                        entry: entry_ref(tree, profile.id(), node),
                        node,
                        parent: tree[node].parent().expect("only the root has no parent"),
                        metadata: tree[node].metadata().clone(),
                    })
                    .collect(),
                active_save: contents.active_save,
            }
        });

        Self {
            profile: ProfileRef {
                id: profile.id(),
                game: profile.game(),
                name: profile.name().to_owned(),
            },
            entries,
        }
    }
}

pub(crate) fn entry_ref(tree: &Tree<Entry>, profile: ProfileId, node: NodeId) -> EntryRef {
    EntryRef {
        id: EntryId::new(profile, node),
        name: tree[node].name().to_owned(),
        relative_path: entry::relative_path(tree, node),
        stored_id: tree[node].stored_id(),
    }
}

/// Adds the changes from `before` to `after` to `changes`: removals first,
/// deepest first, then the rest, top down.
fn diff(before: &Snapshot, after: &Snapshot, changes: &mut Vec<Change>) {
    let old_games = (before.games.iter())
        .map(|game| (game.game.id, game))
        .collect::<HashMap<_, _>>();
    let new_games = (after.games.iter())
        .map(|game| game.game.id)
        .collect::<HashSet<_>>();

    for game in &before.games {
        if !new_games.contains(&game.game.id) {
            game_removed(game, changes);
        }
    }

    for game in &after.games {
        let Some(old) = old_games.get(&game.game.id) else {
            changes.push(Change::GameAdded(game.game.clone()));
            continue;
        };

        if old.game.name != game.game.name {
            changes.push(Change::GameRenamed {
                game: game.game.clone(),
                old_name: old.game.name.clone(),
            });
        }

        // A game read for the first time reports nothing.
        if let (Some(old), Some(new)) = (&old.contents, &game.contents) {
            game_diff(&game.game, old, new, changes);
        }
    }

    if before.active_game != after.active_game {
        let game = (after.active_game)
            .and_then(|id| after.games.iter().find(|game| game.game.id == id))
            .map(|game| game.game.clone());
        changes.push(Change::ActiveGameChanged(game));
    }

    for problem in &after.problems {
        let old = (before.problems.iter()).find(|old| old.file == problem.file);

        if !old.is_some_and(|old| old.kind.is_same(&problem.kind)) {
            changes.push(Change::ProblemFound(problem.clone()));
        }
    }

    for problem in &before.problems {
        if !after.problems.iter().any(|new| new.file == problem.file) {
            changes.push(Change::ProblemCleared {
                file: problem.file.clone(),
            });
        }
    }
}

fn game_removed(game: &GameSnapshot, changes: &mut Vec<Change>) {
    for profile in game.contents.iter().flat_map(|contents| &contents.profiles) {
        profile_removed(profile, changes);
    }

    changes.push(Change::GameRemoved(game.game.clone()));
}

fn profile_removed(profile: &ProfileSnapshot, changes: &mut Vec<Change>) {
    // Backwards, so each entry comes before its parent.
    for entry in profile
        .entries
        .iter()
        .flat_map(|entries| entries.entries.iter().rev())
    {
        changes.push(Change::EntryRemoved(entry.entry.clone()));
    }

    changes.push(Change::ProfileRemoved(profile.profile.clone()));
}

fn game_diff(
    game: &GameRef,
    before: &GameContentsSnapshot,
    after: &GameContentsSnapshot,
    changes: &mut Vec<Change>,
) {
    let old_profiles = (before.profiles.iter())
        .map(|profile| (profile.profile.id, profile))
        .collect::<HashMap<_, _>>();
    let new_profiles = (after.profiles.iter())
        .map(|profile| profile.profile.id)
        .collect::<HashSet<_>>();

    for profile in &before.profiles {
        if !new_profiles.contains(&profile.profile.id) {
            profile_removed(profile, changes);
        }
    }

    for profile in &after.profiles {
        let Some(old) = old_profiles.get(&profile.profile.id) else {
            changes.push(Change::ProfileAdded(profile.profile.clone()));
            continue;
        };

        if old.profile.name != profile.profile.name {
            changes.push(Change::ProfileRenamed {
                profile: profile.profile.clone(),
                old_name: old.profile.name.clone(),
            });
        }

        // A profile read for the first time reports nothing.
        if let (Some(old), Some(new)) = (&old.entries, &profile.entries) {
            entries_diff(&profile.profile, old, new, changes);
        }
    }

    if before.save_file_path != after.save_file_path {
        changes.push(Change::SaveFilePathChanged {
            game: game.clone(),
            path: after.save_file_path.clone(),
        });
    }

    if before.active_profile != after.active_profile {
        let profile = (after.active_profile)
            .and_then(|id| {
                after
                    .profiles
                    .iter()
                    .find(|profile| profile.profile.id == id)
            })
            .map(|profile| profile.profile.clone());
        changes.push(Change::ActiveProfileChanged {
            game: game.clone(),
            profile,
        });
    }
}

fn entries_diff(
    profile: &ProfileRef,
    before: &EntriesSnapshot,
    after: &EntriesSnapshot,
    changes: &mut Vec<Change>,
) {
    let old_entries = (before.entries.iter())
        .map(|entry| (entry.node, entry))
        .collect::<HashMap<_, _>>();
    let new_entries = (after.entries.iter())
        .map(|entry| (entry.node, entry))
        .collect::<HashMap<_, _>>();

    for entry in before.entries.iter().rev() {
        if !new_entries.contains_key(&entry.node) {
            changes.push(Change::EntryRemoved(entry.entry.clone()));
        }
    }

    for entry in &after.entries {
        let Some(old) = old_entries.get(&entry.node) else {
            changes.push(Change::EntryAdded(entry.entry.clone()));
            continue;
        };

        if old.entry.name != entry.entry.name {
            changes.push(Change::EntryRenamed {
                entry: entry.entry.clone(),
                old_name: old.entry.name.clone(),
            });
        }

        if old.parent != entry.parent {
            changes.push(Change::EntryMoved(entry.entry.clone()));
        }

        if old.entry.stored_id != entry.entry.stored_id {
            changes.push(Change::StoredIdChanged {
                entry: entry.entry.clone(),
                old: old.entry.stored_id,
            });
        }

        if old.metadata != entry.metadata {
            changes.push(Change::MetadataChanged {
                entry: entry.entry.clone(),
                metadata: entry.metadata.clone(),
            });
        }
    }

    // A folder's order changed if the entries it had before, and still has,
    // come in another order. Entries added, removed or moved have their own
    // changes.
    let old_order = kept_order(before, &new_entries);
    let new_order = kept_order(after, &old_entries);
    let parents = iter::once(after.root).chain(after.entries.iter().map(|entry| entry.node));

    for parent in parents {
        if new_order.get(&parent) != old_order.get(&parent) {
            changes.push(Change::EntriesReordered {
                parent: if parent == after.root {
                    Parent::Profile(profile.id)
                } else {
                    Parent::Folder(EntryId::new(profile.id, parent))
                },
            });
        }
    }

    if before.active_save != after.active_save {
        let save = (after.active_save)
            .and_then(|node| new_entries.get(&node))
            .map(|entry| entry.entry.clone());
        changes.push(Change::ActiveSaveChanged {
            profile: profile.clone(),
            save,
        });
    }
}

/// Returns, for each folder of `snapshot`, the order of its entries that are
/// in the same folder in `other`, so not added, removed or moved.
///
/// Called on the snapshot from before a change with the entries from after
/// it, and the other way around, this gives the same entries for each
/// folder. Their two orders differ only if the folder's entries were
/// reordered.
fn kept_order(
    snapshot: &EntriesSnapshot,
    other: &HashMap<NodeId, &EntrySnapshot>,
) -> HashMap<NodeId, Vec<NodeId>> {
    let mut order = HashMap::<_, Vec<_>>::new();

    for entry in &snapshot.entries {
        if other
            .get(&entry.node)
            .is_some_and(|other| other.parent == entry.parent)
        {
            order.entry(entry.parent).or_default().push(entry.node);
        }
    }

    order
}
