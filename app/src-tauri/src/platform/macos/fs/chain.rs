//! Whether anyone but the user (or root) could rename or replace one of
//! the folders on the way to a models folder or a model file, or the file
//! itself (Q133). Someone who can could move the real folder away between
//! nogoji's checks and its use, and put one of the same name in its place,
//! holding a fake model of the same size.
//!
//! The path is resolved one name at a time, the way the kernel does it, and
//! every name passed is looked at with `lstat`: `/`, each folder down to the
//! end, each symlink, and every folder on the way to each link's target (a
//! link to a link included). Comparing only the path as written and the
//! canonical path would miss a folder that is passed only in the middle of
//! resolving a link.
//!
//! - A folder passed on the way passes when root or the user owns it, and
//!   group and others cannot write to it, or can only because of the
//!   sticky bit (`/tmp`, `/Users/Shared`: there nobody but its owner may
//!   rename an entry, and each entry's owner is checked next).
//! - The last folder (the models folder, or the nearest one that exists
//!   when the rest is missing) and a model file get no sticky exemption:
//!   anyone could add a model file to such a folder, or write to the file.
//! - A symlink passes when root or the user owns it. Its own mode bits say
//!   nothing on macOS; who may replace it is up to the folder it is in,
//!   which is checked too.
//! - A name that does not exist ends the walk: the last folder that exists
//!   is judged as the last folder, and the caller creates (download) or
//!   reports (load) what is missing.
//! - A volume mounted with `noowners` (`MNT_IGNORE_OWNERSHIP`, Finder's
//!   "Ignore ownership on this volume") reports the current user as the
//!   owner of everything, so the owner checks say nothing there: such a
//!   folder or file is refused with a reason of its own. Seen on this Mac
//!   (2026-12-06): an HFS dmg, an exFAT and a FAT32 disk image were all
//!   mounted that way.
//! - A model file's link count is not checked: any local user who can reach
//!   the file may add a hard link to it (macOS has no protected hard
//!   links), so requiring one would let them stop nogoji, while another
//!   name for the same file gives them nothing the owner and mode checks
//!   do not already deny.
//! - ACLs are not read: a folder whose mode keeps others out but whose ACL
//!   lets another user add or delete entries passes. Accepted; only the
//!   owner or root can add an ACL entry, and the one seen on the default
//!   path, the home folder's "everyone deny delete", only takes rights away.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use super::{volume_of, GROUP_OTHER_WRITE};
use crate::platform::ChainCheck;

/// `S_ISVTX`: in a folder with it, only an entry's owner (or the folder's,
/// or root) may rename or delete the entry.
const STICKY: u32 = 0o1000;
/// Links followed before the walk gives up (`MAXSYMLINKS` on macOS).
const MAX_LINKS: usize = 32;
/// The owner nobody but the system acts as.
const ROOT: u32 = 0;
/// `statfs` `f_flags`: the volume reports the current user as every
/// file's owner (a positive bit, so the cast keeps it).
const IGNORE_OWNERSHIP: u32 = libc::MNT_IGNORE_OWNERSHIP as u32;

fn owner_trusted(uid: u32, euid: u32) -> bool {
    uid == ROOT || uid == euid
}

/// True when a folder passed on the way, owned by `uid` with `mode`, lets
/// anyone but root and `euid` rename or replace what is in it: someone
/// else owns it, or group or others may write to it without the sticky
/// bit.
pub(crate) fn others_can_replace(uid: u32, mode: u32, euid: u32) -> bool {
    let others_write = mode & GROUP_OTHER_WRITE != 0 && mode & STICKY == 0;
    !owner_trusted(uid, euid) || others_write
}

/// True when the last folder or a model file, owned by `uid` with `mode`,
/// lets anyone but root and `euid` change it: someone else owns it, or
/// group or others may write to it, sticky bit or not.
pub(crate) fn others_can_change(uid: u32, mode: u32, euid: u32) -> bool {
    !owner_trusted(uid, euid) || mode & GROUP_OTHER_WRITE != 0
}

/// True when a volume with these `statfs` flags ignores ownership.
pub(crate) fn ignores_owners(mount_flags: u32) -> bool {
    mount_flags & IGNORE_OWNERSHIP != 0
}

/// What one name is, as `lstat` saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Folder,
    Link,
    /// A file, or anything else that is neither.
    Other,
}

/// One `lstat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Look {
    uid: u32,
    mode: u32,
    kind: Kind,
}

/// The looks the walk makes; the disk, or a made-up tree in tests.
trait Names {
    fn look(&self, path: &Path) -> io::Result<Look>;
    fn read_link(&self, path: &Path) -> io::Result<PathBuf>;
    fn ignores_owners(&self, path: &Path) -> io::Result<bool>;
}

struct Disk;

impl Names for Disk {
    fn look(&self, path: &Path) -> io::Result<Look> {
        let metadata = std::fs::symlink_metadata(path)?;
        let file_type = metadata.file_type();
        let kind = if file_type.is_symlink() {
            Kind::Link
        } else if file_type.is_dir() {
            Kind::Folder
        } else {
            Kind::Other
        };
        Ok(Look {
            uid: metadata.uid(),
            mode: metadata.mode(),
            kind,
        })
    }

    fn read_link(&self, path: &Path) -> io::Result<PathBuf> {
        std::fs::read_link(path)
    }

    fn ignores_owners(&self, path: &Path) -> io::Result<bool> {
        Ok(ignores_owners(volume_of(path)?.f_flags))
    }
}

/// What the walk ends at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Folder,
    File,
}

/// [`ChainCheck`] for the models folder `folder` (absolute) and every name
/// passed on the way to it (see the module). A folder that does not exist
/// yet is judged by the nearest one that does. `Err` when a name cannot be
/// looked at (other than "not there"), when a name on the way is not a
/// folder, or after too many links: the caller refuses. macOS: one `lstat`
/// per name passed, one `readlink` per link, one `statfs` per folder,
/// `geteuid`.
pub fn folder_chain(folder: &Path) -> io::Result<ChainCheck> {
    walk(folder, End::Folder, euid(), &Disk)
}

/// [`folder_chain`] for the folders on the way to the model file `file`,
/// and then the file itself (one more `statfs`). A missing file passes if
/// its folder does: the load then names the missing file. A name at the
/// end that is a folder is judged as one (the load refuses it).
pub fn file_chain(file: &Path) -> io::Result<ChainCheck> {
    walk(file, End::File, euid(), &Disk)
}

fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// One step of the walk: into a name, or up to the folder above.
enum Step {
    Into(OsString),
    Up,
}

fn steps(path: &Path) -> Vec<Step> {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(Step::Into(name.to_os_string())),
            Component::ParentDir => Some(Step::Up),
            Component::RootDir | Component::CurDir | Component::Prefix(_) => None,
        })
        .collect()
}

fn walk(path: &Path, end: End, euid: u32, names: &impl Names) -> io::Result<ChainCheck> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the models path is not absolute",
        ));
    }
    let root = PathBuf::from("/");
    let root_look = names.look(&root)?;
    if let Some(found) = passed_folder(&root, root_look, euid, names)? {
        return Ok(found);
    }
    // The folder resolved so far, and its look; it never holds a link, so
    // `..` is `pop`.
    let mut at = root.clone();
    let mut here = root_look;
    let mut to_go: VecDeque<Step> = steps(path).into();
    let mut links = 0;
    while let Some(step) = to_go.pop_front() {
        let Step::Into(name) = step else {
            // `/..` is `/`, as in the kernel. The folder above was judged
            // on the way down.
            at.pop();
            here = names.look(&at)?;
            continue;
        };
        let next = at.join(&name);
        let look = match names.look(&next) {
            Ok(look) => look,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(last_folder(at, here, euid));
            }
            Err(error) => return Err(error),
        };
        match look.kind {
            Kind::Folder => {
                if let Some(found) = passed_folder(&next, look, euid, names)? {
                    return Ok(found);
                }
                at = next;
                here = look;
            }
            Kind::Link => {
                if !owner_trusted(look.uid, euid) {
                    return Ok(ChainCheck::Open(next));
                }
                links += 1;
                if links > MAX_LINKS {
                    return Err(io::Error::from_raw_os_error(libc::ELOOP));
                }
                let target = names.read_link(&next)?;
                if target.has_root() {
                    at.clone_from(&root);
                    here = root_look;
                }
                for step in steps(&target).into_iter().rev() {
                    to_go.push_front(step);
                }
            }
            Kind::Other if end == End::File && to_go.is_empty() => {
                return model_file(next, look, euid, names);
            }
            Kind::Other => return Err(io::Error::from_raw_os_error(libc::ENOTDIR)),
        }
    }
    Ok(last_folder(at, here, euid))
}

/// A folder passed on the way: `None` when it passes.
fn passed_folder(
    path: &Path,
    look: Look,
    euid: u32,
    names: &impl Names,
) -> io::Result<Option<ChainCheck>> {
    if others_can_replace(look.uid, look.mode, euid) {
        return Ok(Some(ChainCheck::Open(path.to_path_buf())));
    }
    if names.ignores_owners(path)? {
        return Ok(Some(ChainCheck::NoOwners(path.to_path_buf())));
    }
    Ok(None)
}

/// The last folder (already passed on the way, so only its own rule).
fn last_folder(at: PathBuf, here: Look, euid: u32) -> ChainCheck {
    if others_can_change(here.uid, here.mode, euid) {
        ChainCheck::Open(at)
    } else {
        ChainCheck::Kept
    }
}

fn model_file(path: PathBuf, look: Look, euid: u32, names: &impl Names) -> io::Result<ChainCheck> {
    if others_can_change(look.uid, look.mode, euid) {
        return Ok(ChainCheck::Open(path));
    }
    if names.ignores_owners(&path)? {
        return Ok(ChainCheck::NoOwners(path));
    }
    Ok(ChainCheck::Kept)
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    const USER: u32 = 501;
    const OTHER: u32 = 502;

    #[test]
    fn who_can_replace_a_folder_on_the_way() {
        let table = [
            // (owner, mode, refused)
            (ROOT, 0o1777, false), // /tmp, /Users/Shared
            (ROOT, 0o777, true),
            (ROOT, 0o775, true), // /Applications (root:admin)
            (ROOT, 0o755, false),
            (OTHER, 0o755, true),
            (OTHER, 0o700, true),
            (OTHER, 0o1777, true),
            (USER, 0o700, false),
            (USER, 0o750, false), // the home folder
            (USER, 0o755, false),
            (USER, 0o775, true), // group staff is every local user
            (USER, 0o757, true),
            (USER, 0o1777, false),
        ];
        for (uid, mode, refused) in table {
            assert_eq!(
                others_can_replace(uid, mode, USER),
                refused,
                "uid={uid} mode={mode:o}"
            );
        }
        // Running as root, root's own folders are the user's.
        assert!(!others_can_replace(ROOT, 0o700, ROOT));
    }

    #[test]
    fn who_can_change_the_last_folder_or_a_model_file() {
        let table = [
            // (owner, mode, refused)
            (USER, 0o600, false), // a downloaded model
            (USER, 0o644, false), // one copied by hand
            (USER, 0o700, false),
            (ROOT, 0o644, false),
            (USER, 0o664, true),
            (USER, 0o646, true),
            (USER, 0o1777, true), // sticky helps nothing here
            (ROOT, 0o1777, true),
            (OTHER, 0o600, true),
            (OTHER, 0o644, true),
        ];
        for (uid, mode, refused) in table {
            assert_eq!(
                others_can_change(uid, mode, USER),
                refused,
                "uid={uid} mode={mode:o}"
            );
        }
    }

    #[test]
    fn a_volume_that_ignores_ownership_is_told_by_its_flag() {
        assert!(!ignores_owners(0));
        // MNT_LOCAL | MNT_JOURNALED: an ordinary internal volume.
        assert!(!ignores_owners(0x0000_1000 | 0x0080_0000));
        assert!(ignores_owners(0x0020_0000));
        assert!(ignores_owners(0x0020_1000));
    }

    /// A made-up tree: each path's owner, mode and (for a link) target, and
    /// the names on a volume that ignores ownership.
    #[derive(Default)]
    struct Tree {
        names: HashMap<PathBuf, (Look, Option<PathBuf>)>,
        no_owners: HashSet<PathBuf>,
    }

    impl Tree {
        fn put(mut self, path: &str, look: Look, target: Option<&str>) -> Self {
            self.names
                .insert(path.into(), (look, target.map(PathBuf::from)));
            self
        }

        fn folder(self, path: &str, uid: u32, mode: u32) -> Self {
            let kind = Kind::Folder;
            self.put(path, Look { uid, mode, kind }, None)
        }

        fn file(self, path: &str, uid: u32, mode: u32) -> Self {
            let kind = Kind::Other;
            self.put(path, Look { uid, mode, kind }, None)
        }

        fn link(self, path: &str, uid: u32, target: &str) -> Self {
            let (mode, kind) = (0o755, Kind::Link);
            self.put(path, Look { uid, mode, kind }, Some(target))
        }

        fn ignoring_owners(mut self, path: &str) -> Self {
            self.no_owners.insert(path.into());
            self
        }

        /// The default models folder's chain, with the modes this Mac
        /// showed (2026-12-06).
        fn default_path() -> Self {
            Self::default()
                .folder("/", ROOT, 0o755)
                .folder("/Users", ROOT, 0o755)
                .folder("/Users/u", USER, 0o750)
                .folder("/Users/u/Library", USER, 0o755)
                .folder("/Users/u/Library/Application Support", USER, 0o755)
                .folder("/Users/u/Library/Application Support/nogoji", USER, 0o700)
                .folder(MODELS, USER, 0o700)
        }
    }

    impl Names for Tree {
        fn look(&self, path: &Path) -> io::Result<Look> {
            self.names
                .get(path)
                .map(|(look, _)| *look)
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        }

        fn read_link(&self, path: &Path) -> io::Result<PathBuf> {
            self.names
                .get(path)
                .and_then(|(_, target)| target.clone())
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))
        }

        fn ignores_owners(&self, path: &Path) -> io::Result<bool> {
            Ok(self.no_owners.contains(path))
        }
    }

    fn check(tree: &Tree, folder: &str) -> Result<ChainCheck, io::ErrorKind> {
        walk(Path::new(folder), End::Folder, USER, tree).map_err(|error| error.kind())
    }

    fn check_file(tree: &Tree, file: &str) -> Result<ChainCheck, io::ErrorKind> {
        walk(Path::new(file), End::File, USER, tree).map_err(|error| error.kind())
    }

    fn open(path: &str) -> Result<ChainCheck, io::ErrorKind> {
        Ok(ChainCheck::Open(path.into()))
    }

    const MODELS: &str = "/Users/u/Library/Application Support/nogoji/models";
    const ZENZ: &str = "/Users/u/Library/Application Support/nogoji/models/zenz.gguf";

    #[test]
    fn the_default_models_folder_passes() {
        assert_eq!(check(&Tree::default_path(), MODELS), Ok(ChainCheck::Kept));
    }

    #[test]
    fn a_folder_above_that_others_can_change_is_named() {
        let tree = Tree::default_path().folder("/Users", ROOT, 0o777);
        assert_eq!(check(&tree, MODELS), open("/Users"));
        let tree = Tree::default_path().folder("/Users/u/Library", OTHER, 0o755);
        assert_eq!(check(&tree, MODELS), open("/Users/u/Library"));
        let tree = Tree::default_path().folder("/", OTHER, 0o755);
        assert_eq!(check(&tree, MODELS), open("/"));
        let tree = Tree::default_path().folder(MODELS, OTHER, 0o700);
        assert_eq!(check(&tree, MODELS), open(MODELS));
    }

    #[test]
    fn a_sticky_folder_above_passes_but_not_as_the_models_folder() {
        let tree = Tree::default_path()
            .folder("/Users/Shared", ROOT, 0o1777)
            .folder("/Users/Shared/models", USER, 0o700);
        assert_eq!(check(&tree, "/Users/Shared/models"), Ok(ChainCheck::Kept));
        assert_eq!(check(&tree, "/Users/Shared"), open("/Users/Shared"));
        // An entry someone else made in the sticky folder is theirs to
        // rename.
        let tree = tree.folder("/Users/Shared/models", OTHER, 0o755);
        assert_eq!(
            check(&tree, "/Users/Shared/models"),
            open("/Users/Shared/models")
        );
    }

    #[test]
    fn a_missing_folder_is_judged_by_the_nearest_one_that_exists() {
        // The first download: `nogoji/models` is not there yet.
        let tree = Tree::default_path();
        let first_run = "/Users/u/Library/Application Support/nogoji/models/new/deeper";
        assert_eq!(check(&tree, first_run), Ok(ChainCheck::Kept));
        // The nearest one gets no sticky exemption.
        let tree = tree.folder("/Users/Shared", ROOT, 0o1777);
        assert_eq!(
            check(&tree, "/Users/Shared/nogoji/models"),
            open("/Users/Shared")
        );
        // A missing link target the same way.
        let tree = tree.link("/Users/u/dangling", USER, "/Users/Shared/gone");
        assert_eq!(check(&tree, "/Users/u/dangling"), open("/Users/Shared"));
    }

    #[test]
    fn every_folder_on_the_way_through_links_is_checked() {
        // models -> /Volumes/a/hop, hop -> /Volumes/b/real: /Volumes/a is
        // passed only while resolving the first link.
        let tree = Tree::default_path()
            .folder("/Volumes", ROOT, 0o755)
            .folder("/Volumes/a", USER, 0o755)
            .folder("/Volumes/b", USER, 0o755)
            .folder("/Volumes/b/real", USER, 0o700)
            .link("/Volumes/a/hop", USER, "../b/real")
            .link("/Users/u/models", USER, "/Volumes/a/hop");
        assert_eq!(check(&tree, "/Users/u/models"), Ok(ChainCheck::Kept));

        let opened = tree.folder("/Volumes/a", USER, 0o777);
        assert_eq!(check(&opened, "/Users/u/models"), open("/Volumes/a"));
    }

    #[test]
    fn a_link_is_judged_by_its_owner_only() {
        let tree = Tree::default_path()
            .folder("/Users/Shared", ROOT, 0o1777)
            .link("/Users/Shared/models", USER, MODELS);
        assert_eq!(check(&tree, "/Users/Shared/models"), Ok(ChainCheck::Kept));
        let tree = tree.link("/Users/Shared/models", OTHER, MODELS);
        assert_eq!(
            check(&tree, "/Users/Shared/models"),
            open("/Users/Shared/models")
        );
    }

    /// A link to `/` ends the walk at `/`, and the last folder's rule (no
    /// sticky exemption) is applied to `/`, not to the link's folder.
    #[test]
    fn a_link_to_the_root_is_judged_as_the_root() {
        let tree = Tree::default_path()
            .folder("/", ROOT, 0o1777)
            .link("/Users/u/top", USER, "/");
        assert_eq!(check(&tree, "/Users/u/top"), open("/"));
    }

    /// `MAXSYMLINKS` links are followed; one more is a loop.
    #[test]
    fn up_to_32_links_are_followed() {
        let chain_of = |count: usize| {
            let mut tree = Tree::default_path();
            for index in 0..count {
                let target = if index + 1 == count {
                    MODELS.to_owned()
                } else {
                    format!("/Users/u/l{}", index + 1)
                };
                tree = tree.link(&format!("/Users/u/l{index}"), USER, &target);
            }
            tree
        };
        assert_eq!(check(&chain_of(32), "/Users/u/l0"), Ok(ChainCheck::Kept));
        let error = walk(Path::new("/Users/u/l0"), End::Folder, USER, &chain_of(33))
            .expect_err("too many links");
        assert_eq!(error.raw_os_error(), Some(libc::ELOOP));
    }

    #[test]
    fn what_cannot_be_walked_is_an_error() {
        let tree = Tree::default_path();
        assert_eq!(check(&tree, "models"), Err(io::ErrorKind::InvalidInput));
        let looped =
            tree.link("/Users/u/a", USER, "/Users/u/b")
                .link("/Users/u/b", USER, "/Users/u/a");
        let error = walk(Path::new("/Users/u/a"), End::Folder, USER, &looped).expect_err("loop");
        assert_eq!(error.raw_os_error(), Some(libc::ELOOP));
        let tree = Tree::default_path().file("/Users/u/file", USER, 0o600);
        for (path, end) in [
            ("/Users/u/file", End::Folder),
            ("/Users/u/file/x", End::Folder),
            ("/Users/u/file/x", End::File),
        ] {
            let error = walk(Path::new(path), end, USER, &tree).expect_err("not a folder");
            assert_eq!(error.raw_os_error(), Some(libc::ENOTDIR), "{path}");
        }
    }

    #[test]
    fn dot_dot_goes_up_from_where_a_link_led() {
        // /Users/u/to -> /Volumes/v/deep, so /Users/u/to/.. is /Volumes/v.
        let tree = Tree::default_path()
            .folder("/Volumes", ROOT, 0o755)
            .folder("/Volumes/v", USER, 0o700)
            .folder("/Volumes/v/deep", USER, 0o700)
            .link("/Users/u/to", USER, "/Volumes/v/deep");
        assert_eq!(check(&tree, "/Users/u/to/.."), Ok(ChainCheck::Kept));
        let tree = tree.folder("/Volumes/v", USER, 0o777);
        assert_eq!(check(&tree, "/Users/u/to/.."), open("/Volumes/v"));
    }

    #[test]
    fn a_volume_that_ignores_ownership_is_refused_on_the_way_or_at_the_file() {
        let tree = Tree::default_path()
            .folder("/Volumes", ROOT, 0o755)
            .folder("/Volumes/usb", USER, 0o755)
            .folder("/Volumes/usb/models", USER, 0o700)
            .ignoring_owners("/Volumes/usb")
            .ignoring_owners("/Volumes/usb/models");
        assert_eq!(
            check(&tree, "/Volumes/usb/models"),
            Ok(ChainCheck::NoOwners("/Volumes/usb".into()))
        );
        // A link from the home folder to it is followed there.
        let tree = tree.link("/Users/u/models", USER, "/Volumes/usb/models");
        assert_eq!(
            check(&tree, "/Users/u/models"),
            Ok(ChainCheck::NoOwners("/Volumes/usb".into()))
        );
        // A model file on such a volume, reached by a link from a folder
        // that passes.
        let tree = Tree::default_path()
            .file("/z.gguf", USER, 0o600)
            .ignoring_owners("/z.gguf")
            .link(ZENZ, USER, "/z.gguf");
        assert_eq!(
            check_file(&tree, ZENZ),
            Ok(ChainCheck::NoOwners("/z.gguf".into()))
        );
    }

    #[test]
    fn a_model_file_is_judged_by_its_owner_and_mode() {
        let tree = Tree::default_path().file(ZENZ, USER, 0o600);
        assert_eq!(check_file(&tree, ZENZ), Ok(ChainCheck::Kept));
        let tree = Tree::default_path().file(ZENZ, ROOT, 0o644);
        assert_eq!(check_file(&tree, ZENZ), Ok(ChainCheck::Kept));
        let tree = Tree::default_path().file(ZENZ, USER, 0o666);
        assert_eq!(check_file(&tree, ZENZ), open(ZENZ));
        let tree = Tree::default_path().file(ZENZ, OTHER, 0o644);
        assert_eq!(check_file(&tree, ZENZ), open(ZENZ));
        // In a sticky folder a file of the user's own passes: only its
        // owner may rename it there.
        let tree = Tree::default_path()
            .folder("/Users/Shared", ROOT, 0o1777)
            .file("/Users/Shared/z.gguf", USER, 0o644);
        assert_eq!(
            check_file(&tree, "/Users/Shared/z.gguf"),
            Ok(ChainCheck::Kept)
        );
        // Missing, it is left to the load, unless anyone could put it
        // there.
        assert_eq!(
            check_file(&Tree::default_path(), ZENZ),
            Ok(ChainCheck::Kept)
        );
        assert_eq!(
            check_file(&tree, "/Users/Shared/q.gguf"),
            open("/Users/Shared")
        );
    }

    /// A fresh folder under the system temp dir, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "nogoji-platform-chain-test-{name}-{}",
                std::process::id()
            ));
            if path.exists() {
                std::fs::remove_dir_all(&path).expect("clean old test dir");
            }
            std::fs::create_dir_all(&path).expect("create test dir");
            std::fs::set_permissions(&path, Permissions::from_mode(0o700)).expect("chmod");
            Self(path)
        }

        fn folder(&self, name: &str, mode: u32) -> PathBuf {
            let path = self.0.join(name);
            std::fs::create_dir_all(&path).expect("mkdir");
            std::fs::set_permissions(&path, Permissions::from_mode(mode)).expect("chmod");
            path
        }

        fn file(&self, name: &str, mode: u32) -> PathBuf {
            let path = self.0.join(name);
            std::fs::write(&path, b"x").expect("write");
            std::fs::set_permissions(&path, Permissions::from_mode(mode)).expect("chmod");
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            // Best effort; a leftover temp dir is harmless.
            let _ignored = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The name in `Open`: the temp folder is reached through
    /// `/var -> private/var`, so the walk names the resolved path.
    fn resolved(path: &Path) -> ChainCheck {
        ChainCheck::Open(path.canonicalize().expect("canonical"))
    }

    /// The real temp folder and everything above it pass (the download
    /// tests save there), and a folder others can write to is named.
    #[test]
    fn real_folders_under_the_temp_folder() {
        let dir = Scratch::new("real");
        let models = dir.folder("models", 0o700);
        assert_eq!(folder_chain(&models).expect("look"), ChainCheck::Kept);
        assert!(!Disk.ignores_owners(&models).expect("statfs"));

        let open_folder = dir.folder("open", 0o777);
        let inside = dir.folder("open/models", 0o700);
        assert_eq!(folder_chain(&inside).expect("look"), resolved(&open_folder));
        let sticky = dir.folder("sticky", 0o1777);
        let inside = dir.folder("sticky/models", 0o700);
        assert_eq!(folder_chain(&inside).expect("look"), ChainCheck::Kept);
        assert_eq!(folder_chain(&sticky).expect("look"), resolved(&sticky));

        // Not there yet: judged by the folder it would go in.
        let missing = dir.0.join("missing").join("models");
        assert_eq!(folder_chain(&missing).expect("look"), ChainCheck::Kept);
        let missing = open_folder.join("missing");
        assert_eq!(
            folder_chain(&missing).expect("look"),
            resolved(&open_folder)
        );
    }

    /// A link in the chain is followed, and the folders around its target,
    /// and the target itself, are checked as well as the ones around the
    /// link.
    #[test]
    fn a_real_link_in_the_chain() {
        let dir = Scratch::new("link");
        // Each folder made private, whatever the umask.
        dir.folder("open", 0o700);
        let target = dir.folder("open/real", 0o700);
        let link = dir.0.join("models");
        std::os::unix::fs::symlink(&target, &link).expect("link");
        assert_eq!(folder_chain(&link).expect("look"), ChainCheck::Kept);

        let open_folder = dir.folder("open", 0o777);
        assert_eq!(folder_chain(&link).expect("look"), resolved(&open_folder));

        dir.folder("open", 0o700);
        dir.folder("open/real", 0o777);
        assert_eq!(folder_chain(&link).expect("look"), resolved(&target));
    }

    #[test]
    fn real_model_files() {
        let dir = Scratch::new("files");
        let own = dir.file("own.gguf", 0o600);
        assert_eq!(file_chain(&own).expect("look"), ChainCheck::Kept);
        let shared = dir.file("shared.gguf", 0o666);
        assert_eq!(file_chain(&shared).expect("look"), resolved(&shared));
        let link = dir.0.join("linked.gguf");
        std::os::unix::fs::symlink(&shared, &link).expect("link");
        assert_eq!(file_chain(&link).expect("look"), resolved(&shared));
        assert_eq!(
            file_chain(&dir.0.join("missing.gguf")).expect("look"),
            ChainCheck::Kept
        );
    }
}
