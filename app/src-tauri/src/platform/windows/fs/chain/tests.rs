use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::super::testing::{junction, lock, open_to_others, readable_by_others, unlock};
use super::*;

/// A fresh folder under the system temp dir (made by this user, so only
/// the user, SYSTEM and Administrators may change it), removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("nogoji-chain-test-{name}-{}", std::process::id()));
        if path.exists() {
            std::fs::remove_dir_all(&path).expect("clean old test dir");
        }
        std::fs::create_dir_all(&path).expect("create test dir");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Best effort; a leftover temp dir is harmless.
        let _ignored = std::fs::remove_dir_all(&self.0);
    }
}

/// The disk, with no sync root anywhere.
fn no_sync() -> Disk<impl Fn(&Path) -> io::Result<bool>> {
    Disk {
        sync: |_: &Path| Ok(false),
    }
}

/// The disk, with `root` and everything in it a sync root.
fn synced_at(root: &Path) -> Disk<impl Fn(&Path) -> io::Result<bool> + '_> {
    Disk {
        sync: move |path: &Path| Ok(path.starts_with(root)),
    }
}

fn folder(path: &Path, names: &impl Names) -> io::Result<ChainCheck> {
    check(path, End::Folder, names)
}

fn file(path: &Path, names: &impl Names) -> io::Result<ChainCheck> {
    check(path, End::File, names)
}

#[test]
fn a_private_folder_and_what_is_missing_in_it_are_kept() {
    let dir = Scratch::new("private");
    assert_eq!(folder(&dir.0, &no_sync()).ok(), Some(ChainCheck::Kept));
    let missing = dir.0.join("models").join("deeper");
    assert_eq!(folder(&missing, &no_sync()).ok(), Some(ChainCheck::Kept));
    // The real query: Temp is in no sync root on this PC.
    assert_eq!(folder_chain(&dir.0).ok(), Some(ChainCheck::Kept));
}

#[test]
fn a_folder_others_can_write_to_is_open_also_when_the_rest_is_missing() {
    let dir = Scratch::new("open-last");
    let models = dir.0.join("models");
    std::fs::create_dir(&models).expect("mkdir");
    open_to_others(&models);
    assert_eq!(
        folder(&models, &no_sync()).ok(),
        Some(ChainCheck::Open(models.clone()))
    );
    // Missing below it: judged strictly as the last folder.
    assert_eq!(
        folder(&models.join("new"), &no_sync()).ok(),
        Some(ChainCheck::Open(models.clone()))
    );
    // Only readable by others: kept.
    readable_by_others(&models);
    assert_eq!(folder(&models, &no_sync()).ok(), Some(ChainCheck::Kept));
}

#[test]
fn a_folder_above_that_others_can_empty_is_open() {
    let dir = Scratch::new("open-above");
    let above = dir.0.join("above");
    let models = above.join("models");
    std::fs::create_dir(&above).expect("mkdir");
    crate::platform::os::fs::create_private_dir(&models).expect("private models");
    // Set on `above` only: `models` keeps its own protected DACL.
    open_to_others(&above);
    assert_eq!(
        folder(&models, &no_sync()).ok(),
        Some(ChainCheck::Open(above.clone()))
    );
    // Readable by others: nobody else can delete or rename what is in it.
    readable_by_others(&above);
    assert_eq!(folder(&models, &no_sync()).ok(), Some(ChainCheck::Kept));
}

#[test]
fn a_kept_junction_is_followed_and_its_target_chain_checked() {
    let dir = Scratch::new("junction");
    let elsewhere = dir.0.join("elsewhere");
    let target = elsewhere.join("target");
    std::fs::create_dir(&elsewhere).expect("mkdir");
    crate::platform::os::fs::create_private_dir(&target).expect("private target");
    let link = dir.0.join("models");
    junction(&link, &target);
    assert_eq!(folder(&link, &no_sync()).ok(), Some(ChainCheck::Kept));
    assert_eq!(
        folder(&link.join("missing"), &no_sync()).ok(),
        Some(ChainCheck::Kept)
    );

    // The target's folder above lets others rename what is in it: named
    // as the junction's target path shows it.
    open_to_others(&elsewhere);
    let found = folder(&link, &no_sync()).expect("looked");
    let ChainCheck::Open(open) = found else {
        panic!("not open: {found:?}");
    };
    assert_eq!(
        open.canonicalize().expect("canonical"),
        elsewhere.canonicalize().expect("canonical")
    );
    readable_by_others(&elsewhere);

    // The target itself is writable by others.
    open_to_others(&target);
    assert!(matches!(folder(&link, &no_sync()), Ok(ChainCheck::Open(_))));
}

#[test]
fn a_junction_others_can_change_is_open() {
    let dir = Scratch::new("open-junction");
    let target = dir.0.join("target");
    crate::platform::os::fs::create_private_dir(&target).expect("private target");
    let link = dir.0.join("models");
    junction(&link, &target);
    // On the junction itself (its DACL is set without following it).
    open_to_others(&link);
    assert_eq!(
        folder(&link.join("zenz.gguf"), &no_sync()).ok(),
        Some(ChainCheck::Open(link.clone()))
    );
}

#[test]
fn a_folder_in_a_sync_root_is_synced_by_the_first_one_passed() {
    let dir = Scratch::new("synced");
    let root = dir.0.join("OneDrive");
    let models = root.join("nogoji").join("models");
    std::fs::create_dir_all(&models).expect("mkdir");
    assert_eq!(
        folder(&models, &synced_at(&root)).ok(),
        Some(ChainCheck::Synced(root.clone()))
    );
    assert_eq!(
        file(&models.join("zenz.gguf"), &synced_at(&root)).ok(),
        Some(ChainCheck::Synced(root.clone()))
    );
    // Through a junction from outside the sync root to inside it.
    let link = dir.0.join("models");
    junction(&link, &models);
    // (The junction's target reads back as written, `C:\...`.)
    assert_eq!(
        folder(&link, &synced_at(&root)).ok(),
        Some(ChainCheck::Synced(root.clone()))
    );
}

#[test]
fn a_model_file_others_can_write_to_is_open() {
    let dir = Scratch::new("file");
    let model = dir.0.join("zenz.gguf");
    std::fs::write(&model, b"made-up model").expect("write");
    assert_eq!(file(&model, &no_sync()).ok(), Some(ChainCheck::Kept));
    open_to_others(&model);
    assert_eq!(
        file(&model, &no_sync()).ok(),
        Some(ChainCheck::Open(model.clone()))
    );
    // Missing: passes when its folder does (the load names it).
    assert_eq!(
        file(&dir.0.join("missing.gguf"), &no_sync()).ok(),
        Some(ChainCheck::Kept)
    );
    // A file where a folder is expected stops the walk.
    assert!(folder(&model, &no_sync()).is_err());
    assert!(file(&model.join("below"), &no_sync()).is_err());
}

#[test]
fn a_folder_that_cannot_be_read_or_a_relative_path_is_an_error() {
    let dir = Scratch::new("locked");
    let locked = dir.0.join("locked");
    std::fs::create_dir(&locked).expect("mkdir");
    lock(&locked);
    let result = folder(&locked.join("models"), &no_sync());
    unlock(&locked);
    assert_eq!(
        result.map_err(|error| error.kind()),
        Err(io::ErrorKind::PermissionDenied)
    );
    assert!(folder(Path::new(r"models\zenz"), &no_sync()).is_err());
    assert!(folder(Path::new(r"\models"), &no_sync()).is_err());
    // A sync root query that cannot answer refuses too.
    let failing = Disk {
        sync: |_: &Path| Err(io::Error::from(io::ErrorKind::Other)),
    };
    assert!(folder(&dir.0, &failing).is_err());
}

#[test]
fn kinds_follow_the_attributes_and_the_tag() {
    const DIR: u32 = 0x10;
    const REPARSE: u32 = 0x400;
    assert_eq!(kind_of(DIR, 0), Kind::Folder);
    assert_eq!(kind_of(0x20, 0), Kind::File);
    // Junction, symlink: links.
    assert_eq!(kind_of(DIR | REPARSE, 0xA000_0003), Kind::Link);
    assert_eq!(kind_of(REPARSE, 0xA000_000C), Kind::Link);
    // A cloud placeholder and an app execution alias.
    assert_eq!(
        kind_of(DIR | REPARSE, 0x9000_601A),
        Kind::Tagged(PathCheck::Synced)
    );
    assert_eq!(kind_of(REPARSE, 0x8000_001B), Kind::Tagged(PathCheck::Open));
    // A link with a cloud attribute is synced, not followed.
    assert_eq!(
        kind_of(REPARSE | 0x0040_0000, 0xA000_000C),
        Kind::Tagged(PathCheck::Synced)
    );
    // A compressed file is read by its permissions.
    assert_eq!(kind_of(REPARSE, 0x8000_0017), Kind::File);
}

/// A made-up tree: looks by path, link targets, sync roots.
#[derive(Default)]
struct Tree {
    looks: HashMap<PathBuf, Look>,
    links: HashMap<PathBuf, PathBuf>,
    /// Roots not on a fixed disk.
    removable: Vec<PathBuf>,
}

const KEPT_FOLDER: Look = Look {
    kind: Kind::Folder,
    owner_trusted: true,
    others_change: false,
    others_replace: false,
};

impl Tree {
    fn folder(mut self, path: &str) -> Self {
        self.looks.insert(PathBuf::from(path), KEPT_FOLDER);
        self
    }

    fn link(mut self, path: &str, target: &str) -> Self {
        self.looks.insert(
            PathBuf::from(path),
            Look {
                kind: Kind::Link,
                ..KEPT_FOLDER
            },
        );
        self.links
            .insert(PathBuf::from(path), PathBuf::from(target));
        self
    }

    fn file(mut self, path: &str) -> Self {
        self.looks.insert(
            PathBuf::from(path),
            Look {
                kind: Kind::File,
                ..KEPT_FOLDER
            },
        );
        self
    }

    fn tagged(mut self, path: &str, found: PathCheck) -> Self {
        self.looks.insert(
            PathBuf::from(path),
            Look {
                kind: Kind::Tagged(found),
                ..KEPT_FOLDER
            },
        );
        self
    }

    /// Owned by someone else (writes still closed to others).
    fn foreign(mut self, path: &str) -> Self {
        let look = self.looks.get_mut(Path::new(path)).expect("in the tree");
        look.owner_trusted = false;
        self
    }

    fn removable(mut self, root: &str) -> Self {
        self.removable.push(PathBuf::from(root));
        self
    }

    fn open(mut self, path: &str) -> Self {
        let look = self.looks.get_mut(Path::new(path)).expect("in the tree");
        look.others_replace = true;
        look.others_change = true;
        self
    }
}

impl Names for Tree {
    fn look(&self, path: &Path) -> io::Result<Look> {
        self.looks
            .get(path)
            .copied()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }

    fn read_link(&self, path: &Path) -> io::Result<PathBuf> {
        self.links
            .get(path)
            .cloned()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))
    }

    fn in_sync_root(&self, _path: &Path) -> io::Result<bool> {
        Ok(false)
    }

    fn on_fixed_drive(&self, root: &Path) -> io::Result<bool> {
        Ok(drive_root_name(root).is_some() && !self.removable.iter().any(|r| r == root))
    }
}

#[test]
fn relative_links_and_dots_resolve_from_the_link_s_folder() {
    let tree = Tree::default()
        .folder(r"C:\")
        .folder(r"C:\a")
        .folder(r"C:\a\b")
        .folder(r"C:\c")
        .link(r"C:\a\b\up", r"..\..\c")
        .open(r"C:\c");
    assert_eq!(
        folder(Path::new(r"C:\a\b\up\models"), &tree).ok(),
        Some(ChainCheck::Open(PathBuf::from(r"C:\c")))
    );
    // `..` in the path itself.
    assert_eq!(
        folder(Path::new(r"C:\a\..\c"), &tree).ok(),
        Some(ChainCheck::Open(PathBuf::from(r"C:\c")))
    );
    assert_eq!(
        folder(Path::new(r"C:\a\b\.\..\b"), &tree).ok(),
        Some(ChainCheck::Kept)
    );
}

#[test]
fn a_link_to_another_drive_checks_that_drive_s_root() {
    let tree = Tree::default()
        .folder(r"C:\")
        .folder(r"D:\")
        .folder(r"D:\models")
        .link(r"C:\models", r"D:\models")
        .open(r"D:\");
    assert_eq!(
        folder(Path::new(r"C:\models"), &tree).ok(),
        Some(ChainCheck::Open(PathBuf::from(r"D:\")))
    );
    // A target rooted without a drive (`\real`, or an NT name such as
    // `\Device\...`), or with a drive but no root: refused, not guessed.
    for target in [r"\real", r"\Device\HarddiskVolume2\real", r"D:real"] {
        let tree = Tree::default()
            .folder(r"C:\")
            .folder(r"C:\real")
            .link(r"C:\models", target);
        assert!(folder(Path::new(r"C:\models"), &tree).is_err(), "{target}");
    }
}

#[test]
fn a_link_loop_gives_up() {
    let tree = Tree::default()
        .folder(r"C:\")
        .link(r"C:\a", r"C:\b")
        .link(r"C:\b", r"C:\a");
    assert_eq!(
        folder(Path::new(r"C:\a"), &tree)
            .map_err(|error| error.raw_os_error())
            .err(),
        Some(Some(CANT_RESOLVE_FILENAME))
    );
}

#[test]
fn dots_are_folded_by_the_text_as_every_open_folds_them() {
    let tree = Tree::default()
        .folder(r"C:\")
        .folder(r"C:\a")
        .folder(r"C:\a\b")
        .folder(r"C:\a\b\x")
        .folder(r"C:\c")
        .link(r"C:\a\b\up", r"C:\c")
        .open(r"C:\a\b\x")
        .open(r"C:\c");
    // After a missing name: the open goes to C:\c, so C:\c is judged, not
    // C:\a (where the walk would stop at `missing`).
    assert_eq!(
        folder(Path::new(r"C:\a\missing\..\..\c\models"), &tree).ok(),
        Some(ChainCheck::Open(PathBuf::from(r"C:\c")))
    );
    // After a link: Win32 opens C:\a\b\x, never C:\c.
    assert_eq!(
        folder(Path::new(r"C:\a\b\up\..\x"), &tree).ok(),
        Some(ChainCheck::Open(PathBuf::from(r"C:\a\b\x")))
    );
    // Trailing dots and spaces are cut from a name, as Win32 cuts them.
    assert_eq!(
        folder(Path::new(r"C:\a\b\x. "), &tree).ok(),
        Some(ChainCheck::Open(PathBuf::from(r"C:\a\b\x")))
    );
}

#[test]
fn a_verbatim_path_with_dots_or_a_relative_one_is_refused() {
    let tree = Tree::default().folder(r"\\?\C:\").folder(r"\\?\C:\a");
    assert_eq!(
        folder(Path::new(r"\\?\C:\a"), &tree).ok(),
        Some(ChainCheck::Kept)
    );
    for path in [r"\\?\C:\a\..\a", r"\\?\C:\a\.\b", r"a\b", r"\a", r"C:a"] {
        assert!(folder(Path::new(path), &tree).is_err(), "{path}");
    }
}

#[test]
fn a_relative_target_climbing_out_of_a_missing_folder_is_refused() {
    let tree = Tree::default()
        .folder(r"C:\")
        .folder(r"C:\a")
        .link(r"C:\a\up", r"missing\..\..\c");
    assert_eq!(
        folder(Path::new(r"C:\a\up"), &tree).map_err(|error| error.kind()),
        Err(io::ErrorKind::NotFound)
    );
}

#[test]
fn a_link_someone_else_owns_or_can_change_is_open() {
    let tree = Tree::default()
        .folder(r"C:\")
        .folder(r"C:\c")
        .link(r"C:\models", r"C:\c")
        .foreign(r"C:\models");
    assert_eq!(
        folder(Path::new(r"C:\models\zenz"), &tree).ok(),
        Some(ChainCheck::Open(PathBuf::from(r"C:\models")))
    );
    let tree = Tree::default()
        .folder(r"C:\")
        .folder(r"C:\c")
        .link(r"C:\models", r"C:\c")
        .open(r"C:\models");
    assert_eq!(
        folder(Path::new(r"C:\models"), &tree).ok(),
        Some(ChainCheck::Open(PathBuf::from(r"C:\models")))
    );
    // A folder on the way someone else owns.
    let tree = Tree::default()
        .folder(r"C:\")
        .folder(r"C:\c")
        .foreign(r"C:\c");
    assert_eq!(
        folder(Path::new(r"C:\c\models"), &tree).ok(),
        Some(ChainCheck::Open(PathBuf::from(r"C:\c")))
    );
}

#[test]
fn a_model_file_behind_a_link_is_judged_at_its_target() {
    let tree = Tree::default()
        .folder(r"C:\")
        .folder(r"C:\m")
        .folder(r"C:\real")
        .file(r"C:\real\zenz.gguf")
        .link(r"C:\m\zenz.gguf", r"C:\real\zenz.gguf");
    assert_eq!(
        file(Path::new(r"C:\m\zenz.gguf"), &tree).ok(),
        Some(ChainCheck::Kept)
    );
    let tree = tree.open(r"C:\real\zenz.gguf");
    assert_eq!(
        file(Path::new(r"C:\m\zenz.gguf"), &tree).ok(),
        Some(ChainCheck::Open(PathBuf::from(r"C:\real\zenz.gguf")))
    );
}

#[test]
fn a_cloud_name_or_an_unknown_reparse_point_on_the_way_decides() {
    let tree = Tree::default()
        .folder(r"C:\")
        .tagged(r"C:\cloud", PathCheck::Synced)
        .folder(r"C:\m")
        .tagged(r"C:\m\zenz.gguf", PathCheck::Open);
    assert_eq!(
        folder(Path::new(r"C:\cloud\models"), &tree).ok(),
        Some(ChainCheck::Synced(PathBuf::from(r"C:\cloud")))
    );
    assert_eq!(
        file(Path::new(r"C:\m\zenz.gguf"), &tree).ok(),
        Some(ChainCheck::Open(PathBuf::from(r"C:\m\zenz.gguf")))
    );
}

#[test]
fn only_a_fixed_disk_s_root_can_be_asked_for_its_type() {
    let table = [
        (r"C:\", Some(r"C:\")),
        (r"\\?\D:\", Some(r"D:\")),
        (
            r"\\?\Volume{0b1c2d3e-0000-0000-0000-100000000000}\",
            Some(r"\\?\Volume{0b1c2d3e-0000-0000-0000-100000000000}\"),
        ),
        (r"\\server\share\", None),
        (r"\\?\UNC\server\share\", None),
        (r"\\.\C:\", None),
        (r"\\?\GLOBALROOT\", None),
        (r"\\?\Volume{", None),
    ];
    for (root, name) in table {
        assert_eq!(drive_root_name(Path::new(root)).as_deref(), name, "{root}");
    }
}

#[test]
fn a_removable_or_network_drive_on_the_way_has_no_owners() {
    // The path's own drive.
    let tree = Tree::default()
        .folder(r"E:\")
        .folder(r"E:\models")
        .removable(r"E:\");
    assert_eq!(
        folder(Path::new(r"E:\models"), &tree).ok(),
        Some(ChainCheck::NoOwners(PathBuf::from(r"E:\")))
    );
    // A link's target drive.
    let tree = Tree::default()
        .folder(r"C:\")
        .folder(r"E:\")
        .folder(r"E:\models")
        .link(r"C:\models", r"E:\models")
        .removable(r"E:\");
    assert_eq!(
        file(Path::new(r"C:\models\zenz.gguf"), &tree).ok(),
        Some(ChainCheck::NoOwners(PathBuf::from(r"E:\")))
    );
    // A share, by path or as a link's target.
    let tree = Tree::default()
        .folder(r"C:\")
        .folder(r"\\server\share\")
        .link(r"C:\models", r"\\server\share\models");
    for path in [r"\\server\share\models", r"C:\models"] {
        assert!(
            matches!(folder(Path::new(path), &tree), Ok(ChainCheck::NoOwners(_))),
            "{path}"
        );
    }
}

#[test]
fn this_pc_s_system_drive_is_fixed_and_a_missing_one_is_not_found() {
    let system = std::env::var("SystemDrive").expect("SystemDrive");
    let root = PathBuf::from(format!(r"{system}\"));
    assert_eq!(no_sync().on_fixed_drive(&root).ok(), Some(true), "{system}");
    let verbatim = PathBuf::from(format!(r"\\?\{system}\"));
    assert_eq!(no_sync().on_fixed_drive(&verbatim).ok(), Some(true));
    assert_eq!(
        drive_answer(1).map_err(|error| error.kind()),
        Err(io::ErrorKind::NotFound)
    );
    // Removable, remote, CD-ROM, RAM disk, unknown.
    for kind in [2, 4, 5, 6, 0] {
        assert_eq!(drive_answer(kind).ok(), Some(false), "{kind}");
    }
    assert_eq!(drive_answer(3).ok(), Some(true));
}

#[test]
fn a_mount_point_to_a_removable_volume_or_a_later_link_to_one_has_no_owners() {
    let usb = r"\\?\Volume{0b1c2d3e-0000-0000-0000-100000000000}\";
    let tree = Tree::default()
        .folder(r"C:\")
        .folder(usb)
        .folder(&format!("{usb}models"))
        .link(r"C:\mnt", usb)
        .removable(usb);
    assert_eq!(
        folder(Path::new(r"C:\mnt\models"), &tree).ok(),
        Some(ChainCheck::NoOwners(PathBuf::from(usb)))
    );
    // C: to a fixed D:, then on to a removable E:.
    let tree = Tree::default()
        .folder(r"C:\")
        .folder(r"D:\")
        .folder(r"E:\")
        .folder(r"E:\models")
        .link(r"C:\models", r"D:\hop")
        .link(r"D:\hop", r"E:\models")
        .removable(r"E:\");
    assert_eq!(
        folder(Path::new(r"C:\models"), &tree).ok(),
        Some(ChainCheck::NoOwners(PathBuf::from(r"E:\")))
    );
    assert!(drive_root_name(Path::new(
        r"\\?\volume{0b1c2d3e-0000-0000-0000-100000000000}\"
    ))
    .is_some());
}
