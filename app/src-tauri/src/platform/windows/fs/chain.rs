//! Whether anyone but the user, SYSTEM, Administrators and TrustedInstaller
//! could rename or replace one of the folders on the way to a models folder
//! or a model file, or change the file itself, or whether one of them is in
//! a cloud sync root (Q133; the macOS module `fs/chain.rs` has the same
//! contract).
//!
//! The path is resolved one name at a time, and every name passed is opened
//! without following a reparse point: the drive's root, each folder down to
//! the end, each link (a junction or a symlink), and every folder on the
//! way to each link's target (a link to a link included).
//!
//! - A folder passed on the way passes when one of them owns it and no
//!   entry that applies to it gives anyone else `FILE_DELETE_CHILD`, a way
//!   to take the DACL, or `DELETE` (except on a drive's root, which cannot
//!   be deleted): the rule of `folders_above_are_kept`.
//! - The last folder (the models folder, or the nearest one that exists
//!   when the rest is missing) and a model file pass only when nobody else
//!   may write to them at all, inherit-only entries included: the rule of
//!   `only_trusted_can_change`. Anyone who could add a file there could add
//!   a model.
//! - A link (a reparse point whose tag is a name surrogate) passes when it
//!   passes that same rule, so that nobody else can point it elsewhere;
//!   then its target is walked. Who may delete the link is up to the
//!   folder it is in, which is checked too.
//! - Every folder passed is asked whether it is in a cloud sync root
//!   (`in_sync_root`): one that is, is `Synced`. The user decided to refuse
//!   OneDrive and the like, whose sync engine writes what a sharing partner
//!   changed whatever the DACL says. Only sync engines that register with
//!   the Cloud Files API are found this way (OneDrive, and Dropbox or
//!   Google Drive where they use it); one that writes plain files by
//!   itself (Syncthing, say) is not.
//! - Every drive's root passed (the path's, and each link target's) must
//!   be on a fixed disk of this PC (`GetDriveTypeW`): a removable or
//!   optical drive, a network drive, a share, or a drive whose type cannot
//!   be read is `NoOwners`. An NTFS stick made on another PC can carry any
//!   owner and DACL, and a share's ACLs are the server's (the user decided
//!   to refuse external drives on macOS too).
//!   Not caught: a USB disk that Windows reports as fixed (many external
//!   SSDs and hard disks do), a `subst` letter, and a VHD stored on a
//!   removable or network drive and attached; those are judged by owner
//!   and DACL like any fixed disk.
//! - The path is first read the way every Win32 open reads it (see
//!   [`check`]): `..` is folded by the text, not after following a link.
//! - A cloud file or folder by its attributes or tag is `Synced`; any other
//!   reparse point but the plain ones (`by_attributes`) is `Open`.
//! - A name that does not exist ends the walk: the last folder that exists
//!   is judged as the last folder, and the caller creates (download) or
//!   reports (load) what is missing.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf, Prefix};

use windows::core::HSTRING;
use windows::Win32::Storage::FileSystem::{
    GetDriveTypeW, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, READ_CONTROL,
};

use super::identity::info_by_handle;
use super::install::{by_attributes, in_sync_root, PathCheck};
use super::security::{Security, UserSid};
use super::{open_options, NAME_SURROGATE_BIT, TAKEOVER_RIGHTS, WRITE_RIGHTS};
use crate::platform::ChainCheck;

/// Links followed before the walk gives up (the object manager's limit).
const MAX_LINKS: usize = 63;
/// `ERROR_CANT_RESOLVE_FILENAME`: too many links.
const CANT_RESOLVE_FILENAME: i32 = 1921;
/// `GetDriveTypeW`: a disk of this PC that cannot be removed (in
/// `Win32_System_WindowsProgramming`, a feature not otherwise needed).
const DRIVE_FIXED: u32 = 3;
/// `GetDriveTypeW`: no volume at that root.
const DRIVE_NO_ROOT_DIR: u32 = 1;
/// A volume GUID name's start: `\\?\Volume{...}\`.
const VOLUME: &str = "Volume{";

/// What one name is, as one open without following it saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Folder,
    File,
    /// A reparse point whose tag is a name surrogate: a symlink, a junction
    /// or a mount point.
    Link,
    /// Decided by its attributes or reparse tag alone (`Synced` or `Open`).
    Tagged(PathCheck),
}

/// One open of one name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Look {
    pub(super) kind: Kind,
    /// The user, SYSTEM, Administrators or TrustedInstaller owns it.
    pub(super) owner_trusted: bool,
    /// Someone else may write to it, delete it or change its permissions
    /// (inherit-only entries count).
    pub(super) others_change: bool,
    /// Someone else may delete or rename what is in it, or it (not on a
    /// drive's root), or take its DACL; only entries that apply to it.
    pub(super) others_replace: bool,
}

/// The looks the walk makes; the disk, or a made-up tree in tests.
pub(super) trait Names {
    fn look(&self, path: &Path) -> io::Result<Look>;
    fn read_link(&self, path: &Path) -> io::Result<PathBuf>;
    fn in_sync_root(&self, path: &Path) -> io::Result<bool>;
    /// `root` (a drive's root) is on a fixed disk of this PC; `false` for
    /// a removable, optical or network drive, a RAM disk, a share, and any
    /// answer that cannot be read; `Err(NotFound)` for a drive that is not
    /// there (a wrong letter, a disk taken out), so that it is not called
    /// removable.
    fn on_fixed_drive(&self, root: &Path) -> io::Result<bool>;
}

/// The disk, with `sync` as the sync root query (`in_sync_root` in the
/// app, a fake sync root in tests).
pub(super) struct Disk<S> {
    pub(super) sync: S,
}

impl<S: Fn(&Path) -> io::Result<bool>> Names for Disk<S> {
    fn look(&self, path: &Path) -> io::Result<Look> {
        let file = open_options(
            (READ_CONTROL | FILE_READ_ATTRIBUTES).0,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        )
        .open(path)?;
        let info: FILE_ATTRIBUTE_TAG_INFO = info_by_handle(&file)?;
        let security = Security::of(&file)?;
        let user = UserSid::current()?;
        let replace_rights = if path.parent().is_none() {
            TAKEOVER_RIGHTS
        } else {
            TAKEOVER_RIGHTS | DELETE.0
        };
        Ok(Look {
            kind: kind_of(info.FileAttributes, info.ReparseTag),
            owner_trusted: security.owner_is_trusted(user),
            others_change: !security.others(user, WRITE_RIGHTS)?.is_empty(),
            others_replace: !security.others_here(user, replace_rights)?.is_empty(),
        })
    }

    fn read_link(&self, path: &Path) -> io::Result<PathBuf> {
        std::fs::read_link(path)
    }

    fn in_sync_root(&self, path: &Path) -> io::Result<bool> {
        (self.sync)(path)
    }

    fn on_fixed_drive(&self, root: &Path) -> io::Result<bool> {
        let Some(name) = drive_root_name(root) else {
            return Ok(false);
        };
        // SAFETY: the name is a NUL-terminated wide string that lives for
        // the call.
        let kind = unsafe { GetDriveTypeW(&HSTRING::from(name.as_str())) };
        drive_answer(kind)
    }
}

/// [`Kind`] by attributes and reparse tag. A cloud file is `Synced` even
/// if its tag were a name surrogate.
pub(super) fn kind_of(attributes: u32, tag: u32) -> Kind {
    let reparse = attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0;
    let tagged = by_attributes(attributes, tag);
    if tagged != Some(PathCheck::Synced) && reparse && tag & NAME_SURROGATE_BIT != 0 {
        return Kind::Link;
    }
    match tagged {
        Some(found) => Kind::Tagged(found),
        None if attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 => Kind::Folder,
        None => Kind::File,
    }
}

/// What the walk ends at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum End {
    Folder,
    File,
}

/// [`ChainCheck`] for the models folder `folder` (absolute) and every name
/// passed on the way to it (see the module). A folder that does not exist
/// yet is judged by the nearest one that does. `Err` when a name cannot be
/// looked at (other than "not there"), when a name on the way is not a
/// folder, or after too many links: the caller refuses. One open and one
/// sync root query per folder passed, one open and one read per link.
pub fn folder_chain(folder: &Path) -> io::Result<ChainCheck> {
    check(folder, End::Folder, &Disk { sync: in_sync_root })
}

/// [`folder_chain`] for the folders on the way to the model file `file`,
/// and then the file itself. A missing file passes if its folder does: the
/// load then names the missing file. A name at the end that is a folder is
/// judged as one (the load refuses it).
pub fn file_chain(file: &Path) -> io::Result<ChainCheck> {
    check(file, End::File, &Disk { sync: in_sync_root })
}

/// [`walk`] on `path` as every Win32 open reads it: `.` and `..` folded
/// and trailing dots and spaces cut from each name by the text alone
/// (`GetFullPathNameW`, through `std::path::absolute`), before any link
/// is followed. Walking `..` after a link or a missing name would judge
/// another folder than the one the load opens. A `\\?\` path is read as
/// it is by Win32, so a `.` or `..` in one is refused.
pub(super) fn check(path: &Path, end: End, names: &impl Names) -> io::Result<ChainCheck> {
    let lexical = lexical(path)?;
    walk(&lexical, end, names)
}

fn lexical(path: &Path) -> io::Result<PathBuf> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the models path is not absolute",
        ));
    }
    let verbatim = matches!(
        path.components().next(),
        Some(Component::Prefix(prefix)) if prefix.kind().is_verbatim()
    );
    if !verbatim {
        return std::path::absolute(path);
    }
    // Components drops a `.` that is not first; the text still holds it.
    let dotted = path
        .as_os_str()
        .encode_wide()
        .collect::<Vec<u16>>()
        .split(|unit| *unit == u16::from(b'\\'))
        .any(|name| name == [u16::from(b'.')] || name == [u16::from(b'.'); 2]);
    if dotted {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a `.` or `..` in a verbatim models path",
        ));
    }
    Ok(path.to_path_buf())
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

/// The drive's root of the absolute `path` (`C:\`, `\\?\C:\`,
/// `\\server\share\`).
fn root_of(path: &Path) -> PathBuf {
    path.components()
        .take_while(|component| matches!(component, Component::Prefix(_) | Component::RootDir))
        .collect()
}

/// What a `GetDriveTypeW` answer says (see [`Names::on_fixed_drive`]).
fn drive_answer(kind: u32) -> io::Result<bool> {
    if kind == DRIVE_NO_ROOT_DIR {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no drive at the models path's root",
        ));
    }
    Ok(kind == DRIVE_FIXED)
}

/// The name `GetDriveTypeW` takes for a drive's root: `C:\` (also for
/// `\\?\C:\`) or `\\?\Volume{...}\` (a mount point's target). `None` for
/// a share (`\\server\share\`, `\\?\UNC\...`), a device path (`\\.\...`)
/// and any other verbatim name: refused as not on a fixed disk.
fn drive_root_name(root: &Path) -> Option<String> {
    let Some(Component::Prefix(prefix)) = root.components().next() else {
        return None;
    };
    match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
            Some(format!("{}:\\", char::from(letter)))
        }
        Prefix::Verbatim(name) => {
            let name = name.to_str()?;
            let volume = name.len() > VOLUME.len()
                && name.is_char_boundary(VOLUME.len())
                && name[..VOLUME.len()].eq_ignore_ascii_case(VOLUME);
            volume.then(|| format!(r"\\?\{name}\"))
        }
        Prefix::UNC(..) | Prefix::VerbatimUNC(..) | Prefix::DeviceNS(_) => None,
    }
}

/// A link's target as the walk can follow it: absolute (with a drive), or
/// relative to the link's folder. One rooted without a drive (`\real`, or
/// an NT name such as `\Device\...` that `read_link` hands back as it is)
/// or with a drive but no root (`D:real`) cannot be told apart from what
/// the kernel does with it: refused.
fn link_target(target: PathBuf) -> io::Result<PathBuf> {
    let first = target.components().next();
    let relative = !matches!(first, Some(Component::Prefix(_) | Component::RootDir));
    if relative || target.is_absolute() {
        Ok(target)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a link target without a drive or a root",
        ))
    }
}

/// The walk on a path [`check`] made lexical: `..` here only comes from a
/// relative link target, which the kernel resolves from the link's folder.
pub(super) fn walk(path: &Path, end: End, names: &impl Names) -> io::Result<ChainCheck> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the models path is not absolute",
        ));
    }
    let root = root_of(path);
    if !names.on_fixed_drive(&root)? {
        return Ok(ChainCheck::NoOwners(root));
    }
    let root_look = names.look(&root)?;
    if let Some(found) = passed_folder(&root, root_look, names)? {
        return Ok(found);
    }
    // The folder resolved so far, and its look; it never holds a link, so
    // `..` is `pop`.
    let mut at = root;
    let mut here = root_look;
    let mut to_go: VecDeque<Step> = steps(path).into();
    let mut links = 0;
    while let Some(step) = to_go.pop_front() {
        let Step::Into(name) = step else {
            // `C:\..` is `C:\`. The folder above was judged on the way down.
            at.pop();
            here = names.look(&at)?;
            continue;
        };
        let next = at.join(&name);
        let look = match names.look(&next) {
            Ok(look) => look,
            // A `..` still to go (from a link's target) would climb out of
            // a folder that does not exist: refused, not guessed.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if to_go.iter().any(|step| matches!(step, Step::Up)) {
                    return Err(error);
                }
                return Ok(last_folder(at, here));
            }
            Err(error) => return Err(error),
        };
        match look.kind {
            Kind::Tagged(found) => return Ok(tagged(found, next)),
            Kind::Folder => {
                if let Some(found) = passed_folder(&next, look, names)? {
                    return Ok(found);
                }
                at = next;
                here = look;
            }
            Kind::Link => {
                if !look.owner_trusted || look.others_change {
                    return Ok(ChainCheck::Open(next));
                }
                links += 1;
                if links > MAX_LINKS {
                    return Err(io::Error::from_raw_os_error(CANT_RESOLVE_FILENAME));
                }
                let target = link_target(names.read_link(&next)?)?;
                if target.is_absolute() {
                    let root = root_of(&target);
                    if !names.on_fixed_drive(&root)? {
                        return Ok(ChainCheck::NoOwners(root));
                    }
                    here = names.look(&root)?;
                    if let Some(found) = passed_folder(&root, here, names)? {
                        return Ok(found);
                    }
                    at = root;
                }
                for step in steps(&target).into_iter().rev() {
                    to_go.push_front(step);
                }
            }
            Kind::File if end == End::File && to_go.is_empty() => {
                return Ok(changeable(next, look));
            }
            Kind::File => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "a name on the way to the models is not a folder",
                ))
            }
        }
    }
    Ok(last_folder(at, here))
}

fn tagged(found: PathCheck, path: PathBuf) -> ChainCheck {
    match found {
        PathCheck::Synced => ChainCheck::Synced(path),
        PathCheck::Open | PathCheck::Kept => ChainCheck::Open(path),
    }
}

/// A folder passed on the way: `None` when it passes.
fn passed_folder(path: &Path, look: Look, names: &impl Names) -> io::Result<Option<ChainCheck>> {
    if let Kind::Tagged(found) = look.kind {
        return Ok(Some(tagged(found, path.to_path_buf())));
    }
    if !look.owner_trusted || look.others_replace {
        return Ok(Some(ChainCheck::Open(path.to_path_buf())));
    }
    if names.in_sync_root(path)? {
        return Ok(Some(ChainCheck::Synced(path.to_path_buf())));
    }
    Ok(None)
}

/// The last folder (already passed on the way, so only its own rule).
fn last_folder(at: PathBuf, here: Look) -> ChainCheck {
    changeable(at, here)
}

/// The last folder or a model file: `Open` unless only they can change it.
fn changeable(path: PathBuf, look: Look) -> ChainCheck {
    if let Kind::Tagged(found) = look.kind {
        return tagged(found, path);
    }
    if !look.owner_trusted || look.others_change {
        ChainCheck::Open(path)
    } else {
        ChainCheck::Kept
    }
}

#[cfg(test)]
mod tests;
