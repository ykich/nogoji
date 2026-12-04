use super::testing::{junction, open_to_others, others, owner_only, symlink_file, wof_compress};
use super::*;
use std::io::{Read, Write};
use std::path::PathBuf;

/// A fresh folder under the system temp dir, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "nogoji-platform-fs-test-{name}-{}",
            std::process::id()
        ));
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

/// More than one tick of the system clock that file times come from.
const CLOCK_STEP: std::time::Duration = std::time::Duration::from_millis(50);

const NO_FOLLOW: OpenFlags = OpenFlags {
    no_follow: true,
    no_block: true,
    no_ctty: true,
};

#[test]
fn link_tags_are_the_name_surrogates_only() {
    assert!(is_link_tag(0xA000_000C), "symlink");
    assert!(is_link_tag(0xA000_0003), "junction / mount point");
    assert!(!is_link_tag(0x9000_401A), "OneDrive placeholder");
    assert!(!is_link_tag(0x8000_0013), "deduplicated file");
    assert!(!is_link_tag(0x8000_0017), "WOF-compressed file");
    assert!(!is_link_tag(0x8000_001B), "app execution alias");
}

#[test]
fn new_folders_and_files_are_owner_only_even_under_an_open_parent() {
    let dir = Scratch::new("create");
    open_to_others(&dir.0);
    assert!(!owner_only(&dir.0), "the parent is open to others");
    let nested = dir.0.join("nogoji").join("models");
    create_private_dir(&nested).expect("create");
    assert!(
        owner_only(&dir.0.join("nogoji")),
        "{:?}",
        others(&dir.0.join("nogoji"))
    );
    assert!(owner_only(&nested), "{:?}", others(&nested));
    create_private_dir(&nested).expect("an existing folder is fine");
    for (name, kind) in [
        ("temp", PrivateFile::Temp),
        ("part", PrivateFile::DownloadPart),
        ("log", PrivateFile::AppendLog),
        ("words", PrivateFile::NewNoFollow),
    ] {
        let path = dir.0.join(name);
        drop(create_private_file(&path, kind).expect("create"));
        assert!(owner_only(&path), "{kind:?}: {:?}", others(&path));
    }
}

#[test]
fn a_file_inside_a_private_folder_inherits_owner_only() {
    let dir = Scratch::new("inherit");
    let private = dir.0.join("private");
    create_private_dir(&private).expect("create");
    let made = private.join("made-by-std.txt");
    std::fs::write(&made, b"x").expect("write");
    // Nobody else, though taken from the folder (tighten_file protects it).
    assert_eq!(others(&made), ["(DACL not protected)"]);
}

#[test]
fn new_kinds_refuse_an_existing_name_and_append_log_reuses_its_file() {
    let dir = Scratch::new("exists");
    let path = dir.0.join("file");
    std::fs::write(&path, b"keep").expect("seed");
    for kind in [
        PrivateFile::Temp,
        PrivateFile::DownloadPart,
        PrivateFile::NewNoFollow,
    ] {
        let error = create_private_file(&path, kind).expect_err("must be new");
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists, "{kind:?}");
    }
    let mut log = create_private_file(&path, PrivateFile::AppendLog).expect("open");
    log.write_all(b"+").expect("append");
    drop(log);
    assert_eq!(std::fs::read(&path).expect("read"), b"keep+");
}

#[test]
fn a_planted_junction_is_never_followed_by_a_create() {
    let dir = Scratch::new("junction-create");
    let victim = dir.0.join("victim");
    std::fs::create_dir(&victim).expect("mkdir");
    let link = dir.0.join("planted");
    junction(&link, &victim);
    // A folder junction cannot be opened as a file at all: Windows says
    // "access denied" (macOS would say EEXIST for a symlink). What
    // matters is that nothing is created at the target. AppendLog, which
    // may open an existing file, then looks and names it a link.
    for kind in [
        PrivateFile::Temp,
        PrivateFile::DownloadPart,
        PrivateFile::NewNoFollow,
    ] {
        let error = create_private_file(&link, kind).expect_err("refused");
        assert_eq!(
            error.kind(),
            std::io::ErrorKind::PermissionDenied,
            "{kind:?}"
        );
    }
    let error = create_private_file(&link, PrivateFile::AppendLog).expect_err("refused");
    assert!(is_symlink_refusal(&error), "{error}");
    assert_eq!(std::fs::read_dir(&victim).expect("list").count(), 0);
}

#[test]
fn a_planted_file_symlink_is_refused_by_append_log() {
    let dir = Scratch::new("symlink-append");
    let victim = dir.0.join("victim");
    std::fs::write(&victim, b"keep").expect("seed");
    let link = dir.0.join("feedback.jsonl");
    if !symlink_file(&link, &victim) {
        return;
    }
    let error = create_private_file(&link, PrivateFile::AppendLog).expect_err("refused");
    assert!(is_symlink_refusal(&error), "{error}");
    assert_eq!(std::fs::read(&victim).expect("read"), b"keep");
}

#[test]
fn a_no_follow_read_refuses_a_junction_and_a_follow_read_does_not() {
    let dir = Scratch::new("junction-read");
    let target = dir.0.join("target");
    std::fs::create_dir(&target).expect("mkdir");
    let link = dir.0.join("link");
    junction(&link, &target);

    let file = apply_open_flags(OpenOptions::new().read(true), NO_FOLLOW)
        .open(&link)
        .expect("opens the link itself");
    let error = check_opened(&file, NO_FOLLOW).expect_err("refused");
    assert!(is_symlink_refusal(&error), "{error}");

    let follow = OpenFlags::default();
    let file = apply_open_flags(OpenOptions::new().read(true), follow)
        .open(&link)
        .expect("opens the target");
    check_opened(&file, follow).expect("followed");
    assert!(file.metadata().expect("metadata").is_dir());

    let plain = dir.0.join("plain.txt");
    std::fs::write(&plain, b"x").expect("seed");
    let file = apply_open_flags(OpenOptions::new().read(true), NO_FOLLOW)
        .open(&plain)
        .expect("open");
    check_opened(&file, NO_FOLLOW).expect("a plain file passes");
    assert!(!is_symlink_refusal(&std::io::Error::other("other")));
}

#[test]
fn a_no_follow_read_refuses_a_file_symlink() {
    let dir = Scratch::new("symlink-read");
    let target = dir.0.join("target.txt");
    std::fs::write(&target, b"x").expect("seed");
    let link = dir.0.join("link.txt");
    if !symlink_file(&link, &target) {
        return;
    }
    let file = apply_open_flags(OpenOptions::new().read(true), NO_FOLLOW)
        .open(&link)
        .expect("opens the link itself");
    assert!(is_symlink_refusal(
        &check_opened(&file, NO_FOLLOW).expect_err("refused")
    ));
}

#[test]
fn a_folder_is_private_only_if_the_user_owns_it_and_no_one_else_writes() {
    let dir = Scratch::new("folder-check");
    let own = dir.0.join("own");
    create_private_dir(&own).expect("create");
    assert!(folder_is_private(&own).expect("look"));

    let to_own = dir.0.join("models-link");
    junction(&to_own, &own);
    assert!(folder_is_private(&to_own).expect("a link is followed"));

    let open = dir.0.join("open");
    std::fs::create_dir(&open).expect("mkdir");
    open_to_others(&open);
    assert!(!folder_is_private(&open).expect("look"));

    let file = own.join("file");
    std::fs::write(&file, b"x").expect("write");
    assert!(!folder_is_private(&file).expect("look"));
    assert!(folder_is_private(&dir.0.join("missing")).is_err());

    // Owned by TrustedInstaller; others may not write to it.
    let windows = PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot"));
    assert!(!folder_is_private(&windows).expect("look"));
}

#[test]
fn restrict_dir_makes_a_folder_owner_only() {
    let dir = Scratch::new("restrict");
    let own = dir.0.join("nogoji");
    std::fs::create_dir(&own).expect("mkdir");
    open_to_others(&own);
    assert!(!owner_only(&own));
    restrict_dir(&own).expect("restrict");
    assert!(owner_only(&own), "{:?}", others(&own));
}

#[test]
fn restrict_dir_changes_only_the_folder_itself() {
    let dir = Scratch::new("restrict-children");
    let own = dir.0.join("nogoji");
    std::fs::create_dir(&own).expect("mkdir");
    open_to_others(&own);
    let child = own.join("config.toml");
    std::fs::write(&child, b"# test\n").expect("seed");
    let open_to = ["S-1-5-32-545", "S-1-5-11"];
    let (_, before) = path_identity(&child, LinkMode::NoFollow).expect("look");
    assert!(open_to
        .iter()
        .all(|sid| others(&child).iter().any(|s| s == sid)));
    std::thread::sleep(CLOCK_STEP);
    restrict_dir(&own).expect("restrict");
    assert!(owner_only(&own), "{:?}", others(&own));
    // Nothing was written to the child (as chmod on one folder): its
    // ChangeTime stays, and so do the entries it inherited before. Whether
    // they show as inherited depends on the folder: GetSecurityInfo works
    // that out by comparing the two, so that part is not checked.
    let (_, after) = path_identity(&child, LinkMode::NoFollow).expect("look again");
    assert_eq!(before, after);
    assert!(open_to
        .iter()
        .all(|sid| others(&child).iter().any(|s| s == sid)));
    // What is made inside from now on inherits the owner-only entries.
    let new_child = own.join("new.txt");
    std::fs::write(&new_child, b"x").expect("write");
    assert_eq!(others(&new_child), ["(DACL not protected)"]);
}

#[test]
fn restrict_dir_does_not_write_a_folder_that_is_already_private() {
    let dir = Scratch::new("restrict-private");
    let own = dir.0.join("nogoji");
    create_private_dir(&own).expect("mkdir");
    let (_, before) = path_identity(&own, LinkMode::NoFollow).expect("look");
    // Past one clock step, so a write would move ChangeTime.
    std::thread::sleep(CLOCK_STEP);
    restrict_dir(&own).expect("restrict");
    let (_, after) = path_identity(&own, LinkMode::NoFollow).expect("look again");
    assert_eq!(before, after);
}

#[test]
fn restrict_dir_leaves_a_folder_behind_a_junction_inside_alone() {
    let dir = Scratch::new("restrict-inner-junction");
    let own = dir.0.join("nogoji");
    std::fs::create_dir(&own).expect("mkdir");
    open_to_others(&own);
    let outside = dir.0.join("outside");
    std::fs::create_dir(&outside).expect("mkdir");
    open_to_others(&outside);
    junction(&own.join("models"), &outside);
    let before = others(&outside);
    restrict_dir(&own).expect("restrict");
    assert!(owner_only(&own), "{:?}", others(&own));
    assert_eq!(others(&outside), before);
}

#[test]
fn a_dangling_junction_is_not_a_folder_to_create_in() {
    let dir = Scratch::new("dangling-junction");
    let gone = dir.0.join("gone");
    std::fs::create_dir(&gone).expect("mkdir");
    let link = dir.0.join("models");
    junction(&link, &gone);
    std::fs::remove_dir(&gone).expect("remove the target");
    assert!(create_private_dir(&link).is_err());
    assert!(create_private_dir(&link.join("zenz")).is_err());
    assert!(!gone.exists());
}

#[test]
fn a_junction_to_a_folder_counts_as_that_folder() {
    let dir = Scratch::new("junction-to-folder");
    let target = dir.0.join("target");
    std::fs::create_dir(&target).expect("mkdir");
    let link = dir.0.join("models");
    junction(&link, &target);
    create_private_dir(&link.join("zenz")).expect("made through the junction");
    assert!(target.join("zenz").is_dir());
}

/// A WOF-compressed file is a reparse point that is not a link: a
/// no-follow read and an append treat it as the file it is.
fn wof_file(dir: &Scratch, name: &str) -> (PathBuf, String) {
    let path = dir.0.join(name);
    let text = "Zenn\n".repeat(20_000);
    std::fs::write(&path, &text).expect("seed");
    wof_compress(&path);
    (path, text)
}

#[test]
fn a_no_follow_read_returns_a_wof_compressed_file_s_content() {
    let dir = Scratch::new("wof-read");
    let (path, text) = wof_file(&dir, "words.txt");
    let flags = OpenFlags {
        no_follow: true,
        ..OpenFlags::default()
    };
    let mut file = apply_open_flags(OpenOptions::new().read(true), flags)
        .open(&path)
        .expect("open");
    check_opened(&file, flags).expect("not a link");
    let mut read = String::new();
    file.read_to_string(&mut read).expect("read");
    assert_eq!(read, text);
}

#[test]
fn append_log_appends_to_a_wof_compressed_file() {
    let dir = Scratch::new("wof-append");
    let (path, text) = wof_file(&dir, "feedback.jsonl");
    let mut file = create_private_file(&path, PrivateFile::AppendLog).expect("open");
    file.write_all(b"{}\n").expect("append");
    drop(file);
    assert_eq!(
        std::fs::read_to_string(&path).expect("read"),
        format!("{text}{{}}\n")
    );
}

#[test]
fn restrict_dir_refuses_a_junction() {
    let dir = Scratch::new("restrict-junction");
    let victim = dir.0.join("victim");
    std::fs::create_dir(&victim).expect("mkdir");
    open_to_others(&victim);
    let link = dir.0.join("planted");
    junction(&link, &victim);
    let error = restrict_dir(&link).expect_err("refused");
    assert!(is_symlink_refusal(&error), "{error}");
    assert!(!owner_only(&victim));
}

#[test]
fn tighten_file_protects_a_file_that_inherits_from_its_folder() {
    let dir = Scratch::new("tighten-inherited");
    let own = dir.0.join("nogoji");
    create_private_dir(&own).expect("mkdir");
    let path = own.join("words.txt");
    std::fs::write(&path, b"Zenn\n").expect("seed");
    // Only trusted entries, but taken from the folder.
    assert_eq!(others(&path), ["(DACL not protected)"]);
    let file = File::open(&path).expect("open");
    let metadata = file.metadata().expect("metadata");
    let tightened = tighten_file(&file, &metadata).expect("tighten");
    assert_eq!(
        tightened.map(|t| t.to_string()).as_deref(),
        Some("its DACL was not protected; made owner-only on its own")
    );
    assert!(owner_only(&path), "{:?}", others(&path));
    assert!(tighten_file(&file, &metadata).expect("again").is_none());
}

#[test]
fn tighten_file_refuses_a_file_another_account_owns() {
    // TrustedInstaller owns the files Windows ships; reading one is enough,
    // because the owner is checked before anything is changed.
    let windows = std::env::var_os("SystemRoot").expect("SystemRoot");
    let file = File::open(Path::new(&windows).join("notepad.exe")).expect("open");
    let metadata = file.metadata().expect("metadata");
    let error = tighten_file(&file, &metadata)
        .map(|_| ())
        .expect_err("refused");
    assert_eq!(
        error.kind(),
        std::io::ErrorKind::PermissionDenied,
        "{error}"
    );
}

#[test]
fn a_long_path_with_forward_slashes_works() {
    let dir = Scratch::new("long-slash");
    let mut text = dir.0.to_string_lossy().into_owned();
    while text.len() < 300 {
        text.push_str("/a-folder-name-of-forty-characters-long-x");
    }
    let deep = PathBuf::from(&text);
    create_private_dir(&deep).expect("mkdir");
    assert!(is_existing_dir(&deep));
    assert!(owner_only(&deep), "{:?}", others(&deep));
}

#[test]
fn paths_longer_than_max_path_work() {
    let dir = Scratch::new("long");
    let mut deep = dir.0.clone();
    while deep.as_os_str().len() < 300 {
        deep.push("a-folder-name-of-forty-characters-long-x");
    }
    create_private_dir(&deep).expect("mkdir");
    assert!(folder_is_private(&deep).expect("look"));
    let path = deep.join("words.txt");
    let mut file = create_private_file(&path, PrivateFile::NewNoFollow).expect("create");
    file.write_all(b"Zenn\n").expect("write");
    drop(file);
    assert!(owner_only(&path), "{:?}", others(&path));
    assert!(free_space(&deep).expect("free space") > 0);
}

#[test]
fn a_path_with_a_nul_is_refused() {
    let dir = Scratch::new("nul");
    let path = dir.0.join("words\0.txt");
    let error = create_private_file(&path, PrivateFile::NewNoFollow).expect_err("refused");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(std::fs::read_dir(&dir.0).expect("list").count(), 0);
}

#[test]
fn tighten_file_narrows_a_file_others_may_use_and_names_them() {
    let dir = Scratch::new("tighten");
    let path = dir.0.join("feedback.jsonl");
    std::fs::write(&path, b"{}\n").expect("seed");
    open_to_others(&path);
    let file = File::open(&path).expect("open");
    let metadata = file.metadata().expect("metadata");
    let tightened = tighten_file(&file, &metadata)
        .expect("tighten")
        .expect("was open");
    assert_eq!(
        tightened.to_string(),
        "was open to S-1-5-32-545, S-1-5-11; tightened to owner only"
    );
    assert!(owner_only(&path), "{:?}", others(&path));
    assert!(tighten_file(&file, &metadata).expect("again").is_none());
}

#[test]
fn identity_tells_files_and_versions_apart() {
    let dir = Scratch::new("identity");
    let path = dir.0.join("words.txt");
    std::fs::write(&path, b"one").expect("seed");
    let mut file = File::open(&path).expect("open");
    let metadata = file.metadata().expect("metadata");
    let opened = opened_identity(&file, &metadata).expect("opened");
    let (_, looked) = path_identity(&path, LinkMode::Follow).expect("look");
    assert_eq!(opened, looked);
    let mut text = String::new();
    file.read_to_string(&mut text).expect("read");
    drop(file);

    // File times come from the system clock, which moves in steps of
    // about 15.6 ms: two changes inside one step share a ChangeTime.
    std::thread::sleep(CLOCK_STEP);
    std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .and_then(|mut file| file.write_all(b"two"))
        .expect("write");
    let (_, written) = path_identity(&path, LinkMode::NoFollow).expect("look");
    assert_eq!(written.key, looked.key, "same file");
    assert_ne!(written.changed, looked.changed, "a write is a change");

    let other = dir.0.join("other.txt");
    std::fs::write(&other, b"one").expect("seed");
    std::fs::rename(&other, &path).expect("rename over");
    let (_, replaced) = path_identity(&path, LinkMode::NoFollow).expect("look");
    assert_ne!(replaced.key, looked.key, "another file");
}

#[test]
fn a_no_follow_look_sees_the_junction_not_its_target() {
    let dir = Scratch::new("identity-link");
    let target = dir.0.join("target");
    std::fs::create_dir(&target).expect("mkdir");
    let link = dir.0.join("link");
    junction(&link, &target);
    let (metadata, at_link) = path_identity(&link, LinkMode::NoFollow).expect("look");
    assert!(metadata.file_type().is_symlink());
    let (metadata, followed) = path_identity(&link, LinkMode::Follow).expect("look");
    assert!(metadata.is_dir());
    assert_ne!(at_link.key, followed.key);
    let missing = path_identity(&dir.0.join("missing"), LinkMode::NoFollow).expect_err("gone");
    assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
}

#[test]
fn free_space_and_sync_dir_work_on_a_folder() {
    let dir = Scratch::new("space");
    assert!(free_space(&dir.0).expect("free space") > 0);
    sync_dir(&dir.0).expect("sync");
}

#[test]
fn rename_open_moves_the_held_file_over_an_existing_one() {
    let dir = Scratch::new("rename-open");
    let part = dir.0.join("model.gguf.part");
    let dest = dir.0.join("model.gguf");
    std::fs::write(&dest, b"old").expect("seed the destination");
    let mut file = create_private_file(&part, PrivateFile::DownloadPart).expect("create");
    file.write_all(b"new").expect("write");
    let (_, held) = path_identity(&part, LinkMode::NoFollow).expect("look");
    rename_open(&file, &part, &dest).expect("rename");
    assert!(!part.exists());
    let (_, moved) = path_identity(&dest, LinkMode::NoFollow).expect("look again");
    assert_eq!(held.key, moved.key);
    drop(file);
    assert_eq!(std::fs::read(&dest).expect("read"), b"new");
    assert!(owner_only(&dest), "{:?}", others(&dest));
}

#[test]
fn rename_open_replaces_a_destination_someone_holds_open() {
    let dir = Scratch::new("rename-open-busy");
    let part = dir.0.join("model.gguf.part");
    let dest = dir.0.join("model.gguf");
    std::fs::write(&dest, b"old").expect("seed the destination");
    // Someone reading the old file with delete sharing, as std does.
    let reader = File::open(&dest).expect("hold the old file open");
    let file = create_private_file(&part, PrivateFile::DownloadPart).expect("create");
    rename_open(&file, &part, &dest).expect("rename over an open file");
    drop((reader, file));
    assert_eq!(std::fs::read(&dest).expect("read"), b"");
}

#[test]
fn a_held_part_file_cannot_be_swapped_or_deleted_by_path() {
    let dir = Scratch::new("part-locked");
    let part = dir.0.join("model.gguf.part");
    let file = create_private_file(&part, PrivateFile::DownloadPart).expect("create");
    let other = dir.0.join("planted");
    std::fs::write(&other, b"planted").expect("seed");
    assert!(std::fs::remove_file(&part).is_err(), "deleted while held");
    assert!(
        std::fs::rename(&other, &part).is_err(),
        "replaced while held"
    );
    assert!(
        std::fs::rename(&part, dir.0.join("moved")).is_err(),
        "moved while held"
    );
    assert!(
        std::fs::OpenOptions::new().write(true).open(&part).is_err(),
        "opened for writing while held"
    );
    assert!(std::fs::File::open(&part).is_ok(), "reading is shared");
    drop(file);
    assert!(part.exists() && other.exists());
}

#[test]
fn rename_open_leaves_the_file_at_the_destination() {
    let dir = Scratch::new("rename-open-where");
    let part = dir.0.join("model.gguf.part");
    let dest = dir.0.join("model.gguf");
    let file = create_private_file(&part, PrivateFile::DownloadPart).expect("create");
    rename_open(&file, &part, &dest).expect("rename");
    assert!(dest.exists() && !part.exists());
    let folder = std::fs::canonicalize(&dir.0).expect("folder");
    super::rename::check_moved(&file, &folder, dest.file_name().expect("name")).expect("at dest");
    assert!(super::rename::check_moved(&file, &folder, part.file_name().expect("name")).is_err());
}

#[test]
fn rename_open_refuses_another_folder() {
    let dir = Scratch::new("rename-open-folder");
    let part = dir.0.join("model.gguf.part");
    let file = create_private_file(&part, PrivateFile::DownloadPart).expect("create");
    std::fs::create_dir(dir.0.join("sub")).expect("mkdir");
    let error =
        rename_open(&file, &part, &dir.0.join("sub").join("model.gguf")).expect_err("refused");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    assert!(part.exists());
}

#[test]
fn the_older_rename_class_also_replaces_the_destination() {
    use super::rename::set_rename;
    use windows::Win32::Storage::FileSystem::FileRenameInfo;
    let dir = Scratch::new("rename-plain");
    let part = dir.0.join("model.gguf.part");
    let dest = dir.0.join("model.gguf");
    std::fs::write(&dest, b"old").expect("seed the destination");
    let mut file = create_private_file(&part, PrivateFile::DownloadPart).expect("create");
    file.write_all(b"new").expect("write");
    let name: Vec<u16> = wide_path(&dest).expect("wide").to_vec();
    // `ReplaceIfExists = TRUE`, as rename_open's fallback passes it.
    set_rename(handle(&file), FileRenameInfo, 0x1, &name).expect("rename");
    drop(file);
    assert!(!part.exists());
    assert_eq!(std::fs::read(&dest).expect("read"), b"new");
}

#[test]
fn rename_open_does_not_replace_a_folder() {
    let dir = Scratch::new("rename-open-onto-folder");
    let part = dir.0.join("model.gguf.part");
    let dest = dir.0.join("model.gguf");
    std::fs::create_dir(&dest).expect("a folder where the file goes");
    std::fs::write(dest.join("inside"), b"kept").expect("seed");
    let file = create_private_file(&part, PrivateFile::DownloadPart).expect("create");
    rename_open(&file, &part, &dest).expect_err("a folder is not replaced");
    drop(file);
    assert!(part.exists());
    assert_eq!(std::fs::read(dest.join("inside")).expect("read"), b"kept");
}
