#[cfg(unix)]
use std::os::unix::fs::symlink;

use super::support::{plain_asset, write, TempDir};
use crate::download::assets::{AssetId, APP_ASSETS};
use crate::download::plan::{app_targets, plan, Target, DISK_MARGIN_BYTES};

#[test]
fn everything_is_fetched_when_nothing_is_there() {
    let dir = TempDir::new("plan-empty");
    let targets = app_targets(
        Some(dir.join("zenz.gguf")),
        Some(dir.join("q.gguf")),
        Some(dir.join("system.dic")),
    );
    let plan = plan(&targets);
    assert_eq!(
        plan.needed_ids(),
        [AssetId::Zenz, AssetId::Proofread, AssetId::SudachiDict]
    );
    let downloads: u64 = APP_ASSETS.iter().map(|asset| asset.size).sum();
    let dictionary = APP_ASSETS[2].zip_entry.map_or(0, |entry| entry.size);
    // The two models and the zip (not the extracted dictionary).
    assert_eq!(plan.download_bytes(), downloads);
    // Progress also counts the extraction.
    assert_eq!(plan.work_bytes(), downloads + dictionary);
    // Plus the extracted dictionary (the zip is still there) and the margin.
    assert_eq!(
        plan.peak_disk_bytes(),
        downloads + dictionary + DISK_MARGIN_BYTES
    );
}

#[test]
fn an_overridden_file_is_never_fetched() {
    let dir = TempDir::new("plan-override");
    let targets = app_targets(None, Some(dir.join("q.gguf")), None);
    let plan = plan(&targets);
    assert_eq!(plan.needed_ids(), [AssetId::Proofread]);
    assert_eq!(plan.download_bytes(), APP_ASSETS[1].size);
    assert_eq!(
        plan.peak_disk_bytes(),
        APP_ASSETS[1].size + DISK_MARGIN_BYTES
    );
}

#[test]
fn a_file_of_the_right_size_is_kept_and_any_other_size_is_fetched_again() {
    let dir = TempDir::new("plan-size");
    let zenz = plain_asset(AssetId::Zenz, b"zenz model");
    let q = plain_asset(AssetId::Proofread, b"proofread model");
    // Same size, other bytes: startup does not hash, so it counts as present.
    write(&dir.join("zenz"), b"ZENZ MODEL");
    write(&dir.join("q"), b"short");
    let targets = [
        Target::new(zenz, Some(dir.join("zenz"))),
        Target::new(q, Some(dir.join("q"))),
    ];
    let plan = plan(&targets);
    assert_eq!(plan.needed_ids(), [AssetId::Proofread]);
    assert!(!plan.is_empty());
}

#[test]
fn nothing_is_needed_when_every_file_is_in_place() {
    let dir = TempDir::new("plan-done");
    let zenz = plain_asset(AssetId::Zenz, b"zenz model");
    write(&dir.join("zenz"), b"zenz model");
    let plan = plan(&[Target::new(zenz, Some(dir.join("zenz")))]);
    assert!(plan.is_empty());
    assert_eq!(plan.download_bytes(), 0);
    assert_eq!(plan.peak_disk_bytes(), 0);
}

#[cfg(unix)]
#[test]
fn a_symlink_to_a_file_of_the_right_size_counts_as_present() {
    let dir = TempDir::new("plan-link");
    let zenz = plain_asset(AssetId::Zenz, b"zenz model");
    write(&dir.join("elsewhere"), b"zenz model");
    symlink(dir.join("elsewhere"), dir.join("zenz")).expect("link");
    symlink(dir.join("gone"), dir.join("dangling")).expect("link");
    std::fs::create_dir(dir.join("folder")).expect("mkdir");
    let q = plain_asset(AssetId::Proofread, b"proofread model");
    let dict = plain_asset(AssetId::SudachiDict, b"dictionary");
    let targets = [
        Target::new(zenz, Some(dir.join("zenz"))),
        Target::new(q, Some(dir.join("dangling"))),
        Target::new(dict, Some(dir.join("folder"))),
    ];
    // A dangling link and a folder are needed; the job then refuses them.
    assert_eq!(
        plan(&targets).needed_ids(),
        [AssetId::Proofread, AssetId::SudachiDict]
    );
}

/// Windows: a file symlink needs Developer Mode, so this part is skipped
/// without it; a junction to a folder and a plain folder are always tested.
#[cfg(windows)]
#[test]
fn a_symlink_to_a_file_of_the_right_size_counts_as_present() {
    use crate::platform::os::fs::testing::{junction, symlink_file};
    let dir = TempDir::new("win-plan-link");
    let zenz = plain_asset(AssetId::Zenz, b"zenz model");
    write(&dir.join("elsewhere"), b"zenz model");
    let linked = symlink_file(&dir.join("zenz"), &dir.join("elsewhere"));
    std::fs::create_dir(dir.join("target")).expect("mkdir");
    junction(&dir.join("junction"), &dir.join("target"));
    std::fs::create_dir(dir.join("folder")).expect("mkdir");
    let q = plain_asset(AssetId::Proofread, b"proofread model");
    let dict = plain_asset(AssetId::SudachiDict, b"dictionary");
    let mut targets = vec![
        Target::new(q, Some(dir.join("junction"))),
        Target::new(dict, Some(dir.join("folder"))),
    ];
    if linked {
        targets.push(Target::new(zenz, Some(dir.join("zenz"))));
    }
    // A junction and a folder are needed; the job then refuses them.
    assert_eq!(
        plan(&targets).needed_ids(),
        [AssetId::Proofread, AssetId::SudachiDict]
    );
}
