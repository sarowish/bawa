//! The lock that keeps processes from changing a state directory at the
//! same time.

use crate::error::{BusySnafu, LockSnafu, Result};
use snafu::ResultExt;
use std::{
    fs::{File, OpenOptions, TryLockError},
    io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

/// The name of the lock file in the state directory.
const LOCK_FILE: &str = ".lock";

/// How long to wait for another process to release the lock.
const TIMEOUT: Duration = Duration::from_secs(3);

/// The state directory's lock file, kept open for the library's lifetime.
///
/// A change takes the lock exclusively, and a read takes it shared, so a
/// read never sees a change half done. The lock is taken once per public
/// method of the library, never while it's held already, since locking the
/// same file twice from one process is unspecified, and never while calling
/// code the library doesn't own.
///
/// The file is never deleted: a process that deleted it after use would let
/// the next two processes lock two different files of the same name.
#[derive(Debug)]
pub(crate) struct LockFile {
    file: File,
    path: PathBuf,
    timeout: Duration,
}

/// A held lock, released when dropped.
#[must_use]
pub(crate) struct Guard<'a> {
    /// `None` if the system can't lock files, so nothing is locked.
    file: Option<&'a File>,
}

impl LockFile {
    /// Opens the lock file of the state directory at `state_dir`, creating
    /// it if it doesn't exist.
    pub fn open(state_dir: &Path) -> Result<Self> {
        let path = state_dir.join(LOCK_FILE);

        // Some systems only lock files open for writing.
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .context(LockSnafu { path: &path })?;

        Ok(Self {
            file,
            path,
            timeout: TIMEOUT,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Takes the lock for changing the state directory.
    pub fn lock(&self) -> Result<Guard<'_>> {
        self.acquire(File::try_lock)
    }

    /// Takes the lock for reading the state directory, which other processes
    /// can take for reading too.
    pub fn lock_shared(&self) -> Result<Guard<'_>> {
        self.acquire(File::try_lock_shared)
    }

    /// Tries to take the lock with `try_lock`, waiting longer between tries,
    /// until the timeout. Returns [`Error::Busy`](crate::Error::Busy) after
    /// it.
    fn acquire(&self, try_lock: fn(&File) -> Result<(), TryLockError>) -> Result<Guard<'_>> {
        let start = Instant::now();
        let mut wait = Duration::from_millis(5);

        loop {
            match try_lock(&self.file) {
                Ok(()) => {
                    return Ok(Guard {
                        file: Some(&self.file),
                    });
                }
                Err(TryLockError::Error(error)) if error.kind() == io::ErrorKind::Unsupported => {
                    return Ok(Guard { file: None });
                }
                Err(TryLockError::Error(error)) => {
                    return Err(error).context(LockSnafu { path: &self.path });
                }
                Err(TryLockError::WouldBlock) => {}
            }

            let Some(left) = self.timeout.checked_sub(start.elapsed()) else {
                return BusySnafu.fail();
            };

            thread::sleep(wait.min(left));
            wait = (wait * 2).min(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
impl LockFile {
    /// Waits only `timeout` for other processes, so tests of
    /// [`Error::Busy`](crate::Error::Busy) are quick.
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }
}

impl Guard<'_> {
    /// Returns `false` if the system can't lock files, so nothing is locked.
    pub fn is_locked(&self) -> bool {
        self.file.is_some()
    }
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        // Closing the file would release the lock too, but the file stays
        // open for the next one. Failing to unlock would mean the lock is
        // gone already.
        if let Some(file) = self.file {
            let _ = file.unlock();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LockFile;
    use crate::error::Error;
    use std::time::Duration;
    use tempfile::TempDir;

    #[test]
    fn a_lock_held_elsewhere_makes_taking_it_fail_as_busy() {
        let dir = TempDir::new().unwrap();
        let holder = LockFile::open(dir.path()).unwrap();
        let reader = LockFile::open(dir.path()).unwrap();
        let mut waiter = LockFile::open(dir.path()).unwrap();
        waiter.timeout = Duration::from_millis(50);

        let guard = holder.lock().unwrap();
        // Locking support depends on the file system the test runs on.
        if !guard.is_locked() {
            return;
        }

        assert!(matches!(waiter.lock(), Err(Error::Busy)));
        assert!(matches!(waiter.lock_shared(), Err(Error::Busy)));
        drop(guard);

        // Readers share the lock, and keep changes out.
        let _shared = holder.lock_shared().unwrap();
        let _also_shared = reader.lock_shared().unwrap();
        assert!(matches!(waiter.lock(), Err(Error::Busy)));
    }
}
