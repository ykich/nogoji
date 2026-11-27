//! The dictionary: a verified zip, one named entry extracted, zip removed.

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use std::sync::{Arc, Mutex};

use super::fake::FakeTransport;
use super::support::{one, plenty, run_with, zip_asset, FakeClock, TempDir};
use crate::download::assets::Asset;
use crate::download::error::DownloadError;
use crate::download::job::{finish_zip, run, JobEnv};
use crate::download::progress::{JobControl, JobState, Snapshot, Stage};

const ENTRY: &str = "sudachi-dictionary-20261015/system_core.dic";
const DICT: &[u8] = b"the dictionary bytes, repeated: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, bytes) in entries {
        writer.start_file(*name, options).expect("start");
        writer.write_all(bytes).expect("write");
    }
    writer.finish().expect("finish").into_inner()
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("list")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

struct Setup {
    dir: TempDir,
    models: PathBuf,
    dest: PathBuf,
}

fn setup(name: &str) -> Setup {
    let dir = TempDir::new(name);
    let models = dir.join("models");
    let dest = models.join("system.dic");
    Setup { dir, models, dest }
}

#[test]
fn only_the_named_entry_is_extracted_and_the_zip_is_removed() {
    let s = setup("zip-ok");
    let zip = zip_of(&[
        ("README.md", b"readme"),
        ("../system.dic", b"escape"),
        ("system.dic", b"decoy"),
        (ENTRY, DICT),
    ]);
    let asset = zip_asset(&zip, ENTRY, DICT);
    let transport = FakeTransport::new().serve(asset.url, &zip);
    let (result, control) = run_with(&one(asset, &s.dest), &transport);
    result.expect("extracted");
    assert_eq!(std::fs::read(&s.dest).expect("read"), DICT);
    assert_eq!(files_in(&s.models), ["system.dic"]);
    assert_eq!(files_in(&s.dir.0), ["models"]);
    let snapshot = control.snapshot();
    assert_eq!(snapshot.stage, Some(Stage::Extracting));
    assert_eq!(snapshot.asset_done, DICT.len() as u64);
    // Overall counts the download and the extraction.
    assert_eq!(snapshot.overall_done, (zip.len() + DICT.len()) as u64);
    assert_eq!(snapshot.overall_total, snapshot.overall_done);
}

/// Runs the zip job over an existing `system.dic`; the old file must stay
/// and only it may be left in the folder.
fn fails_and_keeps_old(name: &str, zip: &[u8], asset: Asset) -> DownloadError {
    let s = setup(name);
    std::fs::create_dir(&s.models).expect("mkdir");
    std::fs::write(&s.dest, b"old").expect("seed");
    let transport = FakeTransport::new().serve(asset.url, zip);
    let error = run_with(&one(asset, &s.dest), &transport)
        .0
        .expect_err("refused");
    assert_eq!(std::fs::read(&s.dest).expect("read"), b"old");
    assert_eq!(files_in(&s.models), ["system.dic"]);
    error
}

#[test]
fn a_zip_without_the_entry_is_refused() {
    let zip = zip_of(&[("system_core.dic", DICT)]);
    let asset = zip_asset(&zip, ENTRY, DICT);
    let error = fails_and_keeps_old("zip-missing", &zip, asset);
    assert_eq!(error, DownloadError::ZipEntryMissing);
}

#[test]
fn an_entry_whose_declared_size_differs_is_refused_before_extraction() {
    let zip = zip_of(&[(ENTRY, DICT)]);
    let mut asset = zip_asset(&zip, ENTRY, DICT);
    if let Some(entry) = asset.zip_entry.as_mut() {
        entry.size += 1;
    }
    let error = fails_and_keeps_old("zip-size", &zip, asset);
    assert_eq!(
        error,
        DownloadError::ZipEntrySize {
            expected: DICT.len() as u64 + 1,
            actual: DICT.len() as u64
        }
    );
}

#[test]
fn an_entry_that_does_not_hash_to_the_expected_value_is_refused() {
    let other = b"another dictionary, same length: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    assert_eq!(other.len(), DICT.len());
    let zip = zip_of(&[(ENTRY, other)]);
    let asset = zip_asset(&zip, ENTRY, DICT);
    let error = fails_and_keeps_old("zip-hash", &zip, asset);
    assert_eq!(error, DownloadError::HashMismatch);
}

#[test]
fn a_zip_that_does_not_hash_to_the_expected_value_is_not_opened() {
    let zip = zip_of(&[(ENTRY, DICT)]);
    let asset = zip_asset(b"some other zip", ENTRY, DICT);
    let mut tampered = zip_asset(&zip, ENTRY, DICT);
    tampered.sha256 = asset.sha256;
    let error = fails_and_keeps_old("zip-tampered", &zip, tampered);
    assert_eq!(error, DownloadError::HashMismatch);
}

#[test]
fn a_leftover_zip_is_removed_when_a_job_starts() {
    let s = setup("zip-leftover");
    std::fs::create_dir(&s.models).expect("mkdir");
    std::fs::write(&s.dest, DICT).expect("in place");
    std::fs::write(s.models.join("dict.zip"), b"old zip").expect("zip");
    std::fs::write(s.models.join("dict.zip.part"), b"old part").expect("part");
    let zip = zip_of(&[(ENTRY, DICT)]);
    let plan = one(zip_asset(&zip, ENTRY, DICT), &s.dest);
    assert!(plan.is_empty());
    run_with(&plan, &FakeTransport::new())
        .0
        .expect("nothing to do");
    assert_eq!(files_in(&s.models), ["system.dic"]);
}

/// An entry several read buffers long, so extraction reports progress more
/// than once.
fn big_dict() -> Vec<u8> {
    (0..300 * 1024).map(|index| (index % 251) as u8).collect()
}

fn run_observed(
    name: &str,
    on_update: impl Fn(&JobControl, &Snapshot) + Send + Sync + 'static,
) -> (Setup, Vec<u8>, Result<(), DownloadError>, Vec<Snapshot>) {
    let s = setup(name);
    let dict = big_dict();
    let zip = zip_of(&[(ENTRY, &dict)]);
    let asset = zip_asset(&zip, ENTRY, &dict);
    let transport = FakeTransport::new().serve(asset.url, &zip);
    let control = JobControl::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let observed = control.clone();
    control.observe(move |snapshot| {
        log.lock().expect("log").push(*snapshot);
        on_update(&observed, snapshot);
    });
    let clock = FakeClock::default();
    let env = JobEnv {
        transport: &transport,
        free_space: &plenty,
        clock: &clock,
        control: &control,
    };
    let result = run(&one(asset, &s.dest), &env);
    let seen = seen.lock().expect("seen").clone();
    (s, zip, result, seen)
}

#[test]
fn extraction_reports_progress_and_overall_never_goes_back() {
    let (_s, zip, result, seen) = run_observed("zip-progress", |_, _| {});
    result.expect("extracted");
    let total = (zip.len() + big_dict().len()) as u64;
    let extracting: Vec<&Snapshot> = seen
        .iter()
        .filter(|snapshot| snapshot.stage == Some(Stage::Extracting) && snapshot.asset_done > 0)
        .collect();
    assert!(extracting.len() >= 2, "{}", extracting.len());
    assert!(extracting
        .iter()
        .all(|snapshot| snapshot.asset_total == big_dict().len() as u64));
    let running = seen
        .iter()
        .filter(|snapshot| snapshot.state == JobState::Running);
    let mut last = 0;
    for snapshot in running {
        assert_eq!(snapshot.overall_total, total);
        assert!(snapshot.overall_done >= last);
        last = snapshot.overall_done;
    }
    assert_eq!(last, total);
}

#[test]
fn cancel_during_extraction_leaves_no_dictionary_and_no_zip() {
    let (s, _, result, seen) = run_observed("zip-cancel", |control, snapshot| {
        if snapshot.stage == Some(Stage::Extracting) && snapshot.asset_done > 0 {
            control.cancel();
        }
    });
    assert_eq!(result, Err(DownloadError::Cancelled));
    assert_eq!(
        seen.last().map(|snapshot| snapshot.state),
        Some(JobState::Cancelled)
    );
    assert!(files_in(&s.models).is_empty(), "{:?}", files_in(&s.models));
}

#[test]
fn a_zip_that_cannot_be_removed_is_logged_and_does_not_change_the_outcome() {
    let dir = TempDir::new("zip-remove");
    // A non-empty folder at the zip's path: removing it as a file fails.
    let stuck = dir.join("system.dic.zip");
    std::fs::create_dir(&stuck).expect("mkdir");
    std::fs::write(stuck.join("inside"), b"x").expect("fill");
    assert_eq!(finish_zip(&stuck, Ok(())), Ok(()));
    assert_eq!(
        finish_zip(&stuck, Err(DownloadError::HashMismatch)),
        Err(DownloadError::HashMismatch)
    );
    assert!(stuck.exists());
}
