//! The user dictionary (ユーザー辞書): `<data dir>/words.txt`, words the
//! romaji stage keeps as English (Zenn, Hono Router, Hono.js). The format and
//! limits are `nogoji_model::romaji_full::user_words`.
//!
//! - Read when the worker starts, then checked before each proofread: the
//!   file is read again only when its [`Stamp`] changed (size, modification
//!   time, status-change time, device and inode). So a copy that keeps the
//!   size and time (`cp -p`), a file renamed over it, and a `chmod` alone are
//!   all noticed.
//! - A missing file means no words. A file that cannot be used (not a regular
//!   file, too large, unreadable, or a panic while reading or applying it)
//!   keeps the previous words; the failure is logged once and not retried
//!   until the file changes.
//! - Symlinks are followed when reading, like config.toml (which is only
//!   refused when nogoji would rewrite it). Only a regular file is read, and
//!   never more than the size limit.
//! - When missing at start (and the models loaded), the file is created with a Japanese comment
//!   header that explains the format (like config.toml). An existing path,
//!   even a dangling symlink, is never replaced.
//!
//! Log lines carry counts and kinds only, never words or lines.

use std::fs::{File, Metadata, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use nogoji_model::romaji_full::user_words::{
    parse_user_words_bytes, UserWords, MAX_ENTRIES, MAX_ENTRY_CHARS, MAX_FILE_BYTES,
    MIN_ENTRY_CHARS,
};

use crate::platform::os::fs::{self as os_fs, FileIdentity};
use crate::platform::{LinkMode, OpenFlags, PrivateFile};

pub mod edit;
pub mod store;

pub const FILE_NAME: &str = "words.txt";

/// O_NONBLOCK: a FIFO at the path must not block the open (it is then
/// refused). O_NOCTTY: a terminal swapped in is never made the controlling
/// one. Neither changes how a regular file is read.
const READ_FLAGS: OpenFlags = OpenFlags {
    no_follow: false,
    no_block: true,
    no_ctty: true,
};

/// The size limit as a file length.
fn max_file_len() -> u64 {
    u64::try_from(MAX_FILE_BYTES).unwrap_or(u64::MAX)
}

/// What identifies a version of the file (of the symlink's target).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub len: u64,
    pub modified: Option<SystemTime>,
    /// Which file it is and when its status last changed (see
    /// [`FileIdentity`]; macOS: device, inode and status-change time).
    pub identity: FileIdentity,
}

impl Stamp {
    /// `identity` comes from the same look as `metadata`.
    pub fn of(metadata: &Metadata, identity: FileIdentity) -> Self {
        Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            identity,
        }
    }
}

/// Why the file could not be used (the `kind=` of the log line).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    Stat,
    NotFile,
    TooLarge,
    Open,
    Read,
    Create,
    /// Reading or applying the words panicked (none is known).
    Panic,
    /// The file's volume cannot tell one file from another, so a changed
    /// file could not be noticed (Windows: FAT32, exFAT). Never on macOS.
    UnsupportedFileSystem,
}

impl FailureKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stat => "stat",
            Self::NotFile => "not-file",
            Self::TooLarge => "too-large",
            Self::Open => "open",
            Self::Read => "read",
            Self::Create => "create",
            Self::Panic => "panic",
            Self::UnsupportedFileSystem => "unsupported-file-system",
        }
    }
}

/// What a look at the path (following symlinks) found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    Missing,
    File(Stamp),
    NotFile(Stamp),
    StatFailed,
    /// See [`FailureKind::UnsupportedFileSystem`].
    Unsupported,
}

/// Where the current words came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Not looked at yet (the next result is the start-up one).
    Unread,
    /// No file: no words.
    Missing,
    /// The words are this version of the file.
    Loaded(Stamp),
    /// This version (or the look itself) failed; the previous words stay.
    Failed(FailureKind, Option<Stamp>),
}

/// What to do before a proofread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Keep,
    /// Drop the words (the file is gone).
    Clear,
    Read(Stamp),
    /// Keep the previous words; log the failure once.
    Fail(FailureKind, Option<Stamp>),
}

/// The reload decision. Pure, so it is tested without files or the app.
pub fn decide(state: State, seen: Seen) -> Decision {
    match (state, seen) {
        (State::Missing | State::Failed(FailureKind::Panic, None), Seen::Missing) => Decision::Keep,
        (_, Seen::Missing) => Decision::Clear,
        (State::Loaded(old), Seen::File(new)) if old == new => Decision::Keep,
        (State::Failed(_, Some(old)), Seen::File(new) | Seen::NotFile(new)) if old == new => {
            Decision::Keep
        }
        (_, Seen::File(stamp)) if stamp.len > max_file_len() => {
            Decision::Fail(FailureKind::TooLarge, Some(stamp))
        }
        (_, Seen::File(stamp)) => Decision::Read(stamp),
        (_, Seen::NotFile(stamp)) => Decision::Fail(FailureKind::NotFile, Some(stamp)),
        (State::Failed(FailureKind::Stat, None), Seen::StatFailed)
        | (State::Failed(FailureKind::UnsupportedFileSystem, None), Seen::Unsupported) => {
            Decision::Keep
        }
        (_, Seen::StatFailed) => Decision::Fail(FailureKind::Stat, None),
        (_, Seen::Unsupported) => Decision::Fail(FailureKind::UnsupportedFileSystem, None),
    }
}

/// Looks at the path, following symlinks.
pub fn look(path: &Path) -> Seen {
    // One look (macOS: one stat, as `std::fs::metadata`).
    match os_fs::path_identity(path, LinkMode::Follow) {
        Ok((metadata, identity)) if metadata.is_file() => {
            Seen::File(Stamp::of(&metadata, identity))
        }
        Ok((metadata, identity)) => Seen::NotFile(Stamp::of(&metadata, identity)),
        Err(error) if error.kind() == ErrorKind::NotFound => Seen::Missing,
        Err(error) => match look_failure(&error) {
            FailureKind::UnsupportedFileSystem => Seen::Unsupported,
            _ => Seen::StatFailed,
        },
    }
}

/// Why a look at which file it is failed: a volume that cannot say
/// (`ErrorKind::Unsupported`) or anything else (`Stat`).
pub fn look_failure(error: &std::io::Error) -> FailureKind {
    match error.kind() {
        ErrorKind::Unsupported => FailureKind::UnsupportedFileSystem,
        _ => FailureKind::Stat,
    }
}

/// Reads the file (following symlinks) if it is a regular file within the
/// size limit. The stamp is the opened file's, so it matches what was read.
pub fn read(path: &Path) -> Result<(UserWords, Stamp), FailureKind> {
    // See READ_FLAGS; a FIFO is refused below.
    let file = os_fs::apply_open_flags(OpenOptions::new().read(true), READ_FLAGS)
        .open(path)
        .map_err(|_| FailureKind::Open)?;
    let metadata = file.metadata().map_err(|_| FailureKind::Stat)?;
    if !metadata.is_file() {
        return Err(FailureKind::NotFile);
    }
    // macOS: from `metadata`, no further call.
    let identity =
        os_fs::opened_identity(&file, &metadata).map_err(|error| look_failure(&error))?;
    let stamp = Stamp::of(&metadata, identity);
    if stamp.len > max_file_len() {
        return Err(FailureKind::TooLarge);
    }
    let mut bytes = Vec::new();
    // One byte over the limit: a file that grew after the stat is refused.
    file.take(max_file_len().saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| FailureKind::Read)?;
    let words = parse_user_words_bytes(&bytes).map_err(|_| FailureKind::TooLarge)?;
    Ok((words, stamp))
}

/// The result of a refresh, for the worker to apply and log.
#[derive(Debug)]
pub enum Refresh {
    Unchanged,
    /// New words (empty when the file is gone). `first` on the start-up read.
    Replaced {
        words: UserWords,
        first: bool,
    },
    /// The previous words stay.
    Failed(FailureKind),
}

/// The file and where the current words came from (it holds no words).
#[derive(Debug)]
pub struct UserWordsFile {
    path: PathBuf,
    state: State,
}

impl UserWordsFile {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            state: State::Unread,
        }
    }

    #[cfg(test)]
    pub fn state(&self) -> State {
        self.state
    }

    /// Looks at the file and reads it again if it changed (nothing to apply).
    #[cfg(test)]
    pub fn refresh(&mut self) -> Refresh {
        self.refresh_with(|_| {})
    }

    /// Looks at the file; if it changed, reads it and hands the new words to
    /// `apply` (which builds the tables and gives them to the model). Reading
    /// and `apply` run under `catch_unwind`; the state is updated last, so a
    /// panic leaves the model's words and records `Failed(Panic, stamp)`:
    /// logged once, retried only when the file changes.
    pub fn refresh_with(&mut self, apply: impl FnOnce(&UserWords)) -> Refresh {
        let first = self.state == State::Unread;
        match decide(self.state, look(&self.path)) {
            Decision::Keep => Refresh::Unchanged,
            Decision::Fail(kind, stamp) => {
                self.state = State::Failed(kind, stamp);
                Refresh::Failed(kind)
            }
            Decision::Clear => {
                let words = UserWords::default();
                self.finish(first, None, State::Missing, || {
                    apply(&words);
                    Ok(words)
                })
            }
            Decision::Read(seen) => {
                let path = self.path.clone();
                let mut stamp = seen;
                let outcome = self.finish(first, Some(seen), State::Loaded(seen), || {
                    let (words, read_stamp) = read(&path)?;
                    stamp = read_stamp;
                    apply(&words);
                    Ok(words)
                });
                if self.state == State::Loaded(seen) {
                    // The opened file's stamp, so it matches what was read.
                    self.state = State::Loaded(stamp);
                }
                outcome
            }
        }
    }

    /// Runs `work` guarded and sets the state from its outcome.
    fn finish(
        &mut self,
        first: bool,
        seen: Option<Stamp>,
        done: State,
        work: impl FnOnce() -> Result<UserWords, FailureKind>,
    ) -> Refresh {
        let outcome =
            panic::catch_unwind(AssertUnwindSafe(work)).unwrap_or(Err(FailureKind::Panic));
        match outcome {
            Ok(words) => {
                self.state = done;
                Refresh::Replaced { words, first }
            }
            Err(kind) => {
                self.state = State::Failed(kind, seen);
                Refresh::Failed(kind)
            }
        }
    }
}

/// The log line for a refresh (counts and kinds only); `None` if unchanged.
pub fn log_line(refresh: &Refresh) -> Option<String> {
    match refresh {
        Refresh::Unchanged => None,
        Refresh::Replaced { words, first } => Some(format!(
            "user_words {} entries={} skipped={}",
            if *first { "loaded" } else { "reload" },
            words.len(),
            words.skipped_count()
        )),
        Refresh::Failed(kind) => Some(failure_line(*kind)),
    }
}

pub fn failure_line(kind: FailureKind) -> String {
    format!("user_words failed kind={}", kind.as_str())
}

/// The comment header of a new file: the format, in Japanese.
pub fn header() -> String {
    format!(
        "# nogoji のユーザー辞書（words.txt）
#
# IME をオフのまま打ったローマ字を日本語に直すときに、英語のまま残してほしい語を書きます。
# 1行に1語を、正しい表記で書いてください（例: Zenn、Hono、Hono Router、Hono.js）。
#
# - 「#」で始まる行と空行は読み飛ばします。行の前後の空白は無視します
# - 大文字・小文字を問わずに当てます（zenn と打っても Zenn にします）
# - 書ける語: 英字だけの語、英字の語を空白1つでつないだ名前、記号・数字を含む名前（Vue3、C++）
# - 1語は {MIN_ENTRY_CHARS}〜{MAX_ENTRY_CHARS} 字、{MAX_ENTRIES} 語まで。助詞と同じ綴りの語（de、kara など）は使えません
# - 使えない行は飛ばします（ログには飛ばした行の数だけが出ます）
# - 保存すると、次にショートカットを押したときから効きます
#
# 例（行の先頭の「# 」を消すと使えます）:
# Zenn
# Hono Router
"
    )
}

/// Creates the file with [`header`] if nothing is at the path. Never
/// replaces anything: an existing file, folder or symlink (even a dangling
/// one) is left alone. Returns whether it was created.
pub fn create_if_missing(path: &Path) -> Result<bool, FailureKind> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(FailureKind::Stat),
    }
    // O_EXCL (create_new) never follows a symlink and never replaces a file
    // that appeared after the check above.
    let mut file: File = match os_fs::create_private_file(path, PrivateFile::NewNoFollow) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => return Ok(false),
        Err(_) => return Err(FailureKind::Create),
    };
    file.write_all(header().as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|_| FailureKind::Create)?;
    Ok(true)
}

#[cfg(test)]
mod tests;
