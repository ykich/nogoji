//! Adding and removing a word in words.txt, as pure functions on the file's
//! bytes (the settings window's 「英語のまま残す語」). Reading and writing the
//! file is `store`.
//!
//! - Every other line stays byte for byte: the header, comments, blank lines,
//!   unusable lines, invalid UTF-8 and the order. The file is split on `\n`
//!   and the original slices are written back.
//! - An entry means what the reader means: a line is read on its own with
//!   `parse_user_word_lines`, and the file as a whole with
//!   `parse_user_words_bytes` (duplicates, the entry limit, the size limit).
//! - Add appends one line, ended like the file's last line ending (`\r\n` or
//!   `\n`; `\n` if it has none), after one if the file does not end in one.
//!   Remove drops every line with the word's key, so a later duplicate with
//!   other capitals (`zenn` after `Zenn`) does not take its place.
//!
//! Errors are kinds only: they never carry a line of the file.

use std::borrow::Cow;

use nogoji_core::pytext::is_space;
use nogoji_model::romaji_full::user_words::{
    parse_user_word_lines, parse_user_words_bytes, SkipReason, UserWords, MAX_ENTRIES,
    MAX_ENTRY_CHARS, MAX_FILE_BYTES, MIN_ENTRY_CHARS,
};
use serde::Serialize;

use super::header;

const BYTE_ORDER_MARK: &str = "\u{feff}";
const COMMENT_PREFIX: char = '#';
const LINE_BREAK: u8 = b'\n';
const CARRIAGE_RETURN: u8 = b'\r';

/// Why a list, add or remove did not happen. Mirrors `WordsError` in
/// user-words-choice.ts (`{"kind": "too-short", "min": 2}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum EditError {
    /// Nothing but spaces.
    Empty,
    /// A newline, tab or other control character (one word per add).
    Control,
    /// Starts with `#`, so it would be a comment.
    Comment,
    TooShort {
        min: usize,
    },
    TooLong {
        max: usize,
    },
    /// Not one of the three forms the reader accepts (or not ASCII).
    BadChars,
    /// Spelled like a particle (de, kara).
    Particle,
    /// The same key is already an entry (capitals do not matter).
    Duplicate,
    /// The file already has `MAX_ENTRIES` entries.
    Full {
        max: usize,
    },
    /// The file would grow past `MAX_FILE_BYTES`.
    WouldBeTooLarge {
        max_bytes: usize,
    },
    /// The word to remove is not an entry (any more).
    NotFound,
    /// words.txt is a symlink: it is read, never rewritten.
    Symlink,
    /// words.txt is not a regular file (a folder, a FIFO, …).
    NotFile,
    /// words.txt is already larger than `MAX_FILE_BYTES`.
    TooLarge {
        max_bytes: usize,
    },
    /// words.txt changed while it was being rewritten; nothing was written.
    Changed,
    /// words.txt's volume cannot tell one file from another, so a change
    /// by someone else could not be noticed (Windows: FAT32, exFAT).
    UnsupportedFileSystem,
    Read,
    Write,
}

impl EditError {
    /// The `kind=` of the log line (the same names as the serialized kind).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Control => "control",
            Self::Comment => "comment",
            Self::TooShort { .. } => "too-short",
            Self::TooLong { .. } => "too-long",
            Self::BadChars => "bad-chars",
            Self::Particle => "particle",
            Self::Duplicate => "duplicate",
            Self::Full { .. } => "full",
            Self::WouldBeTooLarge { .. } => "would-be-too-large",
            Self::NotFound => "not-found",
            Self::Symlink => "symlink",
            Self::NotFile => "not-file",
            Self::TooLarge { .. } => "too-large",
            Self::Changed => "changed",
            Self::UnsupportedFileSystem => "unsupported-file-system",
            Self::Read => "read",
            Self::Write => "write",
        }
    }
}

/// What the settings window shows. Mirrors `WordList` in user-words-choice.ts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WordList {
    /// The entries as written, in file order.
    pub entries: Vec<String>,
    /// Lines the reader skips (never shown; only counted).
    pub skipped: usize,
    pub max_entries: usize,
    /// Set when the list can be read but not changed from the window.
    pub blocked: Option<EditError>,
}

impl WordList {
    pub fn of(words: &UserWords, blocked: Option<EditError>) -> Self {
        Self {
            entries: words.entries().map(|(_, entry)| entry.to_owned()).collect(),
            skipped: words.skipped_count(),
            max_entries: MAX_ENTRIES,
            blocked,
        }
    }
}

/// Reads the whole file as the reader does.
pub fn parse(bytes: &[u8]) -> Result<UserWords, EditError> {
    parse_user_words_bytes(bytes).map_err(|_| EditError::TooLarge {
        max_bytes: MAX_FILE_BYTES,
    })
}

/// The file's lines, each with its `\n` (the last one may have none).
fn lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split_inclusive(|&byte| byte == LINE_BREAK)
}

/// The line ending to append with: that of the last line ending in the file
/// (`\r\n` or `\n`), or `\n` when the file has none.
fn line_ending(bytes: &[u8]) -> &'static [u8] {
    match bytes.iter().rposition(|&byte| byte == LINE_BREAK) {
        Some(at) if at > 0 && bytes[at - 1] == CARRIAGE_RETURN => b"\r\n",
        _ => b"\n",
    }
}

/// The key of the entry a line holds when read on its own; `None` for blank,
/// comment and unusable lines. `first` strips the byte order mark.
fn line_key(line: &[u8], first: bool) -> Option<String> {
    let decoded = String::from_utf8_lossy(line);
    let text = if first {
        decoded.strip_prefix(BYTE_ORDER_MARK).unwrap_or(&decoded)
    } else {
        &decoded
    };
    let words = parse_user_word_lines([text]);
    let key = words.entries().next().map(|(key, _)| key.to_owned());
    key
}

/// The word as it will be written, and its key, if the reader would take it
/// as a line of its own.
pub fn checked_word(word: &str) -> Result<(&str, String), EditError> {
    let entry = word.trim_matches(is_space);
    if entry.is_empty() {
        return Err(EditError::Empty);
    }
    if entry.chars().any(char::is_control) {
        return Err(EditError::Control);
    }
    if entry.starts_with(COMMENT_PREFIX) {
        return Err(EditError::Comment);
    }
    let words = parse_user_word_lines([entry]);
    if let Some((key, _)) = words.entries().next() {
        return Ok((entry, key.to_owned()));
    }
    Err(match words.skipped().first().map(|skip| skip.reason) {
        Some(SkipReason::TooShort) => EditError::TooShort {
            min: MIN_ENTRY_CHARS,
        },
        Some(SkipReason::TooLong) => EditError::TooLong {
            max: MAX_ENTRY_CHARS,
        },
        Some(SkipReason::Particle) => EditError::Particle,
        // A single line is never a duplicate or over the limit.
        Some(SkipReason::BadChars | SkipReason::Duplicate | SkipReason::OverLimit) | None => {
            EditError::BadChars
        }
    })
}

/// The file with `word` appended. `current` is `None` for a missing file,
/// which starts from the reader's header.
pub fn with_word_added(current: Option<&[u8]>, word: &str) -> Result<Vec<u8>, EditError> {
    let (entry, key) = checked_word(word)?;
    let base: Cow<[u8]> = match current {
        Some(bytes) => Cow::Borrowed(bytes),
        None => Cow::Owned(header().into_bytes()),
    };
    let words = parse(&base)?;
    if words.entries().any(|(existing, _)| existing == key) {
        return Err(EditError::Duplicate);
    }
    if words.len() >= MAX_ENTRIES {
        return Err(EditError::Full { max: MAX_ENTRIES });
    }
    let ending = line_ending(&base);
    let mut bytes = base.into_owned();
    if bytes.last().is_some_and(|&last| last != LINE_BREAK) {
        bytes.extend_from_slice(ending);
    }
    bytes.extend_from_slice(entry.as_bytes());
    bytes.extend_from_slice(ending);
    if bytes.len() > MAX_FILE_BYTES {
        return Err(EditError::WouldBeTooLarge {
            max_bytes: MAX_FILE_BYTES,
        });
    }
    Ok(bytes)
}

/// The file without the lines whose entry has `word`'s key. A byte order mark
/// on a removed first line is kept.
///
/// This removes every such line, including duplicates the reader skips (a
/// `zenn` after `Zenn`, capitals differ only): otherwise the duplicate would
/// become the entry as soon as the first one is gone. The settings window says
/// so in its description.
pub fn with_word_removed(current: &[u8], word: &str) -> Result<Vec<u8>, EditError> {
    let key = word.trim_matches(is_space).to_ascii_lowercase();
    if !parse(current)?
        .entries()
        .any(|(existing, _)| existing == key)
    {
        return Err(EditError::NotFound);
    }
    let mut kept = Vec::with_capacity(current.len());
    for (index, line) in lines(current).enumerate() {
        let first = index == 0;
        if line_key(line, first).as_deref() != Some(key.as_str()) {
            kept.extend_from_slice(line);
        } else if first && line.starts_with(BYTE_ORDER_MARK.as_bytes()) {
            kept.extend_from_slice(BYTE_ORDER_MARK.as_bytes());
        }
    }
    Ok(kept)
}

#[cfg(test)]
mod tests;
