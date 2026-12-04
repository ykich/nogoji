//! Private, crash-safe file writes for nogoji's own files.
//!
//! - Directories are created `0700`, files written `0600`.
//! - A write goes to a fresh temporary file (`O_EXCL`, so a planted
//!   symlink is never followed) and is renamed over the target.
//! - A target that is a symlink is refused rather than replaced: the file is
//!   probably managed elsewhere (e.g. by chezmoi), and replacing the link
//!   with a plain file would silently detach it.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::log;
use crate::platform::os::fs as os_fs;
use crate::platform::PrivateFile;

const TEMP_SUFFIX: &str = ".tmp";

#[derive(Debug)]
pub enum WriteError {
    /// The target is a symlink; it was left alone.
    Symlink(PathBuf),
    /// The target exists but is not a regular file (a FIFO, a folder, …).
    NotRegularFile(PathBuf),
    /// The target changed before the rename; nothing was replaced.
    Changed(PathBuf),
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl std::fmt::Display for WriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Symlink(path) => write!(
                f,
                "{} はシンボリックリンクなので書き換えません。リンク先のファイルを直接編集してください。",
                path.display()
            ),
            Self::NotRegularFile(path) => {
                write!(f, "{} は普通のファイルではないため書き込みません。", path.display())
            }
            Self::Changed(path) => {
                write!(f, "{} が書き込みの途中で変わったため書き込みません。", path.display())
            }
            Self::Io { path, source } => {
                write!(f, "{} に書き込めません。{source}", path.display())
            }
        }
    }
}

impl std::error::Error for WriteError {}

/// Creates `path` (and missing parents) with mode `0700` for the new
/// directories. An existing directory keeps its mode.
pub fn create_private_dir(path: &Path) -> std::io::Result<()> {
    os_fs::create_private_dir(path)
}

/// Like [`create_private_dir`], and also tightens an existing directory to
/// `0700`. Only for directories that belong to nogoji alone. A symlinked
/// directory is left as it is: its target belongs to whoever made the link.
pub fn ensure_private_dir(path: &Path) -> std::io::Result<()> {
    create_private_dir(path)?;
    if is_symlink(path) {
        log::line(&format!(
            "{} is a symlink; its permissions are left unchanged",
            path.display()
        ));
        return Ok(());
    }
    os_fs::restrict_dir(path)
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(TEMP_SUFFIX);
    path.with_file_name(name)
}

/// Writes `bytes` to `path` as a `0600` file via temp file + rename.
pub fn write_private_atomically(path: &Path, bytes: &[u8]) -> Result<(), WriteError> {
    write_private_atomically_if(path, bytes, || true)
}

/// Like [`write_private_atomically`], but asks `still_current` right before
/// the rename (after the temp file is written and synced). If it says no, the
/// temp file is removed, the target is left alone and [`WriteError::Changed`]
/// is returned. For read-modify-write of a file someone may edit by hand.
pub fn write_private_atomically_if(
    path: &Path,
    bytes: &[u8],
    still_current: impl FnOnce() -> bool,
) -> Result<(), WriteError> {
    if is_symlink(path) {
        return Err(WriteError::Symlink(path.to_path_buf()));
    }
    let temp = temp_path(path);
    let as_error = |source| WriteError::Io {
        path: path.to_path_buf(),
        source,
    };
    // A leftover temp file (or a planted link) is removed, never followed.
    match std::fs::remove_file(&temp) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(as_error(error)),
    }
    let file = os_fs::create_private_file(&temp, PrivateFile::Temp).map_err(as_error)?;
    // The temp file is ours from here: on any failure it is closed, then
    // removed, and the first error is returned.
    let outcome = write_and_close(file, bytes)
        .map_err(as_error)
        .and_then(|()| {
            if still_current() {
                Ok(())
            } else {
                Err(WriteError::Changed(path.to_path_buf()))
            }
        })
        .and_then(|()| std::fs::rename(&temp, path).map_err(as_error));
    if outcome.is_err() {
        discard_temp(&temp);
    }
    outcome
}

/// Writes and syncs `bytes`, and closes the file either way (it is dropped
/// here), so the rename or removal that follows never meets an open handle.
fn write_and_close(mut file: std::fs::File, bytes: &[u8]) -> std::io::Result<()> {
    file.write_all(bytes).and_then(|()| file.sync_all())
}

/// Removes the temp file of a write that failed. A failed removal is only
/// logged: the caller returns the error that stopped the write.
fn discard_temp(temp: &Path) {
    match std::fs::remove_file(temp) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => log::line(&format!(
            "{} could not be removed after a failed write: {error}",
            temp.display()
        )),
    }
}

/// Appends `line` (which should end in `\n`) to a `0600` file, creating it.
/// Never follows a symlink. If a crash left the last line unfinished, a
/// newline is written first, so the new line stays a line of its own.
pub fn append_line_private(path: &Path, line: &[u8]) -> Result<(), WriteError> {
    if is_symlink(path) {
        return Err(WriteError::Symlink(path.to_path_buf()));
    }
    let as_error = |source| WriteError::Io {
        path: path.to_path_buf(),
        source,
    };
    // See PrivateFile::AppendLog: a symlink is refused, a FIFO does not
    // block (it is refused below).
    let mut file = os_fs::create_private_file(path, PrivateFile::AppendLog).map_err(|source| {
        if os_fs::is_symlink_refusal(&source) {
            WriteError::Symlink(path.to_path_buf())
        } else {
            as_error(source)
        }
    })?;
    check_opened_file(&file, path)?;
    let mut bytes = Vec::with_capacity(line.len() + 1);
    if !ends_with_newline(&mut file).map_err(as_error)? {
        bytes.push(b'\n');
    }
    bytes.extend_from_slice(line);
    // One write on an O_APPEND file: the line lands whole at the end.
    file.write_all(&bytes)
        .and_then(|()| file.sync_all())
        .map_err(as_error)
}

/// The opened file must be a regular file; one others may use (for example
/// a file someone made by hand) is narrowed to its owner.
fn check_opened_file(file: &std::fs::File, path: &Path) -> Result<(), WriteError> {
    let as_error = |source| WriteError::Io {
        path: path.to_path_buf(),
        source,
    };
    let metadata = file.metadata().map_err(as_error)?;
    if !metadata.file_type().is_file() {
        return Err(WriteError::NotRegularFile(path.to_path_buf()));
    }
    if let Some(tightened) = os_fs::tighten_file(file, &metadata).map_err(as_error)? {
        log::line(&format!("{} {tightened}", path.display()));
    }
    Ok(())
}

/// True for an empty file or one whose last byte is `\n`.
fn ends_with_newline(file: &mut std::fs::File) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    if file.metadata()?.len() == 0 {
        return Ok(true);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0u8; 1];
    file.read_exact(&mut last)?;
    Ok(last[0] == b'\n')
}

fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::platform::os::fs::{PRIVATE_DIR_MODE, PRIVATE_FILE_MODE};
    #[cfg(unix)]
    use std::fs::Permissions;
    #[cfg(unix)]
    use std::os::unix::fs::{symlink, PermissionsExt};

    /// A fresh directory under the system temp dir, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("nogoji-fsutil-test-{name}-{}", std::process::id()));
            if path.exists() {
                std::fs::remove_dir_all(&path).expect("clean old test dir");
            }
            std::fs::create_dir_all(&path).expect("create test dir");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            // Best effort; a leftover temp dir is harmless.
            let _ignored = std::fs::remove_dir_all(&self.0);
        }
    }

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
    fn writes_the_content_as_a_private_file() {
        let dir = TempDir::new("write");
        let path = dir.0.join("config.toml");
        write_private_atomically(&path, b"a = 1\n").expect("write");
        assert_eq!(std::fs::read(&path).expect("read"), b"a = 1\n");
        assert_eq!(mode(&path), PRIVATE_FILE_MODE);
        assert!(!temp_path(&path).exists());
    }

    #[cfg(unix)]
    #[test]
    fn replaces_an_existing_file_and_tightens_its_mode() {
        let dir = TempDir::new("replace");
        let path = dir.0.join("config.toml");
        std::fs::write(&path, "old").expect("seed");
        std::fs::set_permissions(&path, Permissions::from_mode(0o644)).expect("chmod");
        write_private_atomically(&path, b"new").expect("write");
        assert_eq!(std::fs::read(&path).expect("read"), b"new");
        assert_eq!(mode(&path), PRIVATE_FILE_MODE);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_symlinked_target_and_leaves_the_link_target_alone() {
        let dir = TempDir::new("symlink");
        let managed = dir.0.join("managed.toml");
        std::fs::write(&managed, "managed").expect("seed");
        let path = dir.0.join("config.toml");
        symlink(&managed, &path).expect("link");
        let error = write_private_atomically(&path, b"new").expect_err("refused");
        assert!(matches!(error, WriteError::Symlink(_)));
        assert!(error.to_string().contains("シンボリックリンク"));
        assert_eq!(std::fs::read(&managed).expect("read"), b"managed");
        assert!(std::fs::symlink_metadata(&path)
            .expect("still there")
            .file_type()
            .is_symlink());
    }

    #[test]
    fn a_target_that_changed_before_the_rename_is_left_alone() {
        let dir = TempDir::new("changed");
        let path = dir.0.join("words.txt");
        std::fs::write(&path, "hand edit").expect("seed");
        let error = write_private_atomically_if(&path, b"stale", || false).expect_err("refused");
        assert!(matches!(error, WriteError::Changed(_)), "{error}");
        assert_eq!(std::fs::read(&path).expect("read"), b"hand edit");
        assert!(!temp_path(&path).exists());
        write_private_atomically_if(&path, b"new", || true).expect("write");
        assert_eq!(std::fs::read(&path).expect("read"), b"new");
    }

    /// The rename fails (a folder is at the target): the error is the
    /// rename's, and the temp file is gone.
    #[test]
    fn a_failed_rename_removes_the_temp_file() {
        let dir = TempDir::new("rename-fails");
        let path = dir.0.join("config.toml");
        std::fs::create_dir(&path).expect("mkdir");
        std::fs::write(path.join("inside"), b"keep").expect("seed");
        let error = write_private_atomically(&path, b"new").expect_err("refused");
        assert!(matches!(error, WriteError::Io { .. }), "{error}");
        assert!(!temp_path(&path).exists());
        assert_eq!(std::fs::read(path.join("inside")).expect("read"), b"keep");
    }

    #[cfg(unix)]
    #[test]
    fn a_planted_temp_symlink_is_not_followed() {
        let dir = TempDir::new("temp-link");
        let victim = dir.0.join("victim");
        std::fs::write(&victim, "victim").expect("seed");
        let path = dir.0.join("window-state.json");
        symlink(&victim, temp_path(&path)).expect("plant");
        write_private_atomically(&path, b"{}").expect("write");
        assert_eq!(std::fs::read(&victim).expect("read"), b"victim");
        assert_eq!(std::fs::read(&path).expect("read"), b"{}");
    }

    #[cfg(unix)]
    #[test]
    fn append_creates_a_private_file_and_adds_lines() {
        let dir = TempDir::new("append");
        let path = dir.0.join("feedback.jsonl");
        append_line_private(&path, b"{\"a\":1}\n").expect("first");
        append_line_private(&path, b"{\"a\":2}\n").expect("second");
        assert_eq!(
            std::fs::read(&path).expect("read"),
            b"{\"a\":1}\n{\"a\":2}\n"
        );
        assert_eq!(mode(&path), PRIVATE_FILE_MODE);
    }

    #[test]
    fn append_after_a_torn_last_line_starts_on_a_new_line() {
        let dir = TempDir::new("append-torn");
        let path = dir.0.join("feedback.jsonl");
        std::fs::write(&path, b"{\"a\":1}\n{\"broken").expect("seed");
        append_line_private(&path, b"{\"a\":2}\n").expect("append");
        assert_eq!(
            std::fs::read(&path).expect("read"),
            b"{\"a\":1}\n{\"broken\n{\"a\":2}\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn append_refuses_something_that_is_not_a_regular_file() {
        let dir = TempDir::new("append-fifo");
        let path = dir.0.join("feedback.jsonl");
        let made = std::process::Command::new("/usr/bin/mkfifo")
            .arg(&path)
            .status()
            .expect("run mkfifo");
        assert!(made.success());
        let error = append_line_private(&path, b"x\n").expect_err("refused");
        assert!(matches!(error, WriteError::NotRegularFile(_)), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn append_tightens_a_file_that_is_readable_by_others() {
        let dir = TempDir::new("append-mode");
        let path = dir.0.join("feedback.jsonl");
        std::fs::write(&path, b"{}\n").expect("seed");
        std::fs::set_permissions(&path, Permissions::from_mode(0o644)).expect("chmod");
        append_line_private(&path, b"{}\n").expect("append");
        assert_eq!(mode(&path), PRIVATE_FILE_MODE);
    }

    #[cfg(unix)]
    #[test]
    fn append_refuses_a_symlink_and_leaves_its_target_alone() {
        let dir = TempDir::new("append-link");
        let target = dir.0.join("elsewhere");
        std::fs::write(&target, b"keep").expect("seed");
        let path = dir.0.join("feedback.jsonl");
        symlink(&target, &path).expect("link");
        let error = append_line_private(&path, b"x\n").expect_err("refused");
        assert!(matches!(error, WriteError::Symlink(_)));
        assert_eq!(std::fs::read(&target).expect("read"), b"keep");
    }

    #[cfg(windows)]
    mod windows {
        use super::*;
        use crate::platform::os::fs::testing::{
            junction, open_to_others, others, owner_only, wof_compress,
        };

        #[test]
        fn append_adds_to_a_wof_compressed_log() {
            let dir = TempDir::new("win-wof-append");
            let path = dir.0.join("feedback.jsonl");
            let old = "{\"made_up\":true}\n".repeat(1_000);
            std::fs::write(&path, &old).expect("seed");
            wof_compress(&path);
            append_line_private(&path, b"{}\n").expect("append");
            assert_eq!(
                std::fs::read_to_string(&path).expect("read"),
                format!("{old}{{}}\n")
            );
        }

        #[test]
        fn writes_the_content_as_a_private_file() {
            let dir = TempDir::new("win-write");
            open_to_others(&dir.0);
            let path = dir.0.join("config.toml");
            write_private_atomically(&path, b"a = 1\n").expect("write");
            assert_eq!(std::fs::read(&path).expect("read"), b"a = 1\n");
            assert!(owner_only(&path), "{:?}", others(&path));
            assert!(!temp_path(&path).exists());
        }

        #[test]
        fn replaces_an_existing_file_others_may_use_with_a_private_one() {
            let dir = TempDir::new("win-replace");
            let path = dir.0.join("config.toml");
            std::fs::write(&path, "old").expect("seed");
            open_to_others(&path);
            write_private_atomically(&path, b"new").expect("write");
            assert_eq!(std::fs::read(&path).expect("read"), b"new");
            assert!(owner_only(&path), "{:?}", others(&path));
        }

        #[test]
        fn refuses_a_junction_target_and_leaves_it_alone() {
            let dir = TempDir::new("win-junction");
            let managed = dir.0.join("managed");
            std::fs::create_dir(&managed).expect("mkdir");
            let path = dir.0.join("config.toml");
            junction(&path, &managed);
            let error = write_private_atomically(&path, b"new").expect_err("refused");
            assert!(matches!(error, WriteError::Symlink(_)));
            assert!(std::fs::symlink_metadata(&path)
                .expect("still there")
                .file_type()
                .is_symlink());
            let error = append_line_private(&path, b"x\n").expect_err("refused");
            assert!(matches!(error, WriteError::Symlink(_)));
            assert_eq!(std::fs::read_dir(&managed).expect("list").count(), 0);
        }

        #[test]
        fn a_planted_temp_junction_is_not_followed() {
            let dir = TempDir::new("win-temp-link");
            let victim = dir.0.join("victim");
            std::fs::create_dir(&victim).expect("mkdir");
            let path = dir.0.join("window-state.json");
            junction(&temp_path(&path), &victim);
            // `remove_file` cannot remove a folder link on Windows, so the
            // write stops (macOS removes the planted link and goes on).
            // Either way nothing lands in the link's target.
            let error = write_private_atomically(&path, b"{}").expect_err("stops");
            assert!(matches!(error, WriteError::Io { .. }), "{error}");
            assert_eq!(std::fs::read_dir(&victim).expect("list").count(), 0);
            assert!(!path.exists());
        }

        #[test]
        fn append_creates_a_private_file_and_adds_lines() {
            let dir = TempDir::new("win-append");
            open_to_others(&dir.0);
            let path = dir.0.join("feedback.jsonl");
            append_line_private(&path, b"{\"a\":1}\n").expect("first");
            append_line_private(&path, b"{\"a\":2}\n").expect("second");
            assert_eq!(
                std::fs::read(&path).expect("read"),
                b"{\"a\":1}\n{\"a\":2}\n"
            );
            assert!(owner_only(&path), "{:?}", others(&path));
        }

        #[test]
        fn append_tightens_a_file_others_may_use() {
            let dir = TempDir::new("win-append-acl");
            let path = dir.0.join("feedback.jsonl");
            std::fs::write(&path, b"{}\n").expect("seed");
            open_to_others(&path);
            append_line_private(&path, b"{}\n").expect("append");
            assert!(owner_only(&path), "{:?}", others(&path));
        }

        #[test]
        fn append_refuses_a_folder() {
            let dir = TempDir::new("win-append-dir");
            let path = dir.0.join("feedback.jsonl");
            std::fs::create_dir(&path).expect("mkdir");
            append_line_private(&path, b"x\n").expect_err("refused");
        }

        #[test]
        fn directories_are_created_private() {
            let dir = TempDir::new("win-dirs");
            open_to_others(&dir.0);
            let nested = dir.0.join("nogoji").join("models");
            create_private_dir(&nested).expect("create");
            assert!(owner_only(&nested), "{:?}", others(&nested));
            assert!(owner_only(&dir.0.join("nogoji")));
        }

        #[test]
        fn ensure_private_dir_leaves_a_junction_alone() {
            let dir = TempDir::new("win-dir-link");
            let elsewhere = dir.0.join("elsewhere");
            std::fs::create_dir(&elsewhere).expect("mkdir");
            open_to_others(&elsewhere);
            let link = dir.0.join("nogoji");
            junction(&link, &elsewhere);
            ensure_private_dir(&link).expect("ensure");
            assert!(!owner_only(&elsewhere), "the link target keeps its DACL");
        }

        #[test]
        fn ensure_private_dir_tightens_an_existing_directory() {
            let dir = TempDir::new("win-tighten");
            let own = dir.0.join("nogoji");
            std::fs::create_dir(&own).expect("mkdir");
            open_to_others(&own);
            ensure_private_dir(&own).expect("ensure");
            assert!(owner_only(&own), "{:?}", others(&own));
        }
    }

    #[cfg(unix)]
    #[test]
    fn directories_are_created_private() {
        let dir = TempDir::new("dirs");
        let nested = dir.0.join("nogoji").join("models");
        create_private_dir(&nested).expect("create");
        assert_eq!(mode(&nested), PRIVATE_DIR_MODE);
        assert_eq!(mode(&dir.0.join("nogoji")), PRIVATE_DIR_MODE);
    }

    #[cfg(unix)]
    #[test]
    fn ensure_private_dir_leaves_a_symlinked_directory_alone() {
        let dir = TempDir::new("dir-link");
        let elsewhere = dir.0.join("elsewhere");
        std::fs::create_dir(&elsewhere).expect("create");
        std::fs::set_permissions(&elsewhere, Permissions::from_mode(0o755)).expect("chmod");
        let link = dir.0.join("nogoji");
        symlink(&elsewhere, &link).expect("link");
        ensure_private_dir(&link).expect("ensure");
        assert_eq!(mode(&elsewhere), 0o755);
    }

    #[cfg(unix)]
    #[test]
    fn ensure_private_dir_tightens_an_existing_directory() {
        let dir = TempDir::new("tighten");
        let own = dir.0.join("nogoji");
        std::fs::create_dir(&own).expect("create");
        std::fs::set_permissions(&own, Permissions::from_mode(0o755)).expect("chmod");
        ensure_private_dir(&own).expect("ensure");
        assert_eq!(mode(&own), PRIVATE_DIR_MODE);
    }
}
