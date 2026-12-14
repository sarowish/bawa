use crate::event::Event;
use bawa_core::{Error, Problem, ProblemKind};
use std::{iter::successors, ops::Deref, path::Path};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Info,
    Error,
    Warning,
}

pub struct Message {
    message: String,
    pub kind: Kind,
    /// See [`Message::generation`].
    generation: u64,
    token: CancellationToken,
    tx: UnboundedSender<Event>,
}

impl Message {
    pub fn new(tx: UnboundedSender<Event>) -> Self {
        Message {
            message: String::new(),
            kind: Kind::Info,
            generation: 0,
            token: CancellationToken::new(),
            tx,
        }
    }

    /// Returns a number that changes each time a message is set, so a caller
    /// can tell whether one was set since it last read the number. Clearing
    /// the message doesn't change it.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn set_info(&mut self, message: &str) {
        self.token.cancel();

        if !message.is_empty() {
            message.clone_into(&mut self.message);
            self.kind = Kind::Info;
            self.generation += 1;
            self.token = CancellationToken::new();
        }
    }

    pub fn set_message_with_timeout(&mut self, message: &str, duration: u64) {
        self.set_info(message);
        self.clear_timeout(duration);
    }

    pub fn set_error(&mut self, message: &str) {
        self.set_info(message);
        self.kind = Kind::Error;
        self.clear_timeout(10);
    }

    pub fn set_warning(&mut self, message: &str) {
        self.set_info(message);
        self.kind = Kind::Warning;
        self.clear_timeout(10);
    }

    /// Sets `message` as a message of the given kind, with the timeout that
    /// kind has.
    pub fn set(&mut self, kind: Kind, message: &str) {
        match kind {
            Kind::Info => self.set_message_with_timeout(message, 5),
            Kind::Error => self.set_error(message),
            Kind::Warning => self.set_warning(message),
        }
    }

    pub fn clear(&mut self) {
        self.message.clear();
        self.token.cancel();
    }

    fn clear_timeout(&mut self, duration: u64) {
        let token = self.token.clone();
        let tx = self.tx.clone();

        tokio::task::spawn(async move {
            tokio::select! {
            () = token.cancelled() => {},
            () = tokio::time::sleep(std::time::Duration::from_secs(duration)) => tx.send(Event::ClearMessage).unwrap() }
        });
    }
}

impl Deref for Message {
    type Target = String;

    fn deref(&self) -> &Self::Target {
        &self.message
    }
}

/// Describes `error` in one line: each error of its chain of sources,
/// joined with ": ", with paths inside the state directory `state_dir`
/// written relative to it. Of an error listing several failures, only the
/// first failure is described, followed by how many more there are.
pub fn describe(error: &Error, state_dir: &Path) -> String {
    let failed: Vec<&Error> = match error {
        Error::EntriesFailed { failed } => failed.iter().map(|(_, error)| error).collect(),
        Error::CatchUpFailed { failed } => failed.iter().collect(),
        _ => Vec::new(),
    };

    let text = match failed.as_slice() {
        [] => chain(error),
        [only] => chain(*only),
        [first, rest @ ..] => format!("{error}: {} (and {} more)", chain(*first), rest.len()),
    };

    relative_to(&text, state_dir)
}

/// Returns whether `error` is shown as a warning: nothing broke, but there's
/// something the user should know or do.
pub fn is_warning(error: &Error) -> bool {
    matches!(
        error,
        Error::NoSaveFilePath { .. } | Error::Busy | Error::LoadNotRecorded { .. }
    )
}

/// Describes `problem` in one line, with paths written as [`describe`]
/// writes them.
pub fn describe_problem(problem: &Problem, state_dir: &Path) -> String {
    let file = problem.file.display();

    let text = match &problem.kind {
        ProblemKind::Unreadable(error) => format!(
            "can't use {file}, so the order of its folder isn't saved: {}",
            chain(&**error)
        ),
        ProblemKind::NewerVersion { .. } => {
            format!("{file} is from a newer version of bawa, so it isn't changed")
        }
        ProblemKind::LockingUnavailable => {
            "the state directory can't be locked, so other programs may change it at the same time"
                .to_owned()
        }
        ProblemKind::MigrationSkipped => format!(
            "couldn't read the order bawa 0.1 saved for {}; its file was renamed to \
             .state.unreadable-v0",
            problem.file.parent().unwrap_or(&problem.file).display()
        ),
        _ => format!("{file}: {:?}", problem.kind),
    };

    relative_to(&text, state_dir)
}

/// Writes each error of the chain starting at `error`, joined with ": ".
fn chain(error: &(dyn std::error::Error + 'static)) -> String {
    successors(Some(error), |&error| error.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

/// Removes the state directory from the start of the paths in `text`, which
/// shows them as `Path::display` writes them.
pub fn relative_to(text: &str, state_dir: &Path) -> String {
    let prefix = state_dir.join("");
    text.replace(&*prefix.to_string_lossy(), "")
}

#[cfg(test)]
mod tests {
    use super::{describe, relative_to};
    use crate::testing::profile_with;
    use bawa_core::Error;
    use std::{io, path::Path};

    #[test]
    fn an_error_shows_its_cause_with_paths_relative_to_the_state_dir() {
        let state_dir = Path::new("/state/bawa");
        let error = Error::Rename {
            from: state_dir.join("g/p/a.sl2"),
            to: state_dir.join("g/p/b.sl2"),
            source: io::Error::from(io::ErrorKind::PermissionDenied),
        };

        assert_eq!(
            describe(&error, state_dir),
            "couldn't rename g/p/a.sl2 to g/p/b.sl2: permission denied"
        );
    }

    #[test]
    fn a_single_failure_of_several_entries_is_shown_by_itself() {
        let (dir, library, profile) = profile_with(&["a.sl2"]);
        let entry = library.entries(profile).unwrap().entry_by_path("a.sl2");
        let error = Error::EntriesFailed {
            failed: vec![(
                entry.unwrap(),
                Error::NotASave {
                    path: dir.path().join("g/p/a.sl2"),
                },
            )],
        };

        assert_eq!(describe(&error, dir.path()), "g/p/a.sl2 isn't a save");
    }

    #[test]
    fn a_path_next_to_the_state_dir_stays_whole() {
        assert_eq!(
            relative_to("/s/bawa-saves/ER0000.sl2", Path::new("/s/bawa")),
            "/s/bawa-saves/ER0000.sl2"
        );
    }
}
