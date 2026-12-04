//! Fetching plain files: the happy path, the size and hash checks, cancel,
//! progress, the throughput watchdog and a full disk.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::fake::{FakeTransport, Reply};
use super::support::{one, part, plain_asset, plenty, run_with, FakeClock, TempDir};
use crate::download::assets::{Asset, AssetId};
use crate::download::error::{DownloadError, NetworkCause};
use crate::download::fetch::{copy_verified, Expected, Streaming};
use crate::download::job::{run, JobEnv};
use crate::download::plan::{plan, Target};
use crate::download::progress::{JobControl, JobState, Stage};

#[test]
fn a_file_is_downloaded_into_place() {
    let dir = TempDir::new("job-plain");
    let body = b"zenz model bytes";
    let asset = plain_asset(AssetId::Zenz, body);
    let dest = dir.join("models").join("zenz.gguf");
    let transport = FakeTransport::new().serve(asset.url, body);
    let (result, control) = run_with(&one(asset, &dest), &transport);
    result.expect("downloaded");
    assert_eq!(std::fs::read(&dest).expect("read"), body);
    assert!(!part(&dest).exists());
    let snapshot = control.snapshot();
    assert_eq!(snapshot.state, JobState::Done);
    assert_eq!(snapshot.overall_done, body.len() as u64);
    assert_eq!(snapshot.overall_total, body.len() as u64);
    assert_eq!(snapshot.error, None);
}

/// Runs one asset whose server sends `reply`, over an existing destination
/// holding `old`. Returns the error; the destination must still hold `old`
/// and no `.part` may be left.
fn fails_and_keeps_old(name: &str, asset: Asset, reply: Reply) -> DownloadError {
    let dir = TempDir::new(name);
    let dest = dir.join("zenz.gguf");
    std::fs::write(&dest, b"old").expect("seed");
    let transport = FakeTransport::new().reply(asset.url, Ok(reply));
    let (result, control) = run_with(&one(asset, &dest), &transport);
    let error = result.expect_err("refused");
    assert_eq!(std::fs::read(&dest).expect("read"), b"old");
    assert!(!part(&dest).exists());
    let snapshot = control.snapshot();
    assert_eq!(snapshot.state, JobState::Failed);
    assert_eq!(snapshot.error, Some(error));
    error
}

#[test]
fn a_content_length_other_than_the_expected_size_is_refused() {
    let body = b"twelve bytes";
    let mut reply = Reply::body(body, 4);
    reply.content_length = Some(13);
    let error = fails_and_keeps_old("job-length", plain_asset(AssetId::Zenz, body), reply);
    assert_eq!(
        error,
        DownloadError::SizeMismatch {
            expected: 12,
            actual: 13
        }
    );
}

#[test]
fn one_byte_over_the_expected_size_is_cut_off_wherever_the_chunks_end() {
    let asset = plain_asset(AssetId::Zenz, b"twelve bytes");
    // 4 + 4 + 4 + 1: the extra byte is a chunk of its own.
    let mut reply = Reply::body(b"twelve bytes!", 4);
    reply.content_length = None;
    let error = fails_and_keeps_old("job-long-own", asset, reply);
    assert_eq!(error, DownloadError::TooLarge { max: 12 });
    // 5 + 5 + 3: the extra byte is inside the last chunk.
    let mut reply = Reply::body(b"twelve bytes!", 5);
    reply.content_length = None;
    let error = fails_and_keeps_old("job-long-inside", asset, reply);
    assert_eq!(error, DownloadError::TooLarge { max: 12 });
}

#[test]
fn a_body_that_ends_short_is_refused() {
    let asset = plain_asset(AssetId::Zenz, b"twelve bytes");
    let mut reply = Reply::body(b"twelve", 4);
    reply.content_length = None;
    let error = fails_and_keeps_old("job-short", asset, reply);
    assert_eq!(
        error,
        DownloadError::SizeMismatch {
            expected: 12,
            actual: 6
        }
    );
}

#[test]
fn a_body_that_ends_short_of_a_correct_content_length_is_refused() {
    let asset = plain_asset(AssetId::Zenz, b"twelve bytes");
    let mut reply = Reply::body(b"twelve", 4);
    reply.content_length = Some(12);
    let error = fails_and_keeps_old("job-short-length", asset, reply);
    assert_eq!(
        error,
        DownloadError::SizeMismatch {
            expected: 12,
            actual: 6
        }
    );
}

#[test]
fn bytes_that_do_not_hash_to_the_expected_value_are_refused() {
    let asset = plain_asset(AssetId::Zenz, b"twelve bytes");
    let error = fails_and_keeps_old("job-hash", asset, Reply::body(b"TWELVE BYTES", 4));
    assert_eq!(error, DownloadError::HashMismatch);
}

#[test]
fn a_connection_dropped_mid_body_is_a_network_error() {
    let body = b"twelve bytes";
    let mut reply = Reply::body(body, 4);
    reply.fail_after = Some(1);
    let error = fails_and_keeps_old("job-reset", plain_asset(AssetId::Zenz, body), reply);
    assert_eq!(
        error,
        DownloadError::Network {
            cause: NetworkCause::Read
        }
    );
}

#[test]
fn an_http_error_stops_the_job_before_later_files() {
    let dir = TempDir::new("job-status");
    let zenz = plain_asset(AssetId::Zenz, b"zenz");
    let q = plain_asset(AssetId::Proofread, b"proofread");
    let transport = FakeTransport::new()
        .reply(zenz.url, Err(DownloadError::HttpStatus { status: 403 }))
        .serve(q.url, b"proofread");
    let plan = plan(&[
        Target::new(zenz, Some(dir.join("zenz"))),
        Target::new(q, Some(dir.join("q"))),
    ]);
    let (result, control) = run_with(&plan, &transport);
    assert_eq!(result, Err(DownloadError::HttpStatus { status: 403 }));
    assert_eq!(transport.requests(), [zenz.url]);
    assert_eq!(control.snapshot().asset, Some(AssetId::Zenz));
    assert!(!dir.join("q").exists());
}

fn run_two(
    name: &str,
    q_reply: Reply,
    control: &JobControl,
) -> (TempDir, FakeTransport, Result<(), DownloadError>) {
    let dir = TempDir::new(name);
    let zenz = plain_asset(AssetId::Zenz, b"zenz model");
    let q = plain_asset(AssetId::Proofread, b"proofread model");
    let transport = FakeTransport::new()
        .serve(zenz.url, b"zenz model")
        .reply(q.url, Ok(q_reply));
    let targets = [
        Target::new(zenz, Some(dir.join("zenz"))),
        Target::new(q, Some(dir.join("q"))),
    ];
    let clock = FakeClock::default();
    let env = JobEnv {
        transport: &transport,
        free_space: &plenty,
        clock: &clock,
        control,
    };
    let result = run(&plan(&targets), &env);
    (dir, transport, result)
}

fn cancel_when(served_at: usize, control: &JobControl) -> Reply {
    let canceller = control.clone();
    let mut reply = Reply::body(b"proofread model", 4);
    reply.hook = Some(Box::new(move |served| {
        if served == served_at {
            canceller.cancel();
        }
    }));
    reply
}

#[test]
fn cancel_stops_between_chunks_and_keeps_the_files_that_finished() {
    let control = JobControl::new();
    let reply = cancel_when(2, &control);
    let (dir, _, result) = run_two("job-cancel", reply, &control);
    assert_eq!(result, Err(DownloadError::Cancelled));
    assert_eq!(
        std::fs::read(dir.join("zenz")).expect("kept"),
        b"zenz model"
    );
    assert!(!dir.join("q").exists());
    assert!(!part(&dir.join("q")).exists());
    // Cancelled is its own state, with no error.
    let snapshot = control.snapshot();
    assert_eq!(snapshot.state, JobState::Cancelled);
    assert_eq!(snapshot.error, None);
    // The next job fetches only what is still missing.
    let zenz = plain_asset(AssetId::Zenz, b"zenz model");
    let q = plain_asset(AssetId::Proofread, b"proofread model");
    let targets = [
        Target::new(zenz, Some(dir.join("zenz"))),
        Target::new(q, Some(dir.join("q"))),
    ];
    assert_eq!(plan(&targets).needed_ids(), [AssetId::Proofread]);
}

#[test]
fn cancel_after_the_last_chunk_still_stops_before_the_rename() {
    let control = JobControl::new();
    // 15 bytes in chunks of 4: the read after the 4th chunk is the end.
    let reply = cancel_when(4, &control);
    let (dir, _, result) = run_two("job-cancel-end", reply, &control);
    assert_eq!(result, Err(DownloadError::Cancelled));
    assert!(!dir.join("q").exists());
    assert!(!part(&dir.join("q")).exists());
}

#[test]
fn a_job_cancelled_before_it_starts_touches_nothing() {
    let dir = TempDir::new("job-cancel-first");
    let zenz = plain_asset(AssetId::Zenz, b"zenz model");
    let q = plain_asset(AssetId::Proofread, b"proofread model");
    let models = dir.join("models");
    let stale = part(&dir.join("q"));
    std::fs::write(&stale, b"stale").expect("stale part");
    let transport = FakeTransport::new()
        .serve(zenz.url, b"zenz model")
        .serve(q.url, b"proofread model");
    let control = JobControl::new();
    control.cancel();
    let clock = FakeClock::default();
    let env = JobEnv {
        transport: &transport,
        free_space: &plenty,
        clock: &clock,
        control: &control,
    };
    let plan = plan(&[
        Target::new(zenz, Some(models.join("zenz"))),
        Target::new(q, Some(dir.join("q"))),
    ]);
    assert_eq!(run(&plan, &env), Err(DownloadError::Cancelled));
    assert!(transport.requests().is_empty());
    // No folder made and no leftover removed.
    assert!(!models.exists());
    assert!(stale.exists());
    assert_eq!(control.snapshot().state, JobState::Cancelled);
}

#[test]
fn progress_can_be_polled_while_the_body_streams() {
    let control = JobControl::new();
    let poller = control.clone();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let mut reply = Reply::body(b"proofread model", 4);
    reply.hook = Some(Box::new(move |_| {
        log.lock().expect("log").push(poller.snapshot());
    }));
    let (_dir, _, result) = run_two("job-progress", reply, &control);
    result.expect("downloaded");
    let seen = seen.lock().expect("seen");
    let third = seen[2];
    assert_eq!(third.state, JobState::Running);
    assert_eq!(third.asset, Some(AssetId::Proofread));
    assert_eq!(third.stage, Some(Stage::Downloading));
    assert_eq!((third.asset_done, third.asset_total), (8, 15));
    assert_eq!((third.overall_done, third.overall_total), (10 + 8, 10 + 15));
}

/// A body of `chunks` chunks of `chunk` bytes, the clock moving `step`
/// before each read.
fn timed_run(name: &str, chunk: usize, chunks: usize, step: Duration) -> Result<(), DownloadError> {
    let dir = TempDir::new(name);
    let body = vec![b'x'; chunk * chunks];
    let asset = plain_asset(AssetId::Zenz, &body);
    let clock = Arc::new(FakeClock::default());
    let ticker = clock.clone();
    let mut reply = Reply::body(&body, chunk);
    reply.hook = Some(Box::new(move |_| ticker.advance(step)));
    let transport = FakeTransport::new().reply(asset.url, Ok(reply));
    let control = JobControl::new();
    let env = JobEnv {
        transport: &transport,
        free_space: &plenty,
        clock: clock.as_ref(),
        control: &control,
    };
    let dest = dir.join("zenz");
    let result = run(&one(asset, &dest), &env);
    assert_eq!(result.is_ok(), dest.exists());
    assert!(!part(&dest).exists());
    result
}

#[test]
fn a_body_that_trickles_below_the_minimum_rate_times_out() {
    // 4 bytes every 30 s: far below 4 KiB/s over 120 s.
    let result = timed_run("job-trickle", 4, 20, Duration::from_secs(30));
    assert_eq!(
        result,
        Err(DownloadError::Network {
            cause: NetworkCause::Timeout
        })
    );
}

#[test]
fn a_slow_but_steady_body_is_not_cut_off() {
    // 64 KiB every 10 s = 6.4 KiB/s, for 200 s.
    timed_run("job-steady", 64 * 1024, 20, Duration::from_secs(10)).expect("downloaded");
}

/// A writer that fails like a full volume.
struct FullDisk;

impl std::io::Write for FullDisk {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::from(std::io::ErrorKind::StorageFull))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_full_disk_while_writing_is_its_own_kind() {
    let control = JobControl::new();
    let mut on_bytes = |_: u64| {};
    let mut streaming = Streaming {
        control: &control,
        on_bytes: &mut on_bytes,
        watchdog: None,
    };
    let expected = Expected {
        size: 4,
        sha256: "",
    };
    let read_error = |_: std::io::Error| DownloadError::ZipInvalid;
    let result = copy_verified(
        &b"data"[..],
        &mut FullDisk,
        expected,
        &mut streaming,
        &read_error,
    );
    assert_eq!(result.err(), Some(DownloadError::DiskFull));
}

#[test]
fn no_space_while_creating_writing_or_syncing_is_disk_full() {
    use crate::download::error::IoOp;
    let no_space = [
        std::io::Error::from(std::io::ErrorKind::StorageFull),
        std::io::Error::from(std::io::ErrorKind::QuotaExceeded),
        #[cfg(unix)]
        std::io::Error::from_raw_os_error(libc::ENOSPC),
    ];
    for op in [IoOp::Create, IoOp::Write, IoOp::Sync] {
        for error in &no_space {
            let error = std::io::Error::from(error.kind());
            assert_eq!(DownloadError::of_write(op)(error), DownloadError::DiskFull);
        }
        let other = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert_eq!(DownloadError::of_write(op)(other), DownloadError::Io { op });
    }
}
