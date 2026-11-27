//! Which files to fetch, and how many bytes that takes.
//!
//! Startup only looks at each destination's existence and size; hashes are
//! checked after a download, never on a file already in place.

use std::path::{Path, PathBuf};

use super::assets::{Asset, AssetId, APP_ASSETS};

/// Free space kept on top of what the files need.
pub const DISK_MARGIN_BYTES: u64 = 256 * 1024 * 1024;

/// An asset and where it goes, or `None` when config.toml points that file
/// somewhere else (then it is never downloaded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub asset: Asset,
    pub dest: Option<PathBuf>,
}

impl Target {
    pub fn new(asset: Asset, dest: Option<PathBuf>) -> Self {
        Self { asset, dest }
    }
}

/// The app's three files, given their destinations (`None` = overridden).
pub fn app_targets(
    zenz: Option<PathBuf>,
    proofread: Option<PathBuf>,
    sudachi_dict: Option<PathBuf>,
) -> Vec<Target> {
    let [zenz_asset, proofread_asset, dict_asset] = APP_ASSETS;
    vec![
        Target::new(zenz_asset, zenz),
        Target::new(proofread_asset, proofread),
        Target::new(dict_asset, sudachi_dict),
    ]
}

/// A planned file: the asset and its destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub asset: Asset,
    pub dest: PathBuf,
}

/// What a job does. `needed` is in target order; `all` also holds the files
/// already in place (their stale `.part` files are cleaned too).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plan {
    needed: Vec<Item>,
    all: Vec<Item>,
}

impl Plan {
    pub fn needed(&self) -> &[Item] {
        &self.needed
    }

    pub fn all(&self) -> &[Item] {
        &self.all
    }

    pub fn needed_ids(&self) -> Vec<AssetId> {
        self.needed.iter().map(|item| item.asset.id).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.needed.is_empty()
    }

    /// Bytes to download over the network (the size shown to the user).
    pub fn download_bytes(&self) -> u64 {
        self.needed.iter().map(|item| item.asset.size).sum()
    }

    /// Bytes the job moves in all: the downloads plus each zip's extracted
    /// file. The progress total (`Snapshot::overall_total`).
    pub fn work_bytes(&self) -> u64 {
        self.download_bytes() + self.extracted_bytes()
    }

    fn extracted_bytes(&self) -> u64 {
        self.needed
            .iter()
            .filter_map(|item| item.asset.zip_entry.map(|entry| entry.size))
            .sum()
    }

    /// Free space the job needs at its peak: every download, the extracted
    /// file of each zip (the zip is removed only after extraction), and the
    /// margin. Zero when nothing is needed.
    pub fn peak_disk_bytes(&self) -> u64 {
        if self.needed.is_empty() {
            return 0;
        }
        self.work_bytes() + DISK_MARGIN_BYTES
    }
}

/// Decides from each destination's existence and size.
pub fn plan(targets: &[Target]) -> Plan {
    let all: Vec<Item> = targets
        .iter()
        .filter_map(|target| {
            target.dest.as_ref().map(|dest| Item {
                asset: target.asset,
                dest: dest.clone(),
            })
        })
        .collect();
    let needed = all
        .iter()
        .filter(|item| is_needed(&item.asset, &item.dest))
        .cloned()
        .collect();
    Plan { needed, all }
}

/// What is at a destination (the path itself, links not followed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Found {
    Missing,
    File {
        len: u64,
    },
    /// A symlink; `len` is its target's size when that is a regular file.
    Symlink {
        len: Option<u64>,
    },
    /// A folder, a FIFO, or anything else that is not a file.
    Other,
    /// Looking failed for another reason than "not there" (e.g. no
    /// permission on a parent folder).
    Unreadable,
}

pub(super) fn found(path: &Path) -> Found {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Found::Symlink {
            len: std::fs::metadata(path)
                .ok()
                .filter(|target| target.is_file())
                .map(|target| target.len()),
        },
        Ok(meta) if meta.is_file() => Found::File { len: meta.len() },
        Ok(_) => Found::Other,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Found::Missing,
        Err(_) => Found::Unreadable,
    }
}

/// Needed unless a regular file of the final size is there. A symlink to
/// such a file counts as present (someone placed the file on purpose); any
/// other symlink, something that is not a file, or a path that cannot be
/// looked at is needed, and the job then refuses it.
fn is_needed(asset: &Asset, dest: &Path) -> bool {
    let present = match found(dest) {
        Found::File { len } | Found::Symlink { len: Some(len) } => len == asset.final_size(),
        Found::Missing | Found::Symlink { len: None } | Found::Other | Found::Unreadable => false,
    };
    !present
}
