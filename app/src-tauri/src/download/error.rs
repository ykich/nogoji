//! Why a download job stopped. Kinds and numbers only: an error never
//! carries a URL (redirect URLs hold signed query strings) or a path.

use serde::Serialize;

/// Serialized like `user_words::edit::EditError`:
/// `{"kind": "not-enough-disk", "needed": 1, "available": 0}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum DownloadError {
    /// The connection failed or stalled.
    Network {
        cause: NetworkCause,
    },
    /// The server answered something other than 200 OK.
    HttpStatus {
        status: u16,
    },
    /// Content-Length, or the bytes received, differ from the expected size.
    SizeMismatch {
        expected: u64,
        actual: u64,
    },
    /// The bytes do not hash to the expected SHA-256.
    HashMismatch,
    /// More bytes arrived than the expected size.
    TooLarge {
        max: u64,
    },
    Cancelled,
    NotEnoughDisk {
        needed: u64,
        available: u64,
    },
    /// The destination is a symlink or not a regular file, or the `.part`
    /// file was replaced while it was written. Nothing is moved into place.
    UnsafeDestination {
        reason: UnsafeReason,
    },
    /// The verified zip has no entry with the expected name.
    ZipEntryMissing,
    /// The entry's declared uncompressed size is not the expected one.
    ZipEntrySize {
        expected: u64,
        actual: u64,
    },
    /// The zip could not be read (corrupt, or a method other than deflate).
    ZipInvalid,
    /// The volume ran out of space while a file was written.
    DiskFull,
    /// The models folder's volume cannot tell one file from another, so a
    /// swapped file could not be noticed (Windows: FAT32, exFAT; the
    /// identity calls fail with `ErrorKind::Unsupported`). Never on macOS.
    UnsupportedFileSystem,
    /// A job is already running in this process.
    AlreadyRunning,
    /// The job thread panicked (a bug); the log has where.
    Internal,
    Io {
        op: IoOp,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum NetworkCause {
    Timeout,
    Dns,
    Connect,
    Tls,
    /// More than the allowed number of redirects.
    TooManyRedirects,
    /// A hop (the first or a redirect) was not HTTPS.
    NotHttps,
    Proxy,
    Protocol,
    /// Reading the body failed after the response started.
    Read,
    Other,
}

impl NetworkCause {
    /// A failed socket operation before the response.
    pub fn of_io(error: &std::io::Error) -> Self {
        use std::io::ErrorKind;
        match error.kind() {
            ErrorKind::TimedOut | ErrorKind::WouldBlock => Self::Timeout,
            ErrorKind::ConnectionRefused
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::NotConnected => Self::Connect,
            _ => Self::Other,
        }
    }

    /// A failed read of the body: a stall is a timeout, the rest a read error.
    pub fn of_body_read(error: &std::io::Error) -> Self {
        match Self::of_io(error) {
            Self::Timeout => Self::Timeout,
            _ => Self::Read,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum UnsafeReason {
    Symlink,
    NotFile,
    /// The `.part` on disk is no longer the file the job wrote.
    Replaced,
    /// The destination's folder is not the user's own, or others may write
    /// to it.
    Folder,
    /// Someone else could rename or replace the destination's folder or a
    /// folder above it (Q133).
    FolderChain,
    /// The destination's folder is in a cloud sync root (Windows: OneDrive
    /// and the like), whose sync engine writes what others change (Q133).
    Synced,
    /// The destination's folder, or one above it, is on a volume that
    /// ignores ownership (macOS: Finder's "Ignore ownership on this
    /// volume"), so anyone may replace what is on it (Q133).
    NoOwners,
}

/// The file operation that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum IoOp {
    CreateDir,
    RemoveStale,
    Create,
    Write,
    Sync,
    /// The fsync of the folder after a rename.
    SyncDir,
    Read,
    /// Looking at a destination (other than "not there").
    Stat,
    Rename,
    FreeSpace,
    StartThread,
}

impl DownloadError {
    /// The `kind=` of the log line (the same names as the serialized kind).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Network { .. } => "network",
            Self::HttpStatus { .. } => "http-status",
            Self::SizeMismatch { .. } => "size-mismatch",
            Self::HashMismatch => "hash-mismatch",
            Self::TooLarge { .. } => "too-large",
            Self::Cancelled => "cancelled",
            Self::NotEnoughDisk { .. } => "not-enough-disk",
            Self::UnsafeDestination { .. } => "unsafe-destination",
            Self::ZipEntryMissing => "zip-entry-missing",
            Self::ZipEntrySize { .. } => "zip-entry-size",
            Self::ZipInvalid => "zip-invalid",
            Self::DiskFull => "disk-full",
            Self::UnsupportedFileSystem => "unsupported-file-system",
            Self::AlreadyRunning => "already-running",
            Self::Internal => "internal",
            Self::Io { .. } => "io",
        }
    }

    pub(super) fn io(op: IoOp) -> impl FnOnce(std::io::Error) -> Self {
        move |_| Self::Io { op }
    }

    /// A failed look at which file a path or an open file is: a volume
    /// that cannot say ([`std::io::ErrorKind::Unsupported`]) is
    /// [`Self::UnsupportedFileSystem`], anything else `Io { op }`.
    pub(super) fn of_look(op: IoOp) -> impl Fn(std::io::Error) -> Self {
        move |error| match error.kind() {
            std::io::ErrorKind::Unsupported => Self::UnsupportedFileSystem,
            _ => Self::Io { op },
        }
    }

    /// A failed write or fsync: a full volume (or quota) is [`Self::DiskFull`].
    pub(super) fn of_write(op: IoOp) -> impl Fn(std::io::Error) -> Self {
        move |error| match error.kind() {
            std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => Self::DiskFull,
            _ => Self::Io { op },
        }
    }
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::error::Error for DownloadError {}
