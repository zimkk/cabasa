//! Keeps processes from getting in each other's way. The system drops a lock when a process ends in any way.

use std::fs::{File, OpenOptions, TryLockError};

fn open(path: &str) -> Result<File, String> {
    let made = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path);
    made.map_err(|error| format!("can't lock {}: {}", path, error))
}

/// Fails if another process has it. If this gives a file, the lock lasts as long as that.
///
/// On Windows nobody else can read a locked file, so there the lock is on one beside it.
pub fn take(file: &File, path: &str) -> Result<Option<File>, String> {
    let beside = if cfg!(windows) { Some(open(&format!("{}.lock", path))?) } else { None };
    match beside.as_ref().unwrap_or(file).try_lock() {
        Ok(()) => Ok(beside),
        Err(TryLockError::WouldBlock) => Err(format!("another process is using {}", path)),
        Err(TryLockError::Error(error)) => Err(format!("can't lock {}: {}", path, error)),
    }
}

/// Waits until no other process has it, and keeps it until the file is dropped. The lock is on a file beside the
/// real one, which can then be replaced as a whole.
pub fn wait(path: &str) -> Result<File, String> {
    let path = format!("{}.lock", path);
    let file = open(&path)?;
    file.lock().map_err(|error| format!("can't lock {}: {}", path, error))?;
    Ok(file)
}
