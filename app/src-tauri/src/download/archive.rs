//! Taking one file out of a verified zip.
//!
//! - The zip is read through the descriptor its download wrote and verified,
//!   never reopened by path, so a link or file swapped in at that path is
//!   never read.
//! - Only the entry whose stored name is exactly the expected one is opened.
//!   Its declared size is checked before any byte is extracted, and the bytes
//!   go through the same size cap, SHA-256 and rename as a download.
//! - No entry name is ever used as a path: the destination is fixed by the
//!   caller.

use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::path::Path;

use zip::ZipArchive;

use super::assets::ZipEntry;
use super::error::{DownloadError, IoOp};
use super::fetch::{self, Expected, Streaming};

/// Extracts `entry` of the verified zip `zip` to `dest`.
pub(super) fn extract(
    mut zip: File,
    entry: ZipEntry,
    dest: &Path,
    streaming: &mut Streaming<'_>,
) -> Result<(), DownloadError> {
    zip.seek(SeekFrom::Start(0))
        .map_err(DownloadError::io(IoOp::Read))?;
    let mut archive = ZipArchive::new(zip).map_err(|_| DownloadError::ZipInvalid)?;
    // Exact byte match on the stored name (no CP437 fallback). Not
    // `by_name_raw`: that one hands out the compressed bytes.
    let index = archive
        .index_for_name_raw(entry.name.as_bytes())
        .ok_or(DownloadError::ZipEntryMissing)?;
    let zipped = archive
        .by_index(index)
        .map_err(|_| DownloadError::ZipInvalid)?;
    if !zipped.is_file() {
        return Err(DownloadError::ZipEntryMissing);
    }
    if zipped.size() != entry.size {
        return Err(DownloadError::ZipEntrySize {
            expected: entry.size,
            actual: zipped.size(),
        });
    }
    let expected = Expected {
        size: entry.size,
        sha256: entry.sha256,
    };
    // A failed read here is a corrupt entry (bad deflate data or CRC).
    let read_error = |_: std::io::Error| DownloadError::ZipInvalid;
    fetch::save_verified(zipped, expected, dest, streaming, &read_error).map(drop)
}
