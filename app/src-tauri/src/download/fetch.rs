//! Writing one verified file: stream to `<dest>.part`, hash on the way,
//! fsync, check size and SHA-256, then rename over the destination and
//! fsync the folder.
//!
//! - On any failure or cancel up to the rename, the `.part` file is removed
//!   and the destination is left as it was. Once the verified file is renamed
//!   into place, a failed fsync of the folder is only logged: the file is
//!   already whole and correct, at worst the rename is not yet durable.
//! - Cancel is checked before every request (see `redirect`), between
//!   chunks, after the body ends and after the fsync. The fsync and the final hash themselves cannot
//!   be interrupted.
//! - Not `fsutil::write_private_atomically`: that takes the whole file as one
//!   byte slice, and these files (up to 1.5 GB) are streamed.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::clock::Clock;
use super::error::{DownloadError, IoOp, NetworkCause, UnsafeReason};
use super::plan::{found, Found};
use super::progress::JobControl;
use super::redirect;
use super::transport::Transport;
use crate::log;
use crate::platform::os::fs as os_fs;
use crate::platform::{LinkMode, PrivateFile};

const PART_SUFFIX: &str = ".part";
const CHUNK_BYTES: usize = 64 * 1024;
/// The watchdog's window: a body must average [`MIN_BYTES_PER_SECOND`] over
/// the last this long. Catches a server that trickles bytes just often
/// enough to dodge the per-read stall timeout.
pub(super) const THROUGHPUT_WINDOW: Duration = Duration::from_secs(120);
pub(super) const MIN_BYTES_PER_SECOND: u64 = 4 * 1024;
/// The watchdog keeps at most one sample per this long.
const SAMPLE_SPACING: Duration = Duration::from_secs(1);

/// What the bytes must be.
#[derive(Debug, Clone, Copy)]
pub(super) struct Expected {
    pub size: u64,
    /// Lowercase hex.
    pub sha256: &'static str,
}

/// Where a stream reports to while it runs.
pub(super) struct Streaming<'a> {
    pub control: &'a JobControl,
    /// Called with the bytes written so far, after each chunk.
    pub on_bytes: &'a mut dyn FnMut(u64),
    /// The throughput watchdog's clock; `None` for local reads (the zip).
    pub watchdog: Option<&'a dyn Clock>,
}

/// `<path>.part`, in the same folder (so the rename stays on one volume).
pub(super) fn part_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(PART_SUFFIX);
    PathBuf::from(name)
}

/// Removes `path` (a file, or a symlink itself, never its target).
pub(super) fn remove_if_present(path: &Path) -> Result<(), DownloadError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(_) => Err(DownloadError::Io {
            op: IoOp::RemoveStale,
        }),
    }
}

/// Only a missing path or a regular file may be replaced.
pub(super) fn check_destination(dest: &Path) -> Result<(), DownloadError> {
    let reason = match found(dest) {
        Found::Missing | Found::File { .. } => return Ok(()),
        Found::Symlink { .. } => UnsafeReason::Symlink,
        Found::Other => UnsafeReason::NotFile,
        Found::Unreadable => return Err(DownloadError::Io { op: IoOp::Stat }),
    };
    Err(DownloadError::UnsafeDestination { reason })
}

/// GETs `url` and saves it verified at `dest`. Returns the saved file, open
/// for reading (its position is at the end).
pub(super) fn download(
    transport: &dyn Transport,
    url: &str,
    expected: Expected,
    dest: &Path,
    streaming: &mut Streaming<'_>,
) -> Result<File, DownloadError> {
    let body = redirect::get(transport, url, streaming.control)?;
    if let Some(length) = body.content_length {
        if length != expected.size {
            return Err(DownloadError::SizeMismatch {
                expected: expected.size,
                actual: length,
            });
        }
    }
    let read_error = |error: std::io::Error| DownloadError::Network {
        cause: NetworkCause::of_body_read(&error),
    };
    save_verified(body.reader, expected, dest, streaming, &read_error)
}

/// Streams `reader` to `<dest>.part` and renames it into place once its size
/// and hash match. `read_error` names a failed read of `reader`. Returns the
/// file that was written, open for reading.
pub(super) fn save_verified(
    reader: impl Read,
    expected: Expected,
    dest: &Path,
    streaming: &mut Streaming<'_>,
    read_error: &dyn Fn(std::io::Error) -> DownloadError,
) -> Result<File, DownloadError> {
    let part = part_path(dest);
    remove_if_present(&part)?;
    let result = write_part(reader, expected, &part, streaming, read_error).and_then(|file| {
        check_destination(dest)?;
        // While still open: Windows renames the `.part` through this handle,
        // so the file that moves is the one just written and checked; macOS
        // renames by path.
        os_fs::rename_open(&file, &part, dest).map_err(DownloadError::io(IoOp::Rename))?;
        sync_folder(dest);
        Ok(file)
    });
    if result.is_err() {
        if let Err(error) = remove_if_present(&part) {
            log::line(&format!(
                "download: could not remove a .part file kind={}",
                error.as_str()
            ));
        }
    }
    result
}

fn write_part(
    reader: impl Read,
    expected: Expected,
    part: &Path,
    streaming: &mut Streaming<'_>,
    read_error: &dyn Fn(std::io::Error) -> DownloadError,
) -> Result<File, DownloadError> {
    // create_new: a file or link planted after the removal above is refused.
    let mut file = os_fs::create_private_file(part, PrivateFile::DownloadPart)
        .map_err(DownloadError::of_write(IoOp::Create))?;
    refuse_unsupported_volume(&file)?;
    let (written, sha256) = copy_verified(reader, &mut file, expected, streaming, read_error)?;
    stop_if_cancelled(streaming.control)?;
    file.sync_all()
        .map_err(DownloadError::of_write(IoOp::Sync))?;
    stop_if_cancelled(streaming.control)?;
    if written != expected.size {
        return Err(DownloadError::SizeMismatch {
            expected: expected.size,
            actual: written,
        });
    }
    if sha256 != expected.sha256 {
        return Err(DownloadError::HashMismatch);
    }
    still_the_file_at(&file, part)?;
    Ok(file)
}

/// Copies `reader` to `writer` in chunks, hashing on the way, with the size
/// cap, cancel and the watchdog. Returns the byte count and the SHA-256
/// (lowercase hex). A full volume is [`DownloadError::DiskFull`].
pub(super) fn copy_verified<W: Write>(
    mut reader: impl Read,
    writer: &mut W,
    expected: Expected,
    streaming: &mut Streaming<'_>,
    read_error: &dyn Fn(std::io::Error) -> DownloadError,
) -> Result<(u64, String), DownloadError> {
    let mut watchdog = streaming.watchdog.map(Watchdog::new);
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; CHUNK_BYTES];
    let mut written: u64 = 0;
    loop {
        stop_if_cancelled(streaming.control)?;
        let count = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(read_error(error)),
        };
        let chunk = &buffer[..count];
        written += chunk.len() as u64;
        if written > expected.size {
            return Err(DownloadError::TooLarge { max: expected.size });
        }
        hasher.update(chunk);
        writer
            .write_all(chunk)
            .map_err(DownloadError::of_write(IoOp::Write))?;
        (streaming.on_bytes)(written);
        if let Some(watchdog) = watchdog.as_mut() {
            watchdog.check(written)?;
        }
    }
    Ok((written, hex(&hasher.finalize())))
}

fn stop_if_cancelled(control: &JobControl) -> Result<(), DownloadError> {
    if control.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    Ok(())
}

/// Before any byte is fetched: a volume that cannot tell files apart
/// (Windows: FAT32, exFAT) would only be refused by [`still_the_file_at`],
/// after the whole download. macOS: one `fstat` (the metadata), and the
/// identity is taken from it with no further call.
fn refuse_unsupported_volume(file: &File) -> Result<(), DownloadError> {
    let metadata = file.metadata().map_err(DownloadError::io(IoOp::Stat))?;
    os_fs::opened_identity(file, &metadata).map_err(DownloadError::of_look(IoOp::Stat))?;
    Ok(())
}

/// The `.part` on disk must still be the file this job wrote (same device
/// and inode as the open descriptor), so a file swapped in meanwhile is
/// never renamed into place.
fn still_the_file_at(file: &File, part: &Path) -> Result<(), DownloadError> {
    let replaced = DownloadError::UnsafeDestination {
        reason: UnsafeReason::Replaced,
    };
    let written = file.metadata().map_err(DownloadError::io(IoOp::Stat))?;
    // macOS: from `written`, no further call.
    let written =
        os_fs::opened_identity(file, &written).map_err(DownloadError::of_look(IoOp::Stat))?;
    // One look at the path itself (macOS: one lstat, as `symlink_metadata`).
    let on_disk = match os_fs::path_identity(part, LinkMode::NoFollow) {
        Ok((_, identity)) => identity,
        Err(error) if error.kind() == ErrorKind::NotFound => return Err(replaced),
        Err(error) => return Err(DownloadError::of_look(IoOp::Stat)(error)),
    };
    if written.key != on_disk.key {
        return Err(replaced);
    }
    Ok(())
}

/// Makes the rename durable: fsync the folder that holds `dest`. A failure
/// is logged, not returned (the file is already verified and in place).
fn sync_folder(dest: &Path) {
    let Some(folder) = dest
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
    else {
        return;
    };
    if os_fs::sync_dir(folder).is_err() {
        log::line(&format!(
            "download: could not fsync the folder kind={}",
            DownloadError::Io { op: IoOp::SyncDir }.as_str()
        ));
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut text, byte| {
            // Writing to a String cannot fail.
            let _ = write!(text, "{byte:02x}");
            text
        })
}

/// Fails a body that averages less than [`MIN_BYTES_PER_SECOND`] over the
/// last [`THROUGHPUT_WINDOW`]. Samples are (time, bytes written).
struct Watchdog<'a> {
    clock: &'a dyn Clock,
    samples: VecDeque<(Duration, u64)>,
}

impl<'a> Watchdog<'a> {
    fn new(clock: &'a dyn Clock) -> Self {
        Self {
            clock,
            samples: VecDeque::from([(clock.now(), 0)]),
        }
    }

    fn check(&mut self, written: u64) -> Result<(), DownloadError> {
        let now = self.clock.now();
        let spaced = self
            .samples
            .back()
            .is_none_or(|(time, _)| now.saturating_sub(*time) >= SAMPLE_SPACING);
        if spaced {
            self.samples.push_back((now, written));
        }
        // Keep the newest sample that is at least a window old as the start.
        while self.samples.len() >= 2 && now.saturating_sub(self.samples[1].0) >= THROUGHPUT_WINDOW
        {
            self.samples.pop_front();
        }
        let Some(&(since, from)) = self.samples.front() else {
            return Ok(());
        };
        let minimum = MIN_BYTES_PER_SECOND * THROUGHPUT_WINDOW.as_secs();
        if now.saturating_sub(since) >= THROUGHPUT_WINDOW && written - from < minimum {
            return Err(DownloadError::Network {
                cause: NetworkCause::Timeout,
            });
        }
        Ok(())
    }
}
