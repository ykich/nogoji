//! The words below (Zenn, Hono, Kibako) are made up for these tests.

#[cfg(unix)]
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::PathBuf;

use super::*;
#[cfg(unix)]
use crate::platform::os::fs::PRIVATE_FILE_MODE;
use crate::user_words::{header, Refresh, UserWordsFile};

/// A fresh folder under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "nogoji-user-words-store-test-{name}-{}",
            std::process::id()
        ));
        if path.exists() {
            std::fs::remove_dir_all(&path).expect("clean old test dir");
        }
        std::fs::create_dir_all(&path).expect("create test dir");
        Self(path)
    }

    fn words(&self) -> PathBuf {
        self.0.join("words.txt")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // Best effort; a leftover temp dir is harmless.
        let _ignored = std::fs::remove_dir_all(&self.0);
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read")
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    std::fs::metadata(path)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777
}

#[test]
fn a_missing_file_lists_no_words_and_is_not_created() {
    let dir = TempDir::new("list-missing");
    let list = list(&dir.words()).expect("list");
    assert!(list.entries.is_empty());
    assert_eq!((list.skipped, list.blocked), (0, None));
    assert!(!dir.words().exists());
}

#[cfg(unix)]
#[test]
fn add_to_a_missing_file_creates_it_with_the_header() {
    let dir = TempDir::new("add-missing");
    let list = add(&dir.words(), "Zenn").expect("add");
    assert_eq!(list.entries, ["Zenn"]);
    assert_eq!(read(&dir.words()), format!("{}Zenn\n", header()));
    assert_eq!(mode(&dir.words()), PRIVATE_FILE_MODE);
}

#[cfg(unix)]
#[test]
fn add_and_remove_rewrite_the_file_and_keep_the_other_lines() {
    let dir = TempDir::new("add-remove");
    let path = dir.words();
    std::fs::write(&path, "# mine\n\nZenn\nde\n").expect("seed");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    let list = add(&path, "Hono").expect("add");
    assert_eq!(list.entries, ["Zenn", "Hono"]);
    assert_eq!(list.skipped, 1);
    assert_eq!(read(&path), "# mine\n\nZenn\nde\nHono\n");
    assert_eq!(mode(&path), PRIVATE_FILE_MODE);
    let list = remove(&path, "Zenn").expect("remove");
    assert_eq!(list.entries, ["Hono"]);
    assert_eq!(read(&path), "# mine\n\nde\nHono\n");
    assert!(!path.with_file_name("words.txt.tmp").exists());
}

#[test]
fn a_hand_edit_after_listing_is_kept_by_the_next_add() {
    let dir = TempDir::new("hand-edit");
    let path = dir.words();
    std::fs::write(&path, "Zenn\n").expect("seed");
    assert_eq!(list(&path).expect("list").entries, ["Zenn"]);
    // The user edits the file by hand while the window shows the old list.
    std::fs::write(&path, "Zenn\n# note\nHono\n").expect("hand edit");
    let list = add(&path, "Kibako").expect("add");
    assert_eq!(list.entries, ["Zenn", "Hono", "Kibako"]);
    assert_eq!(read(&path), "Zenn\n# note\nHono\nKibako\n");
}

fn unchanged_ok(path: &Path, expected: Option<&(Vec<u8>, Stamp)>) -> bool {
    unchanged(path, expected).expect("readable")
}

/// A re-read that fails is that failure, not a hand edit.
#[cfg(unix)]
#[test]
fn a_failed_re_read_is_not_taken_for_a_hand_edit() {
    let dir = TempDir::new("reread-fails");
    let path = dir.words();
    std::fs::write(&path, "Zenn\n").expect("seed");
    let read = read_current(&path, false).expect("read").expect("there");
    std::fs::remove_file(&path).expect("remove");
    std::fs::create_dir(&path).expect("folder in its place");
    assert_eq!(unchanged(&path, Some(&read)), Err(EditError::NotFile));
    std::fs::remove_dir(&path).expect("remove folder");
    symlink(dir.0.join("elsewhere.txt"), &path).expect("link");
    assert_eq!(unchanged(&path, Some(&read)), Err(EditError::Symlink));
}

#[test]
fn a_change_after_reading_is_noticed_before_the_rename() {
    let dir = TempDir::new("unchanged");
    let path = dir.words();
    assert!(unchanged_ok(&path, None));
    std::fs::write(&path, "Zenn\n").expect("seed");
    assert!(!unchanged_ok(&path, None));
    let read = read_current(&path, false).expect("read").expect("there");
    assert!(unchanged_ok(&path, Some(&read)));
    // Same size: on Windows the stamp may not move within one clock tick,
    // so the bytes decide.
    std::fs::write(&path, "Hono\n").expect("hand edit");
    let now = read_current(&path, false).expect("read").expect("there");
    assert!(
        !unchanged_ok(&path, Some(&read)),
        "read {read:?}, now {now:?}"
    );
}

/// A same-size edit that kept the stamp (Windows: within one tick of the
/// clock the change time comes from) is still noticed by its bytes.
#[test]
fn a_same_size_edit_that_keeps_the_stamp_is_noticed() {
    let dir = TempDir::new("same-stamp");
    let path = dir.words();
    std::fs::write(&path, "Hono\n").expect("seed");
    let (bytes, stamp) = read_current(&path, false).expect("read").expect("there");
    assert!(unchanged_ok(&path, Some(&(bytes, stamp))));
    assert!(!unchanged_ok(&path, Some(&(b"Zenn\n".to_vec(), stamp))));
}

#[cfg(unix)]
#[test]
fn a_symlink_is_listed_but_never_rewritten() {
    let dir = TempDir::new("symlink");
    let managed = dir.0.join("managed.txt");
    std::fs::write(&managed, "Zenn\n").expect("seed");
    let path = dir.words();
    symlink(&managed, &path).expect("link");
    let list = list(&path).expect("list");
    assert_eq!(list.entries, ["Zenn"]);
    assert_eq!(list.blocked, Some(EditError::Symlink));
    assert_eq!(add(&path, "Hono"), Err(EditError::Symlink));
    assert_eq!(remove(&path, "Zenn"), Err(EditError::Symlink));
    assert_eq!(read(&managed), "Zenn\n");
    let metadata = std::fs::symlink_metadata(&path).expect("still there");
    assert!(metadata.file_type().is_symlink());
}

#[cfg(unix)]
#[test]
fn a_dangling_symlink_is_not_replaced() {
    let dir = TempDir::new("dangling");
    let path = dir.words();
    symlink(dir.0.join("gone.txt"), &path).expect("link");
    assert_eq!(add(&path, "Zenn"), Err(EditError::Symlink));
    assert!(!dir.0.join("gone.txt").exists());
}

#[cfg(unix)]
#[test]
fn something_that_is_not_a_regular_file_is_neither_read_nor_written() {
    let dir = TempDir::new("not-file");
    let path = dir.words();
    std::fs::create_dir(&path).expect("folder");
    assert_eq!(list(&path), Err(EditError::NotFile));
    assert_eq!(add(&path, "Zenn"), Err(EditError::NotFile));
    std::fs::remove_dir(&path).expect("remove folder");
    let made = std::process::Command::new("/usr/bin/mkfifo")
        .arg(&path)
        .status()
        .expect("run mkfifo");
    assert!(made.success());
    assert_eq!(list(&path), Err(EditError::NotFile));
    assert_eq!(add(&path, "Zenn"), Err(EditError::NotFile));
    assert!(!std::fs::metadata(&path).expect("fifo").is_file());
}

#[test]
fn a_refused_word_leaves_the_file_alone() {
    let dir = TempDir::new("refused");
    let path = dir.words();
    std::fs::write(&path, "Zenn\n").expect("seed");
    assert_eq!(add(&path, "zenn"), Err(EditError::Duplicate));
    assert_eq!(add(&path, "Ho\nno"), Err(EditError::Control));
    assert_eq!(remove(&path, "Hono"), Err(EditError::NotFound));
    assert_eq!(read(&path), "Zenn\n");
    assert_eq!(
        remove(&dir.0.join("missing.txt"), "Zenn"),
        Err(EditError::NotFound)
    );
    assert!(!dir.0.join("missing.txt").exists());
}

#[test]
fn a_file_over_the_size_limit_is_refused() {
    let dir = TempDir::new("too-large");
    let path = dir.words();
    std::fs::write(&path, vec![b'#'; MAX_FILE_BYTES + 1]).expect("seed");
    assert_eq!(list(&path), Err(TOO_LARGE));
    assert_eq!(add(&path, "Zenn"), Err(TOO_LARGE));
}

fn replaced_entries(refresh: Refresh) -> Vec<String> {
    let Refresh::Replaced { words, .. } = refresh else {
        panic!("expected new words, got {refresh:?}");
    };
    words.entries().map(|(_, entry)| entry.to_owned()).collect()
}

#[test]
fn the_worker_picks_up_each_change_on_its_next_refresh() {
    let dir = TempDir::new("reload");
    let path = dir.words();
    std::fs::write(&path, "Zenn\n").expect("seed");
    let mut file = UserWordsFile::new(path.clone());
    assert_eq!(replaced_entries(file.refresh()), ["Zenn"]);
    assert!(matches!(file.refresh(), Refresh::Unchanged));
    add(&path, "Hono").expect("add");
    assert_eq!(replaced_entries(file.refresh()), ["Zenn", "Hono"]);
    remove(&path, "Zenn").expect("remove");
    assert_eq!(replaced_entries(file.refresh()), ["Hono"]);
    assert!(matches!(file.refresh(), Refresh::Unchanged));
}

#[test]
fn log_lines_carry_counts_and_kinds_but_no_words() {
    let dir = TempDir::new("log");
    let path = dir.words();
    let done = add(&path, "Kibako");
    let line = log_line("add", &done);
    assert_eq!(line, "user_words edit op=add entries=1 skipped=0");
    let refused = add(&path, "kibako");
    let line = log_line("add", &refused);
    assert_eq!(line, "user_words edit failed op=add kind=duplicate");
    assert!(!line.to_lowercase().contains("kibako"));
}

/// The same file rules on Windows: DACLs for modes, a folder for "not a
/// regular file" (Windows has no FIFO a path can name), and a file symlink
/// only where Developer Mode allows one.
#[cfg(windows)]
mod windows {
    use super::*;
    use crate::platform::os::fs::testing::{
        open_to_others, others, owner_only, symlink_file, wof_compress,
    };

    #[test]
    fn a_wof_compressed_file_is_read_as_its_content() {
        let dir = TempDir::new("win-wof");
        let path = dir.words();
        let padding = "# a made-up note to make the file worth compressing\n".repeat(300);
        std::fs::write(&path, format!("Zenn\n{padding}Hono\n")).expect("seed");
        wof_compress(&path);
        let list = list(&path).expect("list");
        assert_eq!(list.entries, ["Zenn", "Hono"]);
        assert_eq!(list.blocked, None);
    }

    #[test]
    fn add_to_a_missing_file_creates_it_with_the_header() {
        let dir = TempDir::new("win-add-missing");
        open_to_others(&dir.0);
        let list = add(&dir.words(), "Zenn").expect("add");
        assert_eq!(list.entries, ["Zenn"]);
        assert_eq!(read(&dir.words()), format!("{}Zenn\n", header()));
        assert!(owner_only(&dir.words()), "{:?}", others(&dir.words()));
    }

    #[test]
    fn add_and_remove_rewrite_the_file_and_keep_the_other_lines() {
        let dir = TempDir::new("win-add-remove");
        let path = dir.words();
        std::fs::write(&path, "# mine\n\nZenn\nde\n").expect("seed");
        open_to_others(&path);
        let list = add(&path, "Hono").expect("add");
        assert_eq!(list.entries, ["Zenn", "Hono"]);
        assert_eq!(list.skipped, 1);
        assert_eq!(read(&path), "# mine\n\nZenn\nde\nHono\n");
        assert!(owner_only(&path), "{:?}", others(&path));
        let list = remove(&path, "Zenn").expect("remove");
        assert_eq!(list.entries, ["Hono"]);
        assert_eq!(read(&path), "# mine\n\nde\nHono\n");
        assert!(!path.with_file_name("words.txt.tmp").exists());
    }

    #[test]
    fn a_symlink_is_listed_but_never_rewritten() {
        let dir = TempDir::new("win-symlink");
        let managed = dir.0.join("managed.txt");
        std::fs::write(&managed, "Zenn\n").expect("seed");
        let path = dir.words();
        if !symlink_file(&path, &managed) {
            return;
        }
        let list = list(&path).expect("list");
        assert_eq!(list.entries, ["Zenn"]);
        assert_eq!(list.blocked, Some(EditError::Symlink));
        assert_eq!(add(&path, "Hono"), Err(EditError::Symlink));
        assert_eq!(remove(&path, "Zenn"), Err(EditError::Symlink));
        assert_eq!(read(&managed), "Zenn\n");
    }

    #[test]
    fn a_dangling_symlink_is_not_replaced() {
        let dir = TempDir::new("win-dangling");
        let path = dir.words();
        if !symlink_file(&path, &dir.0.join("gone.txt")) {
            return;
        }
        assert_eq!(add(&path, "Zenn"), Err(EditError::Symlink));
        assert!(!dir.0.join("gone.txt").exists());
    }

    #[test]
    fn a_folder_is_neither_read_nor_written() {
        let dir = TempDir::new("win-not-file");
        let path = dir.words();
        std::fs::create_dir(&path).expect("folder");
        assert_eq!(list(&path), Err(EditError::NotFile));
        assert_eq!(add(&path, "Zenn"), Err(EditError::NotFile));
        assert!(path.is_dir());
    }
}
