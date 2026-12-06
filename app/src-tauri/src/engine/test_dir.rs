//! A scratch folder for the engine's tests.

use std::path::PathBuf;

/// A fresh folder under the system temp dir, only the user's (0700 on
/// Unix, so the Q133 check passes it), removed on drop.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("nogoji-engine-test-{name}-{}", std::process::id()));
        if path.exists() {
            std::fs::remove_dir_all(&path).expect("clean old test dir");
        }
        std::fs::create_dir_all(&path).expect("create test dir");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        }
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Best effort; a leftover temp dir is harmless.
        let _ignored = std::fs::remove_dir_all(&self.0);
    }
}
