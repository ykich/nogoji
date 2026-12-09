//! What slice (c) reads: the serialized error and snapshot, the free-space
//! probe and the job thread (one at a time, panics reported).

use std::sync::{mpsc, Arc, Mutex};

use serde_json::json;

use super::fake::{FakeTransport, PanickingTransport, Reply};
use super::support::{part, plain_asset, plenty, spawn_lock, FakeClock, TempDir};
use crate::download::assets::AssetId;
use crate::download::error::{DownloadError, IoOp, UnsafeReason};
use crate::download::job::{spawn, spawn_with_control, start, JobHandle, Services};
use crate::download::plan::{plan, Plan, Target};
use crate::download::progress::{JobControl, JobState};
use crate::download::transport::Transport;
use crate::platform::os::fs::free_space;

#[test]
fn errors_serialize_with_a_kind_tag() {
    let cases = [
        (
            DownloadError::NotEnoughDisk {
                needed: 10,
                available: 3,
            },
            json!({"kind": "not-enough-disk", "needed": 10, "available": 3}),
        ),
        (DownloadError::Cancelled, json!({"kind": "cancelled"})),
        (
            DownloadError::UnsafeDestination {
                reason: UnsafeReason::Replaced,
            },
            json!({"kind": "unsafe-destination", "reason": "replaced"}),
        ),
        (
            DownloadError::UnsafeDestination {
                reason: UnsafeReason::FolderChain,
            },
            json!({"kind": "unsafe-destination", "reason": "folder-chain"}),
        ),
        (
            DownloadError::UnsafeDestination {
                reason: UnsafeReason::Synced,
            },
            json!({"kind": "unsafe-destination", "reason": "synced"}),
        ),
        (
            DownloadError::UnsafeDestination {
                reason: UnsafeReason::NoOwners,
            },
            json!({"kind": "unsafe-destination", "reason": "no-owners"}),
        ),
        (
            DownloadError::Io {
                op: IoOp::FreeSpace,
            },
            json!({"kind": "io", "op": "free-space"}),
        ),
        (DownloadError::DiskFull, json!({"kind": "disk-full"})),
        (
            DownloadError::UnsupportedFileSystem,
            json!({"kind": "unsupported-file-system"}),
        ),
        (
            DownloadError::AlreadyRunning,
            json!({"kind": "already-running"}),
        ),
        (DownloadError::Internal, json!({"kind": "internal"})),
    ];
    for (error, expected) in cases {
        assert_eq!(serde_json::to_value(error).expect("json"), expected);
        assert_eq!(expected["kind"], error.as_str());
    }
}

/// Windows says `Unsupported` for a volume without stable file ids
/// (FAT32, exFAT); that is its own reason, not a failed look.
#[test]
fn a_volume_that_cannot_tell_files_apart_is_its_own_reason() {
    let look = DownloadError::of_look(IoOp::Stat);
    assert_eq!(
        look(std::io::Error::from(std::io::ErrorKind::Unsupported)),
        DownloadError::UnsupportedFileSystem
    );
    assert_eq!(
        look(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
        DownloadError::Io { op: IoOp::Stat }
    );
}

#[test]
fn the_free_space_probe_reports_the_volume_of_a_folder() {
    let dir = TempDir::new("statfs");
    assert!(free_space(&dir.0).expect("statfs") > 0);
    assert_eq!(
        free_space(&dir.join("missing")).map_err(|error| error.kind()),
        Err(std::io::ErrorKind::NotFound)
    );
}

fn services(transport: impl Transport + 'static) -> Services {
    Services {
        transport: Box::new(transport),
        free_space: Box::new(plenty),
        clock: Box::new(FakeClock::default()),
    }
}

#[test]
fn a_spawned_job_can_be_polled_and_joined() {
    let _one_job = spawn_lock();
    let dir = TempDir::new("spawn");
    let asset = plain_asset(AssetId::Zenz, b"zenz model");
    let transport = FakeTransport::new().serve(asset.url, b"zenz model");
    let plan = plan(&[Target::new(asset, Some(dir.join("zenz")))]);
    let handle = spawn(plan, services(transport)).expect("thread");
    let control = handle.control.clone();
    assert_eq!(handle.join(), Ok(()));
    let snapshot = control.snapshot();
    assert_eq!(snapshot.state, JobState::Done);
    let polled = serde_json::to_value(snapshot).expect("json");
    assert_eq!(polled["state"], "done");
    assert_eq!(polled["asset"], "zenz");
    assert_eq!(polled["overall_done"], 10);
}

/// Lets a blocked fake read go on when dropped, so a failed assert cannot
/// leave the job thread (and the one-job slot) stuck for the other tests.
struct Release(Option<mpsc::Sender<()>>);

impl Release {
    fn now(&mut self) {
        if let Some(sender) = self.0.take() {
            // The job may have ended already; then nobody listens.
            let _ = sender.send(());
        }
    }
}

impl Drop for Release {
    fn drop(&mut self) {
        self.now();
    }
}

#[test]
fn a_second_job_is_refused_while_one_runs_and_the_handle_cancels() {
    let _one_job = spawn_lock();
    let dir = TempDir::new("spawn-twice");
    let asset = plain_asset(AssetId::Zenz, b"zenz model");
    let (sender, wait) = mpsc::channel::<()>();
    let mut release = Release(Some(sender));
    let mut reply = Reply::body(b"zenz model", 4);
    reply.hook = Some(Box::new(move |served| {
        if served == 0 {
            // Err: the test already dropped its side; carry on.
            let _ = wait.recv();
        }
    }));
    let transport = FakeTransport::new().reply(asset.url, Ok(reply));
    let plan = plan(&[Target::new(asset, Some(dir.join("zenz")))]);
    let first = spawn(plan.clone(), services(transport)).expect("thread");
    // Running before spawn returns: the window never sees NotStarted.
    assert_eq!(first.snapshot().state, JobState::Running);
    let second = spawn(Plan::default(), services(FakeTransport::new()));
    assert_eq!(second.err(), Some(DownloadError::AlreadyRunning));
    assert!(!first.is_finished());
    // Cancel through the handle, then let the blocked read go on.
    first.cancel();
    release.now();
    let control = first.control.clone();
    assert_eq!(first.join(), Err(DownloadError::Cancelled));
    assert_eq!(control.snapshot().state, JobState::Cancelled);
    assert!(!dir.join("zenz").exists());
    // Once it ended, a new job may start (with a fresh control).
    let again = spawn(Plan::default(), services(FakeTransport::new())).expect("thread");
    assert!(!again.control.is_cancelled());
    assert_eq!(again.join(), Ok(()));
}

#[test]
fn a_panic_in_the_job_thread_ends_failed_internal_and_frees_the_slot() {
    let _one_job = spawn_lock();
    let dir = TempDir::new("spawn-panic");
    let asset = plain_asset(AssetId::Zenz, b"zenz model");
    let plan = plan(&[Target::new(asset, Some(dir.join("zenz")))]);
    let handle = spawn(plan, services(PanickingTransport)).expect("thread");
    let control = handle.control.clone();
    assert_eq!(handle.join(), Err(DownloadError::Internal));
    let snapshot = control.snapshot();
    assert_eq!(snapshot.state, JobState::Failed);
    assert_eq!(snapshot.error, Some(DownloadError::Internal));
    let again = spawn(Plan::default(), services(FakeTransport::new())).expect("thread");
    assert_eq!(again.join(), Ok(()));
}

#[test]
fn a_panic_mid_download_leaves_no_part_file() {
    let _one_job = spawn_lock();
    let dir = TempDir::new("spawn-panic-part");
    let asset = plain_asset(AssetId::Zenz, b"zenz model");
    let dest = dir.join("zenz");
    let mut reply = Reply::body(b"zenz model", 4);
    reply.hook = Some(Box::new(|served| {
        if served == 1 {
            panic!("a bug while the body streams");
        }
    }));
    let transport = FakeTransport::new().reply(asset.url, Ok(reply));
    let plan = plan(&[Target::new(asset, Some(dest.clone()))]);
    let handle = spawn(plan, services(transport)).expect("thread");
    assert_eq!(handle.join(), Err(DownloadError::Internal));
    assert!(!part(&dest).exists());
    assert!(!dest.exists());
}

#[test]
fn a_start_right_after_a_terminal_snapshot_is_not_refused() {
    let _one_job = spawn_lock();
    let control = JobControl::new();
    let next: Arc<Mutex<Option<Result<JobHandle, DownloadError>>>> = Arc::default();
    let slot = next.clone();
    // Runs on the job thread the moment the final snapshot is published.
    control.observe(move |snapshot| {
        let terminal = matches!(
            snapshot.state,
            JobState::Done | JobState::Failed | JobState::Cancelled
        );
        let mut slot = slot.lock().expect("slot");
        if terminal && slot.is_none() {
            *slot = Some(spawn(Plan::default(), services(FakeTransport::new())));
        }
    });
    let handle = spawn_with_control(Plan::default(), services(FakeTransport::new()), control)
        .expect("thread");
    assert_eq!(handle.join(), Ok(()));
    let started = next.lock().expect("slot").take().expect("saw the end");
    assert_eq!(started.expect("not already-running").join(), Ok(()));
}

#[test]
fn the_real_job_with_nothing_to_fetch_ends_done_without_a_request() {
    let _one_job = spawn_lock();
    let handle = start(Plan::default()).expect("thread");
    let control = handle.control.clone();
    assert_eq!(handle.join(), Ok(()));
    assert_eq!(control.snapshot().state, JobState::Done);
}
