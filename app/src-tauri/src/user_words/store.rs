//! Reading and rewriting words.txt for the settings window. The text edits
//! are `edit`; this is the file side.
//!
//! - Every add and remove reads the file from disk again, changes it and
//!   writes it back (temp file in the same folder, mode `0600`, fsync,
//!   rename). The window's copy is never written.
//! - If the file changed between that read and the rename (a hand edit), the
//!   temp file is dropped and nothing is written ([`EditError::Changed`]).
//!   Just before the rename the file is read again and both its [`Stamp`]
//!   and its bytes must match: a stamp alone can miss a same-size edit made
//!   within one tick of the clock its times come from (Windows: NTFS change
//!   and write times).
//! - A symlink is read (like the reader) but never rewritten; anything else
//!   that is not a regular file is neither read nor written.
//! - A missing file is created from the reader's header on add.
//! - The worker picks a change up through its usual [`Stamp`] check: the
//!   rename gives the file a new inode.
//!
//! Log lines carry the operation, counts and kinds, never words or lines.

use std::fs::OpenOptions;
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use nogoji_model::romaji_full::user_words::{UserWords, MAX_FILE_BYTES};

use super::edit::{self, EditError, WordList};
use super::{look_failure, max_file_len, FailureKind, Stamp};
use crate::fsutil::{self, WriteError};
use crate::platform::os::fs as os_fs;
use crate::platform::OpenFlags;

/// One add or remove at a time (read, change and write as one step).
static EDIT_LOCK: Mutex<()> = Mutex::new(());

const TOO_LARGE: EditError = EditError::TooLarge {
    max_bytes: MAX_FILE_BYTES,
};

/// What is at the path itself (symlinks not followed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Missing,
    File,
    Symlink,
    NotFile,
}

fn target(path: &Path) -> Result<Target, EditError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Ok(Target::Symlink),
        Ok(metadata) if metadata.is_file() => Ok(Target::File),
        Ok(_) => Ok(Target::NotFile),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Target::Missing),
        Err(_) => Err(EditError::Read),
    }
}

/// The file's bytes and the opened file's stamp, or `None` if it is missing.
/// `follow` lets the open follow a symlink (only for listing).
fn read_current(path: &Path, follow: bool) -> Result<Option<(Vec<u8>, Stamp)>, EditError> {
    // O_NONBLOCK / O_NOCTTY as in the reader: a FIFO or a terminal at the
    // path neither blocks the open nor becomes the controlling terminal.
    let flags = OpenFlags {
        no_follow: !follow,
        no_block: true,
        no_ctty: true,
    };
    let refused_or_read = |error: &std::io::Error| {
        if os_fs::is_symlink_refusal(error) {
            EditError::Symlink
        } else {
            EditError::Read
        }
    };
    let file = match os_fs::apply_open_flags(OpenOptions::new().read(true), flags).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(refused_or_read(&error)),
    };
    // macOS: no call (O_NOFOLLOW already refused a symlink).
    os_fs::check_opened(&file, flags).map_err(|error| refused_or_read(&error))?;
    let metadata = file.metadata().map_err(|_| EditError::Read)?;
    if !metadata.is_file() {
        return Err(EditError::NotFile);
    }
    if metadata.len() > max_file_len() {
        return Err(TOO_LARGE);
    }
    // Before the read takes the file. macOS: from `metadata`, no further call.
    let identity =
        os_fs::opened_identity(&file, &metadata).map_err(|error| match look_failure(&error) {
            FailureKind::UnsupportedFileSystem => EditError::UnsupportedFileSystem,
            _ => EditError::Read,
        })?;
    let mut bytes = Vec::new();
    // One byte over the limit: a file that grew after the stat is refused.
    file.take(max_file_len().saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| EditError::Read)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(TOO_LARGE);
    }
    Ok(Some((bytes, Stamp::of(&metadata, identity))))
}

/// The entries for the window. A symlink is listed but marked blocked.
pub fn list(path: &Path) -> Result<WordList, EditError> {
    let blocked = match target(path)? {
        Target::Symlink => Some(EditError::Symlink),
        Target::NotFile => return Err(EditError::NotFile),
        Target::Missing | Target::File => None,
    };
    match read_current(path, true)? {
        Some((bytes, _)) => Ok(WordList::of(&edit::parse(&bytes)?, blocked)),
        None => Ok(WordList::of(&UserWords::default(), blocked)),
    }
}

/// Appends `word` (validated like the reader) to the file on disk.
pub fn add(path: &Path, word: &str) -> Result<WordList, EditError> {
    rewrite(path, |current| edit::with_word_added(current, word))
}

/// Removes the lines of `word` from the file on disk.
pub fn remove(path: &Path, word: &str) -> Result<WordList, EditError> {
    rewrite(path, |current| match current {
        Some(bytes) => edit::with_word_removed(bytes, word),
        None => Err(EditError::NotFound),
    })
}

/// Reads the file now, applies `change` and writes the result back, unless
/// the file changed meanwhile. Returns the list of what was written.
fn rewrite(
    path: &Path,
    change: impl FnOnce(Option<&[u8]>) -> Result<Vec<u8>, EditError>,
) -> Result<WordList, EditError> {
    let _lock = EDIT_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    match target(path)? {
        Target::Symlink => return Err(EditError::Symlink),
        Target::NotFile => return Err(EditError::NotFile),
        Target::Missing | Target::File => {}
    }
    let current = read_current(path, false)?;
    let bytes = change(current.as_ref().map(|(bytes, _)| bytes.as_slice()))?;
    if let Some(folder) = path.parent() {
        fsutil::create_private_dir(folder).map_err(|_| EditError::Write)?;
    }
    // A re-read that fails is reported as that failure, not as a hand edit.
    let mut reread_failed = None;
    let still_current = || match unchanged(path, current.as_ref()) {
        Ok(same) => same,
        Err(error) => {
            reread_failed = Some(error);
            false
        }
    };
    fsutil::write_private_atomically_if(path, &bytes, still_current).map_err(
        |error| match error {
            WriteError::Symlink(_) => EditError::Symlink,
            WriteError::NotRegularFile(_) => EditError::NotFile,
            WriteError::Changed(_) => reread_failed.unwrap_or(EditError::Changed),
            WriteError::Io { .. } => EditError::Write,
        },
    )?;
    Ok(WordList::of(&edit::parse(&bytes)?, None))
}

/// Whether the path itself (a symlink not followed) still holds the version
/// that was read: the same stamp and the same bytes (`None`: still nothing
/// there). `Err` when it cannot be read as before (a symlink, not a file,
/// too large, unreadable): the rename is skipped and that kind reported.
fn unchanged(path: &Path, expected: Option<&(Vec<u8>, Stamp)>) -> Result<bool, EditError> {
    Ok(read_current(path, false)?.as_ref() == expected)
}

/// The log line of an add or remove (`op` is `add` or `remove`).
pub fn log_line(op: &str, result: &Result<WordList, EditError>) -> String {
    match result {
        Ok(list) => format!(
            "user_words edit op={op} entries={} skipped={}",
            list.entries.len(),
            list.skipped
        ),
        Err(error) => format!("user_words edit failed op={op} kind={}", error.as_str()),
    }
}

#[cfg(test)]
mod tests;
