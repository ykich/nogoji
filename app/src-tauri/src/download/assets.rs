//! What the first run downloads: the two models and the dictionary.
//!
//! The URLs pin a commit (Hugging Face) or a release (GitHub), and the size
//! and SHA-256 of every file are fixed here. The hash is the trust anchor:
//! redirects may go to any HTTPS host, and a file is kept only if its bytes
//! hash to the value below.

use serde::Serialize;

use crate::config::{DEFAULT_Q_MODEL, DEFAULT_SUDACHI_DICT, DEFAULT_ZENZ_MODEL};

/// Which file. Also the name the log and the window use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AssetId {
    Zenz,
    Proofread,
    SudachiDict,
}

impl AssetId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Zenz => "zenz",
            Self::Proofread => "proofread",
            Self::SudachiDict => "sudachi-dict",
        }
    }
}

/// One file inside a downloaded zip, extracted to the asset's destination.
/// `name` is only compared with the archive's entry names; it is never used
/// as a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZipEntry {
    /// The zip's file name next to the destination while it is used. Removed
    /// after extraction and at every job start.
    pub zip_file_name: &'static str,
    pub name: &'static str,
    /// The entry's uncompressed size.
    pub size: u64,
    pub sha256: &'static str,
}

/// A file to fetch. `size` and `sha256` describe the bytes downloaded from
/// `url` (for a zip, the zip itself; `zip_entry` then describes the file
/// saved at the destination).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asset {
    pub id: AssetId,
    pub url: &'static str,
    pub size: u64,
    /// Lowercase hex.
    pub sha256: &'static str,
    /// The default file name under the models folder.
    pub file_name: &'static str,
    pub zip_entry: Option<ZipEntry>,
}

impl Asset {
    /// Bytes on disk once it is in place.
    pub fn final_size(&self) -> u64 {
        self.zip_entry.map_or(self.size, |entry| entry.size)
    }
}

pub const ZENZ: Asset = Asset {
    id: AssetId::Zenz,
    url: "https://huggingface.co/Miwa-Keita/zenz-v3.2-small-gguf/resolve/ef3e66e3665fe6a19598e6578e9b88a994b647fd/ggml-model-Q5_K_M.gguf",
    size: 73_871_936,
    sha256: "29c223d4c23327b80fd13ebb5ab2555057a46317997d5da391584ffbef0db673",
    file_name: DEFAULT_ZENZ_MODEL,
    zip_entry: None,
};

pub const PROOFREAD: Asset = Asset {
    id: AssetId::Proofread,
    url: "https://huggingface.co/ykich/nogoji-proofread-gguf/resolve/a84529cb050c5de61fbb41f55face988ce4a85a9/nogoji-proofread-v1-Q8_0.gguf",
    size: 1_498_332_544,
    sha256: "985e327c735b488c71afd94a6db370e9bdec1c850ed46db89ff99bd78785fa20",
    file_name: DEFAULT_Q_MODEL,
    zip_entry: None,
};

pub const SUDACHI_DICT: Asset = Asset {
    id: AssetId::SudachiDict,
    url: "https://github.com/WorksApplications/SudachiDict/releases/download/v20261015/sudachi-dictionary-20261015-core.zip",
    size: 76_937_904,
    sha256: "5cf5cb7f1ea943a988e2fb5d285a9a8b3538861faefa7a2604c2cd18c387f503",
    file_name: DEFAULT_SUDACHI_DICT,
    zip_entry: Some(ZipEntry {
        // A name only nogoji writes: the job removes it at every start, so it
        // must not be a file someone downloaded by hand.
        zip_file_name: "system.dic.zip",
        name: "sudachi-dictionary-20261015/system_core.dic",
        size: 202_236_003,
        sha256: "e815659f6ad6f6118725103d47d317d660276ff3a15f668f8fc123ec3c4e6646",
    }),
};

/// In download order (smallest model first, so the start is quick to see).
pub const APP_ASSETS: [Asset; 3] = [ZENZ, PROOFREAD, SUDACHI_DICT];
