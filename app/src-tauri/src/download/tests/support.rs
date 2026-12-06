//! Shared helpers: a temp folder and small made-up assets.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::fake::FakeTransport;
use crate::download::assets::{Asset, AssetId, ZipEntry};
use crate::download::clock::Clock;
use crate::download::error::DownloadError;
use crate::download::job::{run, JobEnv};
use crate::download::plan::{plan, Plan, Target};
use crate::download::progress::JobControl;

/// Creates `path` as a private folder, whatever the umask (002 would leave
/// it 775 and the folder-chain check would refuse the job).
pub fn private_dir(path: &Path) {
    std::fs::create_dir(path).expect("mkdir");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .expect("make private");
    }
}

/// A fresh folder under the system temp dir, removed on drop.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "nogoji-download-test-{name}-{}",
            std::process::id()
        ));
        if path.exists() {
            std::fs::remove_dir_all(&path).expect("clean old test dir");
        }
        std::fs::create_dir_all(&path).expect("create test dir");
        // Private whatever the umask (002 would leave it 775), or the
        // folder-chain check refuses every job here.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
                .expect("make test dir private");
        }
        Self(path)
    }

    pub fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // Best effort; a leftover temp dir is harmless.
        let _ignored = std::fs::remove_dir_all(&self.0);
    }
}

pub fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

pub fn sha256_hex(bytes: &[u8]) -> &'static str {
    let digest = Sha256::digest(bytes);
    leak(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// An asset whose download is exactly `body`.
pub fn plain_asset(id: AssetId, body: &[u8]) -> Asset {
    Asset {
        id,
        url: leak(format!("https://example.test/{}?sig=secret", id.as_str())),
        size: body.len() as u64,
        sha256: sha256_hex(body),
        file_name: id.as_str(),
        zip_entry: None,
    }
}

/// An asset whose download is `zip` and whose saved file is `entry` in it.
pub fn zip_asset(zip: &[u8], entry_name: &'static str, entry: &[u8]) -> Asset {
    Asset {
        zip_entry: Some(ZipEntry {
            zip_file_name: "dict.zip",
            name: entry_name,
            size: entry.len() as u64,
            sha256: sha256_hex(entry),
        }),
        ..plain_asset(AssetId::SudachiDict, zip)
    }
}

pub fn write(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).expect("write");
}

/// A clock the test moves by hand (the reader hooks advance it).
#[derive(Debug, Default)]
pub struct FakeClock(Mutex<Duration>);

impl FakeClock {
    pub fn advance(&self, by: Duration) {
        *self.0.lock().expect("clock") += by;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        *self.0.lock().expect("clock")
    }
}

/// Free space for jobs that must not stop on it.
pub fn plenty(_: &Path) -> std::io::Result<u64> {
    Ok(u64::MAX)
}

/// Runs `plan` on this thread with a fake clock that never moves.
pub fn run_with(plan: &Plan, transport: &FakeTransport) -> (Result<(), DownloadError>, JobControl) {
    let control = JobControl::new();
    let clock = FakeClock::default();
    let env = JobEnv {
        transport,
        free_space: &plenty,
        clock: &clock,
        control: &control,
    };
    (run(plan, &env), control)
}

pub fn one(asset: Asset, dest: &Path) -> Plan {
    plan(&[Target::new(asset, Some(dest.to_path_buf()))])
}

pub fn part(dest: &Path) -> PathBuf {
    let mut name = dest.as_os_str().to_owned();
    name.push(".part");
    name.into()
}

/// Every test that starts a job thread (`spawn`, `start`) holds this for its
/// whole run. The module allows one job per process (a static guard), and
/// cargo runs tests in parallel threads of one process, so without it two
/// such tests would refuse each other with `already-running`. Poisoning is
/// ignored: a failed test must not fail the others.
pub fn spawn_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}
