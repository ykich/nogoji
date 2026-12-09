use std::fs::FileTimes;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::*;

fn stamp(len: u64, seconds: u64) -> Stamp {
    Stamp {
        len,
        modified: Some(UNIX_EPOCH + Duration::from_secs(seconds)),
        identity: FileIdentity::for_test(1, 1, (i64::try_from(seconds).unwrap_or(0), 0)),
    }
}

/// A fresh temporary folder for the file tests.
fn temp_dir(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "nogoji-user-words-test-{name}-{}",
        std::process::id()
    ));
    if root.exists() {
        std::fs::remove_dir_all(&root).expect("clean old test dir");
    }
    std::fs::create_dir_all(&root).expect("test dir");
    root
}

fn cleanup(root: &Path) {
    std::fs::remove_dir_all(root).expect("cleanup");
}

/// Writes `text` and sets the modification time, so two writes can share or
/// differ in their stamp on purpose.
fn write_at(path: &Path, text: &str, seconds: u64) {
    std::fs::write(path, text).expect("write");
    let file = OpenOptions::new().write(true).open(path).expect("open");
    let time = UNIX_EPOCH + Duration::from_secs(seconds);
    file.set_times(FileTimes::new().set_modified(time))
        .expect("set mtime");
}

/// A clock reading at `seconds` after 1970, like the times `write_at` sets.
fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

fn replaced(refresh: Refresh) -> (Vec<(String, String)>, usize, bool) {
    let Refresh::Replaced { words, first } = refresh else {
        panic!("expected new words, got {refresh:?}");
    };
    let entries = words
        .entries()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    (entries, words.skipped_count(), first)
}

// --- the reload decision (pure) -------------------------------------------

#[test]
fn an_unchanged_stamp_is_not_read_again() {
    let loaded = State::Loaded(stamp(10, 100));
    assert_eq!(decide(loaded, Seen::File(stamp(10, 100))), Decision::Keep);
}

#[test]
fn a_new_size_or_modification_time_is_read_again() {
    let loaded = State::Loaded(stamp(10, 100));
    assert_eq!(
        decide(loaded, Seen::File(stamp(11, 100))),
        Decision::Read(stamp(11, 100))
    );
    assert_eq!(
        decide(loaded, Seen::File(stamp(10, 101))),
        Decision::Read(stamp(10, 101))
    );
    let unknown_time = Stamp {
        modified: None,
        ..stamp(10, 100)
    };
    assert_eq!(
        decide(loaded, Seen::File(unknown_time)),
        Decision::Read(unknown_time)
    );
}

#[test]
fn the_first_look_reads_or_clears() {
    assert_eq!(
        decide(State::Unread, Seen::File(stamp(3, 1))),
        Decision::Read(stamp(3, 1))
    );
    assert_eq!(decide(State::Unread, Seen::Missing), Decision::Clear);
}

#[test]
fn a_panic_on_a_missing_file_is_not_retried_until_a_file_appears() {
    let panicked = State::Failed(FailureKind::Panic, None);
    assert_eq!(decide(panicked, Seen::Missing), Decision::Keep);
    assert_eq!(
        decide(panicked, Seen::File(stamp(3, 1))),
        Decision::Read(stamp(3, 1))
    );
}

#[test]
fn every_part_of_the_stamp_counts() {
    let loaded = State::Loaded(stamp(10, 100));
    let changes = [
        Stamp {
            identity: FileIdentity::for_test(1, 2, (100, 0)),
            ..stamp(10, 100)
        },
        Stamp {
            identity: FileIdentity::for_test(2, 1, (100, 0)),
            ..stamp(10, 100)
        },
        Stamp {
            identity: FileIdentity::for_test(1, 1, (100, 1)),
            ..stamp(10, 100)
        },
    ];
    for changed in changes {
        assert_eq!(decide(loaded, Seen::File(changed)), Decision::Read(changed));
    }
}

#[test]
fn a_missing_file_clears_the_words_once() {
    assert_eq!(
        decide(State::Loaded(stamp(3, 1)), Seen::Missing),
        Decision::Clear
    );
    assert_eq!(decide(State::Missing, Seen::Missing), Decision::Keep);
    let failed = State::Failed(FailureKind::Read, Some(stamp(3, 1)));
    assert_eq!(decide(failed, Seen::Missing), Decision::Clear);
}

#[test]
fn a_failed_version_is_not_retried_until_it_changes() {
    let failed = State::Failed(FailureKind::Read, Some(stamp(3, 1)));
    assert_eq!(decide(failed, Seen::File(stamp(3, 1))), Decision::Keep);
    assert_eq!(
        decide(failed, Seen::File(stamp(4, 1))),
        Decision::Read(stamp(4, 1))
    );
    let stat = State::Failed(FailureKind::Stat, None);
    assert_eq!(decide(stat, Seen::StatFailed), Decision::Keep);
    assert_eq!(
        decide(State::Loaded(stamp(3, 1)), Seen::StatFailed),
        Decision::Fail(FailureKind::Stat, None)
    );
}

/// A volume that cannot tell files apart (Windows: FAT32, exFAT) is its own
/// reason, logged once like a failed look.
#[test]
fn an_unsupported_volume_is_its_own_reason_and_logged_once() {
    let unsupported = FailureKind::UnsupportedFileSystem;
    assert_eq!(
        look_failure(&std::io::Error::from(ErrorKind::Unsupported)),
        unsupported
    );
    assert_eq!(
        look_failure(&std::io::Error::from(ErrorKind::PermissionDenied)),
        FailureKind::Stat
    );
    assert_eq!(
        decide(State::Loaded(stamp(3, 1)), Seen::Unsupported),
        Decision::Fail(unsupported, None)
    );
    let failed = State::Failed(unsupported, None);
    assert_eq!(decide(failed, Seen::Unsupported), Decision::Keep);
    // A change of reason is a new failure, logged again.
    assert_eq!(
        decide(State::Failed(FailureKind::Stat, None), Seen::Unsupported),
        Decision::Fail(unsupported, None)
    );
    assert_eq!(
        decide(failed, Seen::StatFailed),
        Decision::Fail(FailureKind::Stat, None)
    );
    assert_eq!(
        failure_line(unsupported),
        "user_words failed kind=unsupported-file-system"
    );
}

#[test]
fn too_large_and_non_files_are_refused_without_reading() {
    let big = stamp(max_file_len() + 1, 1);
    assert_eq!(
        decide(State::Missing, Seen::File(big)),
        Decision::Fail(FailureKind::TooLarge, Some(big))
    );
    assert_eq!(
        decide(
            State::Failed(FailureKind::TooLarge, Some(big)),
            Seen::File(big)
        ),
        Decision::Keep
    );
    assert_eq!(
        decide(State::Missing, Seen::NotFile(stamp(64, 1))),
        Decision::Fail(FailureKind::NotFile, Some(stamp(64, 1)))
    );
    let exact = stamp(max_file_len(), 1);
    assert_eq!(
        decide(State::Missing, Seen::File(exact)),
        Decision::Read(exact)
    );
}

#[test]
fn a_stamp_is_racy_only_within_the_window_after_its_last_change() {
    let changed = stamp(10, 100);
    assert!(is_racy(&changed, at(100)));
    assert!(is_racy(&changed, at(101)));
    assert!(!is_racy(&changed, at(102)));
    // A change after the read (a clock set back) is racy too.
    assert!(is_racy(&changed, at(50)));
    let unknown = Stamp {
        modified: None,
        identity: FileIdentity::for_test(1, 1, (-1, 0)),
        ..changed
    };
    assert!(!is_racy(&unknown, at(100)), "no time to go by");
}

// --- the file -------------------------------------------------------------

#[test]
fn loads_at_start_and_reloads_only_when_the_stamp_changes() {
    let root = temp_dir("reload");
    let path = root.join(FILE_NAME);
    write_at(&path, "Zenn\nHono\n", 1_000);
    let mut file = UserWordsFile::new(path.clone());
    let (entries, skipped, first) = replaced(file.refresh());
    assert_eq!(entries.len(), 2);
    assert!(first && skipped == 0);
    assert!(matches!(file.refresh(), Refresh::Unchanged));

    // A new modification time: read again.
    write_at(&path, "Kibo\nHono\n", 1_001);
    let (entries, _, first) = replaced(file.refresh());
    assert_eq!(entries[0], ("kibo".to_owned(), "Kibo".to_owned()));
    assert!(!first);
    assert!(matches!(file.refresh(), Refresh::Unchanged));
    cleanup(&root);
}

#[test]
fn a_copy_that_keeps_size_and_time_is_still_noticed() {
    // Like `cp -p`: same size, same modification time, other content.
    let root = temp_dir("copy");
    let path = root.join(FILE_NAME);
    write_at(&path, "Zenn\nHono\n", 1_000);
    let mut file = UserWordsFile::new(path.clone());
    // Read in the same second as the writes: the stamp is racy, so a
    // rewrite that also keeps the change time (Windows, within one clock
    // tick) is found by its bytes.
    let _ = replaced(file.refresh_at(at(1_000)));
    write_at(&path, "Kibo\nHono\n", 1_000);
    let (entries, _, _) = replaced(file.refresh_at(at(1_000)));
    assert_eq!(entries[0], ("kibo".to_owned(), "Kibo".to_owned()));
    // Replaced by another file (rename over it) with the same size and time.
    let other = root.join("other.txt");
    write_at(&other, "Zenn\nHono\n", 1_000);
    std::fs::rename(&other, &path).expect("rename");
    let (entries, _, _) = replaced(file.refresh());
    assert_eq!(entries[0], ("zenn".to_owned(), "Zenn".to_owned()));
    cleanup(&root);
}

/// What a same-size rewrite within one clock tick looks like to the worker:
/// the stamp is unchanged, the bytes are not. Made deterministic by holding
/// other bytes as the ones read.
#[test]
fn a_racy_stamp_is_checked_by_its_bytes() {
    let root = temp_dir("racy");
    let path = root.join(FILE_NAME);
    write_at(&path, "Zenn\nHono\n", 1_000);
    let mut file = UserWordsFile::new(path.clone());
    let _ = replaced(file.refresh_at(at(1_000)));
    assert!(file.racy.is_some(), "changed within the window");
    // Same bytes: read again, nothing replaced.
    assert!(matches!(file.refresh_at(at(1_000)), Refresh::Unchanged));
    assert!(file.racy.is_some(), "still within the window");
    // Other bytes behind the same stamp: replaced.
    file.racy = Some(b"Kibo\nHono\n".to_vec());
    let (entries, _, first) = replaced(file.refresh_at(at(1_000)));
    assert_eq!(entries[0], ("zenn".to_owned(), "Zenn".to_owned()));
    assert!(!first);
    cleanup(&root);
}

/// A failed re-read of a racy stamp keeps the words, the stamp and the
/// bytes, and the next refresh tries again.
#[test]
fn a_failed_recheck_keeps_everything_and_is_tried_again() {
    let root = temp_dir("recheck-fails");
    let path = root.join(FILE_NAME);
    write_at(&path, "Zenn\n", 1_000);
    let mut file = UserWordsFile::new(path.clone());
    let _ = replaced(file.refresh_at(at(1_000)));
    let loaded = file.state();
    let held = file.racy.clone();
    let refresh = file.refresh_using(
        at(1_000),
        |_| Err(FailureKind::Read),
        |_| panic!("nothing to apply"),
    );
    assert!(
        matches!(refresh, Refresh::RecheckFailed(FailureKind::Read)),
        "{refresh:?}"
    );
    assert_eq!(
        log_line(&refresh).as_deref(),
        Some("user_words recheck failed kind=read; retry next")
    );
    assert_eq!(file.state(), loaded);
    assert_eq!(file.racy, held);
    // The next refresh reads again; other bytes are now found.
    file.racy = Some(b"Hono\n".to_vec());
    let (entries, _, _) = replaced(file.refresh_at(at(1_000)));
    assert_eq!(entries[0], ("zenn".to_owned(), "Zenn".to_owned()));
    cleanup(&root);
}

/// A failed first read is still an ordinary failure.
#[test]
fn a_failed_read_of_a_new_stamp_is_a_failure() {
    let root = temp_dir("read-fails");
    let path = root.join(FILE_NAME);
    write_at(&path, "Zenn\n", 1_000);
    let mut file = UserWordsFile::new(path.clone());
    let refresh = file.refresh_using(at(1_000), |_| Err(FailureKind::Read), |_| {});
    assert!(
        matches!(refresh, Refresh::Failed(FailureKind::Read)),
        "{refresh:?}"
    );
    assert!(matches!(
        file.state(),
        State::Failed(FailureKind::Read, Some(_))
    ));
    assert!(file.racy.is_none());
    cleanup(&root);
}

#[test]
fn a_stamp_past_the_window_is_trusted_without_reading() {
    let root = temp_dir("settled");
    let path = root.join(FILE_NAME);
    write_at(&path, "Zenn\n", 1_000);
    let mut file = UserWordsFile::new(path.clone());
    let later = SystemTime::now() + RACY_WINDOW * 30;
    let _ = replaced(file.refresh_at(later));
    assert!(file.racy.is_none(), "the stamp alone decides");
    assert!(matches!(file.refresh_at(later), Refresh::Unchanged));
    assert!(file.racy.is_none());
    cleanup(&root);
}

/// A racy stamp is read again only until the window has passed.
#[test]
fn a_racy_stamp_settles_once_the_window_has_passed() {
    let root = temp_dir("settles");
    let path = root.join(FILE_NAME);
    write_at(&path, "Zenn\n", 1_000);
    let mut file = UserWordsFile::new(path.clone());
    let _ = replaced(file.refresh_at(at(1_000)));
    assert!(file.racy.is_some());
    let later = SystemTime::now() + RACY_WINDOW * 30;
    assert!(matches!(file.refresh_at(later), Refresh::Unchanged));
    assert!(file.racy.is_none(), "read once more, then trusted");
    cleanup(&root);
}

#[cfg(unix)]
#[test]
fn fixing_only_the_permissions_retries_an_unreadable_file() {
    use std::os::unix::fs::PermissionsExt;
    let root = temp_dir("chmod");
    let path = root.join(FILE_NAME);
    write_at(&path, "Zenn\n", 1_000);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    let mut file = UserWordsFile::new(path.clone());
    let unreadable = file.refresh();
    // Root can read a 0000 file; then the words just load.
    if let Refresh::Failed(kind) = unreadable {
        assert_eq!(kind, FailureKind::Open);
        assert!(matches!(file.refresh(), Refresh::Unchanged), "logged once");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
        assert_eq!(replaced(file.refresh()).0.len(), 1);
    }
    cleanup(&root);
}

#[test]
fn a_panic_while_applying_is_logged_once_and_keeps_the_old_words() {
    let root = temp_dir("panic");
    let path = root.join(FILE_NAME);
    write_at(&path, "Zenn\n", 1_000);
    let mut file = UserWordsFile::new(path.clone());
    let mut applied = Vec::new();
    let first = file.refresh_with(|words| applied.push(words.len()));
    assert_eq!(
        log_line(&first).as_deref(),
        Some("user_words loaded entries=1 skipped=0")
    );
    write_at(&path, "Zenn\nHono\n", 1_001);
    let panicked = file.refresh_with(|_| panic!("test panic"));
    assert_eq!(
        log_line(&panicked).as_deref(),
        Some("user_words failed kind=panic")
    );
    assert!(matches!(
        file.state(),
        State::Failed(FailureKind::Panic, Some(_))
    ));
    // Same file: not read or applied again, nothing logged.
    let again = file.refresh_with(|words| applied.push(words.len()));
    assert!(matches!(again, Refresh::Unchanged));
    assert_eq!(applied, [1]);
    // A new version is tried again.
    write_at(&path, "Zenn\nHono\nKibako\n", 1_002);
    let retried = file.refresh_with(|words| applied.push(words.len()));
    assert!(matches!(retried, Refresh::Replaced { .. }));
    assert_eq!(applied, [1, 3]);
    // A panic while clearing (file deleted) is also logged once.
    std::fs::remove_file(&path).expect("delete");
    let panicked = file.refresh_with(|_| panic!("test panic"));
    assert_eq!(
        log_line(&panicked).as_deref(),
        Some("user_words failed kind=panic")
    );
    assert!(matches!(
        file.refresh_with(|_| panic!("not again")),
        Refresh::Unchanged
    ));
    cleanup(&root);
}

#[test]
fn a_broken_line_is_counted_and_a_deleted_file_removes_the_words() {
    let root = temp_dir("broken");
    let path = root.join(FILE_NAME);
    write_at(&path, "Zenn\nひみつ\nHono  Router\n", 5);
    let mut file = UserWordsFile::new(path.clone());
    let refresh = file.refresh();
    assert_eq!(
        log_line(&refresh).as_deref(),
        Some("user_words loaded entries=1 skipped=2")
    );
    std::fs::remove_file(&path).expect("delete");
    let refresh = file.refresh();
    assert_eq!(
        log_line(&refresh).as_deref(),
        Some("user_words reload entries=0 skipped=0")
    );
    assert!(matches!(file.refresh(), Refresh::Unchanged));
    assert_eq!(file.state(), State::Missing);
    cleanup(&root);
}

#[test]
fn a_missing_file_at_start_means_no_words() {
    let root = temp_dir("missing");
    let mut file = UserWordsFile::new(root.join(FILE_NAME));
    let (entries, skipped, first) = replaced(file.refresh());
    assert!(entries.is_empty() && skipped == 0 && first);
    cleanup(&root);
}

#[test]
fn a_failure_keeps_the_previous_words_and_logs_once() {
    let root = temp_dir("failure");
    let path = root.join(FILE_NAME);
    write_at(&path, "Zenn\n", 5);
    let mut file = UserWordsFile::new(path.clone());
    let _ = replaced(file.refresh());
    // Replaced by a folder: not a regular file.
    std::fs::remove_file(&path).expect("delete");
    std::fs::create_dir(&path).expect("folder");
    let refresh = file.refresh();
    assert_eq!(
        log_line(&refresh).as_deref(),
        Some("user_words failed kind=not-file")
    );
    assert!(matches!(file.refresh(), Refresh::Unchanged));
    cleanup(&root);
}

#[test]
fn a_file_over_the_limit_is_refused_and_named_by_kind_only() {
    let root = temp_dir("large");
    let path = root.join(FILE_NAME);
    let text = "Zenn\n".repeat(MAX_FILE_BYTES / 5 + 1);
    write_at(&path, &text, 5);
    let mut file = UserWordsFile::new(path);
    let refresh = file.refresh();
    assert_eq!(
        log_line(&refresh).as_deref(),
        Some("user_words failed kind=too-large")
    );
    cleanup(&root);
}

#[cfg(unix)]
#[test]
fn symlinks_are_followed_like_config_toml() {
    let root = temp_dir("symlink");
    let target = root.join("managed-words.txt");
    let path = root.join(FILE_NAME);
    write_at(&target, "Hono\n", 5);
    std::os::unix::fs::symlink(&target, &path).expect("link");
    let mut file = UserWordsFile::new(path.clone());
    let (entries, _, _) = replaced(file.refresh());
    assert_eq!(entries, [("hono".to_owned(), "Hono".to_owned())]);
    // An edit of the target is seen through the link.
    write_at(&target, "Hono\nZenn\n", 6);
    assert_eq!(replaced(file.refresh()).0.len(), 2);
    // A dangling link is a missing file, and is not replaced by the header.
    std::fs::remove_file(&target).expect("delete target");
    assert_eq!(replaced(file.refresh()).0.len(), 0);
    assert_eq!(create_if_missing(&path), Ok(false));
    assert!(std::fs::symlink_metadata(&path)
        .expect("link")
        .file_type()
        .is_symlink());
    cleanup(&root);
}

#[cfg(unix)]
#[test]
fn a_fifo_is_refused_without_blocking() {
    let root = temp_dir("fifo");
    let path = root.join(FILE_NAME);
    let c_path = std::ffi::CString::new(path.to_str().expect("utf-8 path")).expect("c path");
    // SAFETY: mkfifo only reads the NUL-terminated path.
    let made = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
    assert_eq!(made, 0, "mkfifo");
    assert_eq!(read_bytes(&path).map(|_| ()), Err(FailureKind::NotFile));
    let mut file = UserWordsFile::new(path);
    assert!(matches!(
        file.refresh(),
        Refresh::Failed(FailureKind::NotFile)
    ));
    cleanup(&root);
}

#[cfg(unix)]
#[test]
fn the_header_is_created_once_and_holds_no_words() {
    let root = temp_dir("header");
    let path = root.join(FILE_NAME);
    assert_eq!(create_if_missing(&path), Ok(true));
    assert_eq!(create_if_missing(&path), Ok(false));
    let words = parse_user_words_bytes(&std::fs::read(&path).expect("read")).expect("small");
    assert!(words.is_empty() && words.skipped_count() == 0);
    let mode = std::fs::metadata(&path).expect("stat").permissions();
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777,
        crate::platform::os::fs::PRIVATE_FILE_MODE
    );
    // An existing file is never overwritten.
    write_at(&path, "Zenn\n", 5);
    assert_eq!(create_if_missing(&path), Ok(false));
    assert_eq!(std::fs::read_to_string(&path).expect("read"), "Zenn\n");
    // No folder: reported, not created.
    assert_eq!(
        create_if_missing(&root.join("no-such-dir").join(FILE_NAME)),
        Err(FailureKind::Create)
    );
    cleanup(&root);
}

#[test]
fn log_lines_never_carry_words() {
    let words = parse_user_words_bytes("Himitsu\nひみつ\n".as_bytes()).expect("small");
    let line = log_line(&Refresh::Replaced {
        words,
        first: false,
    })
    .expect("line");
    assert_eq!(line, "user_words reload entries=1 skipped=1");
    assert!(log_line(&Refresh::Unchanged).is_none());
}

/// The same refresh rules on Windows (DACLs for modes, a folder for a FIFO,
/// a file symlink only where Developer Mode allows one).
#[cfg(windows)]
mod windows {
    use super::*;
    use crate::platform::os::fs::testing::{lock, others, owner_only, symlink_file, unlock};

    #[test]
    fn fixing_only_the_permissions_retries_an_unreadable_file() {
        let root = temp_dir("win-acl");
        let path = root.join(FILE_NAME);
        write_at(&path, "Zenn\n", 1_000);
        lock(&path);
        let mut file = UserWordsFile::new(path.clone());
        let unreadable = file.refresh();
        // Windows reads a file's id and change time through a handle, and
        // a file the user may not open cannot give one: the look fails
        // (macOS: the look works and the open fails).
        assert!(
            matches!(unreadable, Refresh::Failed(FailureKind::Stat)),
            "{unreadable:?}"
        );
        assert!(matches!(file.refresh(), Refresh::Unchanged), "logged once");
        unlock(&path);
        assert_eq!(replaced(file.refresh()).0.len(), 1);
        cleanup(&root);
    }

    #[test]
    fn symlinks_are_followed_like_config_toml() {
        let root = temp_dir("win-symlink");
        let target = root.join("managed-words.txt");
        let path = root.join(FILE_NAME);
        write_at(&target, "Hono\n", 5);
        if symlink_file(&path, &target) {
            let mut file = UserWordsFile::new(path.clone());
            let (entries, _, _) = replaced(file.refresh());
            assert_eq!(entries, [("hono".to_owned(), "Hono".to_owned())]);
            write_at(&target, "Hono\nZenn\n", 6);
            assert_eq!(replaced(file.refresh()).0.len(), 2);
            std::fs::remove_file(&target).expect("delete target");
            assert_eq!(replaced(file.refresh()).0.len(), 0);
            assert_eq!(create_if_missing(&path), Ok(false));
        }
        cleanup(&root);
    }

    #[test]
    fn a_folder_is_refused() {
        let root = temp_dir("win-folder");
        let path = root.join(FILE_NAME);
        std::fs::create_dir(&path).expect("mkdir");
        assert_eq!(read_bytes(&path).map(|_| ()), Err(FailureKind::NotFile));
        let mut file = UserWordsFile::new(path);
        assert!(matches!(
            file.refresh(),
            Refresh::Failed(FailureKind::NotFile)
        ));
        cleanup(&root);
    }

    #[test]
    fn the_header_is_created_once_and_holds_no_words() {
        let root = temp_dir("win-header");
        let path = root.join(FILE_NAME);
        assert_eq!(create_if_missing(&path), Ok(true));
        assert_eq!(create_if_missing(&path), Ok(false));
        let words = parse_user_words_bytes(&std::fs::read(&path).expect("read")).expect("small");
        assert!(words.is_empty() && words.skipped_count() == 0);
        assert!(owner_only(&path), "{:?}", others(&path));
        write_at(&path, "Zenn\n", 5);
        assert_eq!(create_if_missing(&path), Ok(false));
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "Zenn\n");
        assert_eq!(
            create_if_missing(&root.join("no-such-dir").join(FILE_NAME)),
            Err(FailureKind::Create)
        );
        cleanup(&root);
    }
}
