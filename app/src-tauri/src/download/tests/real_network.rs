//! The one test that uses the network: the real transport and job against
//! the pinned URLs in `assets.rs`, for the two small assets only (zenz,
//! about 74 MB, and the SudachiDict zip, about 77 MB, from which
//! `system.dic` is extracted). The 1.5 GB proofreading model is left out.
//!
//! Ignored by default. Run it by hand, from app/src-tauri:
//!
//! ```sh
//! cargo test -q real_network -- --ignored --nocapture
//! ```
//!
//! It downloads about 151 MB into a fresh folder under the system temp dir
//! and removes the folder at the end, pass or fail.

use std::path::Path;

use super::support::{part, spawn_lock, TempDir};
use crate::download::assets::{Asset, SUDACHI_DICT, ZENZ};
use crate::download::job;
use crate::download::plan::{plan, Target};
use crate::download::progress::JobState;

fn target(asset: Asset, models: &Path) -> Target {
    Target::new(asset, Some(models.join(asset.file_name)))
}

fn len(path: &Path) -> u64 {
    std::fs::metadata(path)
        .unwrap_or_else(|error| panic!("{} is missing: {error}", path.display()))
        .len()
}

/// The names left in the folder, sorted.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("read the models folder")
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

#[test]
#[ignore = "downloads about 151 MB from Hugging Face and GitHub"]
fn real_network_fetches_the_small_assets_into_place() {
    let _one_job = spawn_lock();
    let dir = TempDir::new("real-network");
    let models = dir.join("models");
    // A subset of the app's targets: the plan API takes any list.
    let planned = plan(&[target(ZENZ, &models), target(SUDACHI_DICT, &models)]);
    assert_eq!(planned.needed().len(), 2, "both files are missing at first");
    let work_bytes = planned.work_bytes();

    let handle = job::start(planned).expect("job started");
    let control = handle.control.clone();
    let outcome = handle.join();
    let snapshot = control.snapshot();

    assert_eq!(outcome, Ok(()), "the job ended with an error");
    assert_eq!(snapshot.state, JobState::Done);
    assert_eq!(snapshot.error, None);
    assert_eq!(snapshot.overall_total, work_bytes);
    assert_eq!(snapshot.overall_done, work_bytes);

    // The job checked each file's SHA-256 before moving it into place.
    let zenz = models.join(ZENZ.file_name);
    let dictionary = models.join(SUDACHI_DICT.file_name);
    assert_eq!(len(&zenz), ZENZ.size);
    assert_eq!(len(&dictionary), SUDACHI_DICT.final_size());

    // No `.part` file and no zip is left: only the two files.
    assert!(!part(&zenz).exists());
    assert!(!part(&dictionary).exists());
    let mut expected = vec![ZENZ.file_name.to_owned(), SUDACHI_DICT.file_name.to_owned()];
    expected.sort();
    assert_eq!(names(&models), expected);

    // A second plan over the same folder has nothing left to fetch.
    assert!(plan(&[target(ZENZ, &models), target(SUDACHI_DICT, &models)]).is_empty());
}
