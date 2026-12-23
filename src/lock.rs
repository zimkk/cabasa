//! Keeps two processes from going on with one run. The system drops the lock when a process ends in any way.

use std::fs::{File, TryLockError};

pub fn take(file: &File, path: &str) -> Result<(), String> {
    match file.try_lock() {
        Ok(()) => Ok(()),
        Err(TryLockError::WouldBlock) => Err(format!("another process is using {}", path)),
        Err(TryLockError::Error(error)) => Err(format!("can't lock {}: {}", path, error)),
    }
}
