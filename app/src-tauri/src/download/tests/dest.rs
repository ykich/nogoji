//! Destination safety: links, folders, stale and planted `.part` files, the
//! models folder's mode, unreadable paths and the free-space check.

#[cfg(unix)]
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;

use super::fake::{FakeTransport, Reply};
use super::support::{one, part, plain_asset, run_with, FakeClock, TempDir};
use crate::download::assets::AssetId;
use crate::download::error::{DownloadError, IoOp, UnsafeReason};
use crate::download::job::{run, JobEnv};
use crate::download::plan::{plan, Target, DISK_MARGIN_BYTES};
use crate::download::progress::JobControl;

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    std::fs::metadata(path)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777
}

#[cfg(unix)]
#[test]
fn the_models_folder_is_created_or_tightened_to_0700() {
    let dir = TempDir::new("dest-mode");
    let asset = plain_asset(AssetId::Zenz, b"zenz");
    let transport = FakeTransport::new().serve(asset.url, b"zenz");
    run_with(&one(asset, &dir.join("new").join("zenz")), &transport)
        .0
        .expect("downloaded");
    assert_eq!(mode(&dir.join("new")), 0o700);

    let existing = dir.join("existing");
    std::fs::create_dir(&existing).expect("mkdir");
    std::fs::set_permissions(&existing, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let transport = FakeTransport::new().serve(asset.url, b"zenz");
    run_with(&one(asset, &existing.join("zenz")), &transport)
        .0
        .expect("downloaded");
    assert_eq!(mode(&existing), 0o700);
}

#[cfg(unix)]
#[test]
fn a_symlinked_models_folder_keeps_its_mode() {
    let dir = TempDir::new("dest-dir-link");
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir(&elsewhere).expect("mkdir");
    std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    symlink(&elsewhere, dir.join("models")).expect("link");
    let asset = plain_asset(AssetId::Zenz, b"zenz");
    let transport = FakeTransport::new().serve(asset.url, b"zenz");
    run_with(&one(asset, &dir.join("models").join("zenz")), &transport)
        .0
        .expect("downloaded");
    assert_eq!(mode(&elsewhere), 0o755);
    assert_eq!(
        std::fs::read(elsewhere.join("zenz")).expect("read"),
        b"zenz"
    );
}

#[cfg(unix)]
#[test]
fn a_symlink_or_folder_at_a_destination_is_refused_before_any_download() {
    let dir = TempDir::new("dest-unsafe");
    let zenz = plain_asset(AssetId::Zenz, b"zenz");
    let q = plain_asset(AssetId::Proofread, b"proofread");
    symlink(dir.join("gone"), dir.join("q")).expect("dangling link");
    let transport = FakeTransport::new()
        .serve(zenz.url, b"zenz")
        .serve(q.url, b"proofread");
    let plan = plan(&[
        Target::new(zenz, Some(dir.join("zenz"))),
        Target::new(q, Some(dir.join("q"))),
    ]);
    let (result, _) = run_with(&plan, &transport);
    assert_eq!(
        result,
        Err(DownloadError::UnsafeDestination {
            reason: UnsafeReason::Symlink
        })
    );
    assert!(transport.requests().is_empty());
    assert!(std::fs::symlink_metadata(dir.join("q"))
        .expect("link kept")
        .file_type()
        .is_symlink());

    std::fs::create_dir(dir.join("folder")).expect("mkdir");
    let folder = one(plain_asset(AssetId::Zenz, b"zenz"), &dir.join("folder"));
    assert_eq!(
        run_with(&folder, &transport).0,
        Err(DownloadError::UnsafeDestination {
            reason: UnsafeReason::NotFile
        })
    );
}

#[cfg(unix)]
#[test]
fn a_destination_that_cannot_be_looked_at_is_an_io_error_not_a_folder() {
    let dir = TempDir::new("dest-stat");
    let locked = dir.join("locked");
    std::fs::create_dir(&locked).expect("mkdir");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    let asset = plain_asset(AssetId::Zenz, b"zenz");
    let plan = one(asset, &locked.join("zenz"));
    let result = run_with(&plan, &FakeTransport::new()).0;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).expect("unlock");
    // Needed (it is not known to be there), then refused as unreadable.
    assert_eq!(plan.needed_ids(), [AssetId::Zenz]);
    assert_eq!(result, Err(DownloadError::Io { op: IoOp::Stat }));
}

#[cfg(unix)]
#[test]
fn a_stale_part_file_is_replaced_and_a_planted_link_is_not_followed() {
    let dir = TempDir::new("dest-stale");
    let body = b"zenz model";
    let asset = plain_asset(AssetId::Zenz, body);
    let dest = dir.join("zenz.gguf");
    let victim = dir.join("victim");
    std::fs::write(&victim, b"victim").expect("seed");
    symlink(&victim, part(&dest)).expect("plant");
    let transport = FakeTransport::new().serve(asset.url, body);
    run_with(&one(asset, &dest), &transport)
        .0
        .expect("downloaded");
    assert_eq!(std::fs::read(&victim).expect("read"), b"victim");
    assert_eq!(std::fs::read(&dest).expect("read"), body);
}

#[test]
fn stale_part_files_of_present_files_are_cleaned_at_the_start() {
    let dir = TempDir::new("dest-clean");
    let asset = plain_asset(AssetId::Zenz, b"zenz model");
    let dest = dir.join("zenz.gguf");
    std::fs::write(&dest, b"zenz model").expect("in place");
    std::fs::write(part(&dest), b"zenz").expect("stale");
    let plan = one(asset, &dest);
    assert!(plan.is_empty());
    run_with(&plan, &FakeTransport::new())
        .0
        .expect("nothing to do");
    assert!(!part(&dest).exists());
}

#[cfg(unix)]
#[test]
fn a_part_file_planted_during_the_job_is_removed_not_followed() {
    let dir = TempDir::new("dest-planted-part");
    let zenz = plain_asset(AssetId::Zenz, b"zenz model");
    let q = plain_asset(AssetId::Proofread, b"proofread model");
    let victim = dir.join("victim");
    std::fs::write(&victim, b"victim").expect("seed");
    let q_part = part(&dir.join("q"));
    let planted_victim = victim.clone();
    let mut reply = Reply::body(b"zenz model", 4);
    // After the job's start-up cleanup, while the first file streams.
    reply.hook = Some(Box::new(move |served| {
        if served == 0 {
            symlink(&planted_victim, &q_part).expect("plant");
        }
    }));
    let transport = FakeTransport::new()
        .reply(zenz.url, Ok(reply))
        .serve(q.url, b"proofread model");
    let plan = plan(&[
        Target::new(zenz, Some(dir.join("zenz"))),
        Target::new(q, Some(dir.join("q"))),
    ]);
    run_with(&plan, &transport).0.expect("downloaded");
    assert_eq!(std::fs::read(&victim).expect("read"), b"victim");
    assert_eq!(
        std::fs::read(dir.join("q")).expect("read"),
        b"proofread model"
    );
}

/// Unix lets anyone with write access unlink an open file, so the swap
/// happens and the check after the download must catch it.
#[cfg(unix)]
#[test]
fn a_part_file_swapped_during_the_download_is_not_renamed_into_place() {
    let dir = TempDir::new("dest-swapped-part");
    let body = b"zenz model";
    let asset = plain_asset(AssetId::Zenz, body);
    let dest = dir.join("zenz");
    let swapped = part(&dest);
    let mut reply = Reply::body(body, 4);
    // Someone replaces the .part with a file of their own mid-download.
    reply.hook = Some(Box::new(move |served| {
        if served == 1 {
            std::fs::remove_file(&swapped).expect("unlink");
            std::fs::write(&swapped, b"zenz model").expect("swap");
        }
    }));
    let transport = FakeTransport::new().reply(asset.url, Ok(reply));
    assert_eq!(
        run_with(&one(asset, &dest), &transport).0,
        Err(DownloadError::UnsafeDestination {
            reason: UnsafeReason::Replaced
        })
    );
    assert!(!dest.exists());
}

/// Windows holds the `.part` open without sharing delete, so the swap
/// cannot happen at all (sharing violation) and the download completes.
#[cfg(windows)]
#[test]
fn a_part_file_held_during_the_download_cannot_be_swapped() {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    let dir = TempDir::new("dest-held-part");
    let body = b"zenz model";
    let asset = plain_asset(AssetId::Zenz, body);
    let dest = dir.join("zenz");
    let held = part(&dest);
    let mut reply = Reply::body(body, 4);
    reply.hook = Some(Box::new(move |served| {
        if served == 1 {
            let error = std::fs::remove_file(&held).expect_err("the held .part was removed");
            assert_eq!(error.raw_os_error(), Some(ERROR_SHARING_VIOLATION));
        }
    }));
    let transport = FakeTransport::new().reply(asset.url, Ok(reply));
    run_with(&one(asset, &dest), &transport)
        .0
        .expect("downloaded");
    assert_eq!(std::fs::read(&dest).expect("read"), body);
}

#[cfg(unix)]
#[test]
fn a_destination_that_becomes_a_symlink_during_the_download_is_left_alone() {
    let dir = TempDir::new("dest-late-link");
    let body = b"zenz model";
    let asset = plain_asset(AssetId::Zenz, body);
    let dest = dir.join("zenz");
    let elsewhere = dir.join("elsewhere");
    std::fs::write(&elsewhere, b"managed").expect("seed");
    let (link, target) = (dest.clone(), elsewhere.clone());
    let mut reply = Reply::body(body, 4);
    reply.hook = Some(Box::new(move |served| {
        if served == 1 {
            symlink(&target, &link).expect("link");
        }
    }));
    let transport = FakeTransport::new().reply(asset.url, Ok(reply));
    assert_eq!(
        run_with(&one(asset, &dest), &transport).0,
        Err(DownloadError::UnsafeDestination {
            reason: UnsafeReason::Symlink
        })
    );
    assert_eq!(std::fs::read(&elsewhere).expect("read"), b"managed");
    assert!(std::fs::symlink_metadata(&dest)
        .expect("link kept")
        .file_type()
        .is_symlink());
    assert!(!part(&dest).exists());
}

#[test]
fn too_little_free_space_stops_the_job_before_any_download() {
    let dir = TempDir::new("dest-disk");
    let asset = plain_asset(AssetId::Zenz, b"zenz model");
    let plan = one(asset, &dir.join("models").join("zenz"));
    let transport = FakeTransport::new().serve(asset.url, b"zenz model");
    let control = JobControl::new();
    let asked = std::sync::Mutex::new(Vec::new());
    let free_space = |path: &Path| {
        asked.lock().expect("asked").push(path.to_path_buf());
        Ok(1000)
    };
    let clock = FakeClock::default();
    let env = JobEnv {
        transport: &transport,
        free_space: &free_space,
        clock: &clock,
        control: &control,
    };
    assert_eq!(
        run(&plan, &env),
        Err(DownloadError::NotEnoughDisk {
            needed: 10 + DISK_MARGIN_BYTES,
            available: 1000
        })
    );
    assert!(transport.requests().is_empty());
    // Asked about the models folder, which the job created first.
    assert_eq!(*asked.lock().expect("asked"), [dir.join("models")]);
}

#[test]
fn a_failed_free_space_check_is_an_io_error() {
    let dir = TempDir::new("dest-statfs");
    let plan = one(plain_asset(AssetId::Zenz, b"zenz"), &dir.join("zenz"));
    let control = JobControl::new();
    let free_space = |_: &Path| Err(std::io::Error::other("statfs"));
    let clock = FakeClock::default();
    let env = JobEnv {
        transport: &FakeTransport::new(),
        free_space: &free_space,
        clock: &clock,
        control: &control,
    };
    assert_eq!(
        run(&plan, &env),
        Err(DownloadError::Io {
            op: IoOp::FreeSpace
        })
    );
}

#[cfg(unix)]
/// A models folder that is a link to `mode`d folder elsewhere (a link is not
/// tightened, so its target's mode is what the job sees).
fn linked_models(dir: &TempDir, mode: u32) -> std::path::PathBuf {
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir(&elsewhere).expect("mkdir");
    std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(mode)).expect("chmod");
    symlink(&elsewhere, dir.join("models")).expect("link");
    dir.join("models")
}

#[cfg(unix)]
#[test]
fn a_models_folder_others_can_write_to_is_refused_before_any_download() {
    for mode in [0o775, 0o757] {
        let dir = TempDir::new(&format!("dest-writable-{mode:o}"));
        let models = linked_models(&dir, mode);
        let asset = plain_asset(AssetId::Zenz, b"zenz");
        let transport = FakeTransport::new().serve(asset.url, b"zenz");
        // Q133: the chain check, which runs first, refuses it.
        assert_eq!(
            run_with(&one(asset, &models.join("zenz")), &transport).0,
            Err(DownloadError::UnsafeDestination {
                reason: UnsafeReason::FolderChain
            })
        );
        assert!(transport.requests().is_empty());
        assert!(!models.join("zenz").exists());
    }
}

#[cfg(unix)]
#[test]
fn a_private_models_folder_behind_a_link_is_accepted() {
    let dir = TempDir::new("dest-private-link");
    let models = linked_models(&dir, 0o700);
    let asset = plain_asset(AssetId::Zenz, b"zenz");
    let transport = FakeTransport::new().serve(asset.url, b"zenz");
    run_with(&one(asset, &models.join("zenz")), &transport)
        .0
        .expect("downloaded");
    assert_eq!(std::fs::read(models.join("zenz")).expect("read"), b"zenz");
}

#[cfg(unix)]
fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
}

/// Q133: a folder above the models folder that others can write to stops
/// the job before anything is fetched or created, and so does a link to a
/// private models folder inside it.
#[cfg(unix)]
#[test]
fn a_folder_above_that_others_can_write_to_is_refused_before_any_download() {
    let dir = TempDir::new("dest-chain-open");
    let above = dir.join("shared");
    std::fs::create_dir(&above).expect("mkdir");
    chmod(&above, 0o777);
    let models = above.join("models");
    let asset = plain_asset(AssetId::Zenz, b"zenz");
    let transport = FakeTransport::new().serve(asset.url, b"zenz");
    assert_eq!(
        run_with(&one(asset, &models.join("zenz")), &transport).0,
        Err(DownloadError::UnsafeDestination {
            reason: UnsafeReason::FolderChain
        })
    );
    assert!(transport.requests().is_empty());
    assert!(!models.exists(), "checked before the folder is created");

    std::fs::create_dir(&models).expect("mkdir");
    chmod(&models, 0o700);
    let elsewhere = dir.join("linked");
    symlink(&models, &elsewhere).expect("link");
    let transport = FakeTransport::new().serve(asset.url, b"zenz");
    assert_eq!(
        run_with(&one(asset, &elsewhere.join("zenz")), &transport).0,
        Err(DownloadError::UnsafeDestination {
            reason: UnsafeReason::FolderChain
        })
    );
    assert!(transport.requests().is_empty());
    assert!(!models.join("zenz").exists());
}

/// Checked before anything is narrowed: a models folder others may write
/// to is refused as it is, not tightened to 0700 first.
#[cfg(unix)]
#[test]
fn a_models_folder_is_checked_before_it_is_tightened() {
    let dir = TempDir::new("dest-chain-order");
    let models = dir.join("models");
    std::fs::create_dir(&models).expect("mkdir");
    chmod(&models, 0o775);
    let asset = plain_asset(AssetId::Zenz, b"zenz");
    let transport = FakeTransport::new().serve(asset.url, b"zenz");
    assert_eq!(
        run_with(&one(asset, &models.join("zenz")), &transport).0,
        Err(DownloadError::UnsafeDestination {
            reason: UnsafeReason::FolderChain
        })
    );
    assert_eq!(mode(&models), 0o775);
}

/// A sticky folder above (like `/Users/Shared`) does not stop the job for
/// the user's own models folder in it: only an entry's owner may rename it
/// there. A models folder not made yet in it is refused: anyone could
/// make it first.
#[cfg(unix)]
#[test]
fn a_sticky_folder_above_is_accepted_for_an_existing_own_folder() {
    let dir = TempDir::new("dest-chain-sticky");
    let above = dir.join("shared");
    std::fs::create_dir(&above).expect("mkdir");
    chmod(&above, 0o1777);
    let models = above.join("models");
    let asset = plain_asset(AssetId::Zenz, b"zenz");
    let transport = FakeTransport::new().serve(asset.url, b"zenz");
    assert_eq!(
        run_with(&one(asset, &models.join("zenz")), &transport).0,
        Err(DownloadError::UnsafeDestination {
            reason: UnsafeReason::FolderChain
        })
    );
    assert!(!models.exists());

    std::fs::create_dir(&models).expect("mkdir");
    chmod(&models, 0o700);
    let transport = FakeTransport::new().serve(asset.url, b"zenz");
    run_with(&one(asset, &models.join("zenz")), &transport)
        .0
        .expect("downloaded");
    assert_eq!(std::fs::read(models.join("zenz")).expect("read"), b"zenz");
}

/// A folder the walk cannot resolve stops the job as a failed look, before
/// anything is created: here a relative path (config paths are absolute;
/// the destination check alone would let it through).
#[cfg(unix)]
#[test]
fn a_folder_the_check_cannot_walk_stops_the_job() {
    let name = format!("nogoji-dest-chain-relative-{}", std::process::id());
    let dest = Path::new(&name).join("zenz");
    let asset = plain_asset(AssetId::Zenz, b"zenz");
    let transport = FakeTransport::new().serve(asset.url, b"zenz");
    let result = run_with(&one(asset, &dest), &transport).0;
    let created = Path::new(&name).exists();
    if created {
        // Best effort; only made if the check let it through.
        let _ignored = std::fs::remove_dir_all(&name);
    }
    assert_eq!(result, Err(DownloadError::Io { op: IoOp::Stat }));
    assert!(!created, "nothing is created");
    assert!(transport.requests().is_empty());
}

/// The same checks on Windows, with junctions for links and DACLs for
/// modes. A folder junction stands in for every symlink: creating a symlink
/// needs Developer Mode.
#[cfg(windows)]
mod windows {
    use super::*;
    use crate::platform::os::fs::testing::{
        junction, lock, open_to_others, others, owner_only, readable_by_others, unlock,
    };

    #[test]
    fn the_models_folder_is_created_owner_only_and_an_open_one_is_refused_as_it_is() {
        let dir = TempDir::new("win-dest-acl");
        let asset = plain_asset(AssetId::Zenz, b"zenz");
        let transport = FakeTransport::new().serve(asset.url, b"zenz");
        run_with(&one(asset, &dir.join("new").join("zenz")), &transport)
            .0
            .expect("downloaded");
        assert!(
            owner_only(&dir.join("new")),
            "{:?}",
            others(&dir.join("new"))
        );
        assert!(owner_only(&dir.join("new").join("zenz")));

        // Checked before anything is narrowed (Q133): a folder others may
        // write to is refused as it is, not made owner-only first.
        let existing = dir.join("existing");
        std::fs::create_dir(&existing).expect("mkdir");
        open_to_others(&existing);
        let transport = FakeTransport::new().serve(asset.url, b"zenz");
        assert_eq!(
            run_with(&one(asset, &existing.join("zenz")), &transport).0,
            Err(DownloadError::UnsafeDestination {
                reason: UnsafeReason::FolderChain
            })
        );
        assert!(transport.requests().is_empty());
        assert!(!owner_only(&existing), "left as it was");
    }

    #[test]
    fn a_models_folder_behind_a_junction_keeps_its_acl() {
        let dir = TempDir::new("win-dest-dir-link");
        let elsewhere = dir.join("elsewhere");
        std::fs::create_dir(&elsewhere).expect("mkdir");
        readable_by_others(&elsewhere);
        junction(&dir.join("models"), &elsewhere);
        let asset = plain_asset(AssetId::Zenz, b"zenz");
        let transport = FakeTransport::new().serve(asset.url, b"zenz");
        run_with(&one(asset, &dir.join("models").join("zenz")), &transport)
            .0
            .expect("downloaded");
        assert!(!owner_only(&elsewhere), "left as it was");
        assert_eq!(
            std::fs::read(elsewhere.join("zenz")).expect("read"),
            b"zenz"
        );
    }

    #[test]
    fn a_junction_or_folder_at_a_destination_is_refused_before_any_download() {
        let dir = TempDir::new("win-dest-unsafe");
        let zenz = plain_asset(AssetId::Zenz, b"zenz");
        let q = plain_asset(AssetId::Proofread, b"proofread");
        let target = dir.join("target");
        std::fs::create_dir(&target).expect("mkdir");
        junction(&dir.join("q"), &target);
        let transport = FakeTransport::new()
            .serve(zenz.url, b"zenz")
            .serve(q.url, b"proofread");
        let plan = plan(&[
            Target::new(zenz, Some(dir.join("zenz"))),
            Target::new(q, Some(dir.join("q"))),
        ]);
        let (result, _) = run_with(&plan, &transport);
        assert_eq!(
            result,
            Err(DownloadError::UnsafeDestination {
                reason: UnsafeReason::Symlink
            })
        );
        assert!(transport.requests().is_empty());
        assert!(std::fs::symlink_metadata(dir.join("q"))
            .expect("link kept")
            .file_type()
            .is_symlink());

        std::fs::create_dir(dir.join("folder")).expect("mkdir");
        let folder = one(plain_asset(AssetId::Zenz, b"zenz"), &dir.join("folder"));
        assert_eq!(
            run_with(&folder, &transport).0,
            Err(DownloadError::UnsafeDestination {
                reason: UnsafeReason::NotFile
            })
        );
    }

    #[test]
    fn a_destination_that_cannot_be_looked_at_is_an_io_error_not_a_folder() {
        let dir = TempDir::new("win-dest-stat");
        let locked = dir.join("locked");
        std::fs::create_dir(&locked).expect("mkdir");
        lock(&locked);
        let asset = plain_asset(AssetId::Zenz, b"zenz");
        let plan = one(asset, &locked.join("zenz"));
        let result = run_with(&plan, &FakeTransport::new()).0;
        unlock(&locked);
        assert_eq!(plan.needed_ids(), [AssetId::Zenz]);
        // Windows skips traverse checks, so the destination inside looks
        // missing (macOS: stat fails there). The folder check (Q133) then
        // cannot open the folder: a failed look.
        assert_eq!(result, Err(DownloadError::Io { op: IoOp::Stat }));
    }

    /// `remove_file` cannot remove a folder link on Windows, so a planted
    /// `.part` junction stops the job (macOS removes the link and goes on).
    /// Either way nothing is written through it.
    #[test]
    fn a_planted_part_junction_is_not_followed() {
        let dir = TempDir::new("win-dest-stale");
        let body = b"zenz model";
        let asset = plain_asset(AssetId::Zenz, body);
        let dest = dir.join("zenz.gguf");
        let victim = dir.join("victim");
        std::fs::create_dir(&victim).expect("mkdir");
        junction(&part(&dest), &victim);
        let transport = FakeTransport::new().serve(asset.url, body);
        let result = run_with(&one(asset, &dest), &transport).0;
        assert_eq!(
            result,
            Err(DownloadError::Io {
                op: IoOp::RemoveStale
            })
        );
        assert_eq!(std::fs::read_dir(&victim).expect("list").count(), 0);
        assert!(!dest.exists());
    }

    #[test]
    fn a_part_junction_planted_during_the_job_is_not_followed() {
        let dir = TempDir::new("win-dest-planted-part");
        let zenz = plain_asset(AssetId::Zenz, b"zenz model");
        let q = plain_asset(AssetId::Proofread, b"proofread model");
        let victim = dir.join("victim");
        std::fs::create_dir(&victim).expect("mkdir");
        let q_part = part(&dir.join("q"));
        let planted_victim = victim.clone();
        let mut reply = Reply::body(b"zenz model", 4);
        reply.hook = Some(Box::new(move |served| {
            if served == 0 {
                junction(&q_part, &planted_victim);
            }
        }));
        let transport = FakeTransport::new()
            .reply(zenz.url, Ok(reply))
            .serve(q.url, b"proofread model");
        let plan = plan(&[
            Target::new(zenz, Some(dir.join("zenz"))),
            Target::new(q, Some(dir.join("q"))),
        ]);
        run_with(&plan, &transport)
            .0
            .expect_err("stops at the junction");
        assert_eq!(std::fs::read_dir(&victim).expect("list").count(), 0);
        assert!(!dir.join("q").exists());
    }

    #[test]
    fn a_destination_that_becomes_a_junction_during_the_download_is_left_alone() {
        let dir = TempDir::new("win-dest-late-link");
        let body = b"zenz model";
        let asset = plain_asset(AssetId::Zenz, body);
        let dest = dir.join("zenz");
        let elsewhere = dir.join("elsewhere");
        std::fs::create_dir(&elsewhere).expect("mkdir");
        let (link, target) = (dest.clone(), elsewhere.clone());
        let mut reply = Reply::body(body, 4);
        reply.hook = Some(Box::new(move |served| {
            if served == 1 {
                junction(&link, &target);
            }
        }));
        let transport = FakeTransport::new().reply(asset.url, Ok(reply));
        assert_eq!(
            run_with(&one(asset, &dest), &transport).0,
            Err(DownloadError::UnsafeDestination {
                reason: UnsafeReason::Symlink
            })
        );
        assert_eq!(std::fs::read_dir(&elsewhere).expect("list").count(), 0);
        assert!(std::fs::symlink_metadata(&dest)
            .expect("link kept")
            .file_type()
            .is_symlink());
        assert!(!part(&dest).exists());
    }

    #[test]
    fn a_models_folder_others_can_write_to_is_refused_before_any_download() {
        let dir = TempDir::new("win-dest-writable");
        let elsewhere = dir.join("elsewhere");
        std::fs::create_dir(&elsewhere).expect("mkdir");
        open_to_others(&elsewhere);
        let models = dir.join("models");
        junction(&models, &elsewhere);
        let asset = plain_asset(AssetId::Zenz, b"zenz");
        let transport = FakeTransport::new().serve(asset.url, b"zenz");
        assert_eq!(
            run_with(&one(asset, &models.join("zenz")), &transport).0,
            Err(DownloadError::UnsafeDestination {
                reason: UnsafeReason::FolderChain
            })
        );
        assert!(transport.requests().is_empty());
        assert!(!models.join("zenz").exists());
    }

    #[test]
    fn a_private_models_folder_behind_a_junction_is_accepted() {
        let dir = TempDir::new("win-dest-private-link");
        let elsewhere = dir.join("elsewhere");
        crate::platform::os::fs::create_private_dir(&elsewhere).expect("mkdir");
        let models = dir.join("models");
        junction(&models, &elsewhere);
        let asset = plain_asset(AssetId::Zenz, b"zenz");
        let transport = FakeTransport::new().serve(asset.url, b"zenz");
        run_with(&one(asset, &models.join("zenz")), &transport)
            .0
            .expect("downloaded");
        assert_eq!(std::fs::read(models.join("zenz")).expect("read"), b"zenz");
    }
}
