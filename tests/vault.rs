//! What a Vault shows of a real folder, on this computer and on another one.

#[cfg(unix)]
mod ssh;

use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

use markcenter::vault::{SaveError, Vault, add_documents};
use tempfile::TempDir;

/// Opens the Vault in a folder.
type Open = fn(&Path) -> Vault;

/// Runs each test on this computer, and on another Machine.
macro_rules! on_each_machine {
    ($($(#[$meta:meta])* $name:ident,)*) => {
        mod local {
            $($(#[$meta])* #[test] fn $name() { super::$name(super::open); })*
        }
        #[cfg(unix)]
        mod remote {
            $($(#[$meta])* #[test] fn $name() { super::$name(super::ssh::open); })*
        }
    };
}

on_each_machine! {
    a_vault_lists_folders_first_then_documents_by_name,
    hidden_items_and_those_git_ignores_are_left_out,
    what_git_tracks_is_listed_although_a_rule_ignores_it,
    /// Creating a symlink takes a privilege on Windows.
    #[cfg(unix)]
    folders_behind_a_symlink_are_left_out_but_not_documents,
    a_document_reads_as_it_is_written,
    a_document_that_is_no_utf_8_or_exceeds_1_mib_has_no_text,
    a_vault_or_document_that_is_gone_is_an_error,
    documents_that_are_gone_can_be_added_in_their_places,
    a_save_replaces_the_text_that_was_last_read,
    a_save_leaves_a_document_that_was_changed_outside,
    a_save_does_not_bring_back_a_document_that_was_deleted_outside,
    a_read_only_document_is_not_saved,
    #[cfg(unix)]
    a_save_keeps_the_permissions_and_a_symlink,
    #[cfg(unix)]
    a_document_in_a_read_only_folder_is_not_saved,
    a_deleted_document_is_restored_with_its_folder_unless_it_is_back,
}

/// The Vault in `folder`.
fn open(folder: &Path) -> Vault {
    Vault::local(folder)
}

/// A new folder holding `files`, each with its path as its text.
fn folder_with(files: &[&str]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for file in files {
        write(dir.path(), file, file);
    }
    dir
}

fn write(folder: &Path, file: &str, text: impl AsRef<[u8]>) {
    let file = folder.join(file);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

/// The names of all that is in `folder`, hidden or not.
fn files(folder: &Path) -> Vec<String> {
    let files = fs::read_dir(folder).unwrap();
    files
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect()
}

/// The paths a Vault lists in its order. Those of folders end in `/`.
fn listed(vault: &Vault) -> Vec<String> {
    let entries = vault.entries().unwrap().into_iter();
    entries
        .map(|entry| entry.path + if entry.folder { "/" } else { "" })
        .collect()
}

fn a_vault_lists_folders_first_then_documents_by_name(open: Open) {
    let dir = folder_with(&[
        "readme.md",
        "Zebra.MARKDOWN",
        "apple.Md",
        "guide/b.md",
        "guide/deep/a.md",
        "guide-2.md",
        "문서/첫 글.md",
        "picture.png",
        "md",
    ]);
    fs::create_dir(dir.path().join("Empty")).unwrap();

    assert_eq!(
        listed(&open(dir.path())),
        [
            "Empty/",
            "guide/",
            "guide/deep/",
            "guide/deep/a.md",
            "guide/b.md",
            "문서/",
            "문서/첫 글.md",
            "apple.Md",
            "guide-2.md",
            "readme.md",
            "Zebra.MARKDOWN",
        ]
    );
}

fn hidden_items_and_those_git_ignores_are_left_out(open: Open) {
    let dir = folder_with(&[
        ".hidden.md",
        ".obsidian/notes.md",
        "build/out.md",
        "docs/draft.md",
        "docs/kept.md",
        "docs/private.md",
        "excluded.md",
        "kept.md",
    ]);
    let git = Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(dir.path())
        .status();
    assert!(git.unwrap().success());
    // Hidden also when a rule includes it again.
    let rules = "build/\ndraft.md\n!.hidden.md\n!.obsidian/\n";
    write(dir.path(), ".gitignore", rules);
    write(dir.path(), "docs/.gitignore", "/private.md\n");
    write(dir.path(), ".git/info/exclude", "excluded.md\n");
    // Means something to other programs, not to git.
    write(dir.path(), ".ignore", "kept.md\n");

    assert_eq!(
        listed(&open(dir.path())),
        ["docs/", "docs/kept.md", "kept.md"]
    );
    // Also when the Vault is a folder within the repository.
    assert_eq!(listed(&open(&dir.path().join("docs"))), ["kept.md"]);
}

fn git(folder: &Path, args: &[&str]) {
    let git = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(folder)
        .output()
        .unwrap();
    assert!(git.status.success(), "{git:?}");
}

fn what_git_tracks_is_listed_although_a_rule_ignores_it(open: Open) {
    let dir = folder_with(&[
        "notes/.hidden/a.md",
        "notes/build/deep/tracked.md",
        "notes/build/tracked.png",
        "notes/build/untracked.md",
        "notes/gone.md",
        "notes/inner/tracked.md",
        "notes/inner/untracked.md",
        "notes/plain.md",
        "notes/메모.md",
        "tracked.md",
    ]);
    let notes = dir.path().join("notes");
    let long = format!("build/{}.md", "long".repeat(25));
    write(&notes, &long, "");
    let inner = notes.join("inner");
    git(&inner, &["init", "-q"]);
    git(&inner, &["add", "tracked.md"]);
    write(&inner, ".gitignore", "*.md\n");
    git(dir.path(), &["init", "-q"]);
    let tracked = [".hidden/a.md", "build/deep", "build/tracked.png", &long];
    for file in tracked
        .into_iter()
        .chain(["gone.md", "plain.md", "메모.md"])
    {
        git(&notes, &["add", file]);
    }
    fs::remove_file(notes.join("gone.md")).unwrap();
    write(
        dir.path(),
        ".gitignore",
        "build/\n메모.md\ngone.md\n.hidden\n",
    );

    let expected = [
        "build/",
        "build/deep/",
        "build/deep/tracked.md",
        &long,
        "inner/",
        "inner/tracked.md",
        "plain.md",
        "메모.md",
    ];
    // In every form that git writes it.
    for version in ["2", "4", "3"] {
        git(dir.path(), &["update-index", "--index-version", version]);
        if version == "3" {
            // Takes the flags that only this version has.
            git(&notes, &["update-index", "--skip-worktree", "plain.md"]);
        }
        assert_eq!(listed(&open(&notes)), expected, "version {version}");
    }

    git(dir.path(), &["commit", "-qm", "one"]);
    git(dir.path(), &["worktree", "add", "-q", "tree"]);
    let tree = listed(&open(&dir.path().join("tree/notes")));
    assert!(tree.contains(&"build/deep/tracked.md".into()), "{tree:?}");
}

#[cfg(unix)]
fn folders_behind_a_symlink_are_left_out_but_not_documents(open: Open) {
    use std::os::unix::fs::symlink;

    let elsewhere = folder_with(&["inside.md"]);
    let dir = folder_with(&["real/a.md"]);
    symlink(elsewhere.path(), dir.path().join("linked")).unwrap();
    symlink(elsewhere.path(), dir.path().join("linked.md")).unwrap();
    symlink(dir.path(), dir.path().join("real/loop")).unwrap();
    symlink("gone.md", dir.path().join("broken.md")).unwrap();
    symlink(
        elsewhere.path().join("inside.md"),
        dir.path().join("document.md"),
    )
    .unwrap();

    assert_eq!(
        listed(&open(dir.path())),
        ["real/", "real/a.md", "document.md"]
    );
    // The Vault itself may be reached through one.
    assert_eq!(listed(&open(&dir.path().join("linked"))), ["inside.md"]);
}

fn a_document_reads_as_it_is_written(open: Open) {
    let dir = folder_with(&[]);
    let text = "# 제목\r\n\r\nText\n";
    write(dir.path(), "문서/첫 글.md", text);

    let read = open(dir.path()).read("문서/첫 글.md").unwrap();

    assert_eq!(read.as_deref(), Some(text));
}

fn a_document_that_is_no_utf_8_or_exceeds_1_mib_has_no_text(open: Open) {
    let dir = folder_with(&[]);
    write(dir.path(), "latin.md", b"caf\xe9");
    write(dir.path(), "limit.md", "a".repeat(1024 * 1024));
    write(dir.path(), "long.md", "a".repeat(1024 * 1024 + 1));
    let vault = open(dir.path());

    assert_eq!(vault.read("latin.md").unwrap(), None);
    assert!(vault.read("limit.md").unwrap().is_some());
    assert_eq!(vault.read("long.md").unwrap(), None);
}

fn a_vault_or_document_that_is_gone_is_an_error(open: Open) {
    let dir = folder_with(&[]);

    let gone = open(&dir.path().join("gone")).entries();
    assert_eq!(gone.unwrap_err().kind(), ErrorKind::NotFound);
    let gone = open(dir.path()).read("gone.md");
    assert_eq!(gone.unwrap_err().kind(), ErrorKind::NotFound);
}

fn a_save_replaces_the_text_that_was_last_read(open: Open) {
    let dir = folder_with(&["guide/a.md"]);
    let vault = open(dir.path());

    vault.save("guide/a.md", "guide/a.md", "새 글\r\n").unwrap();

    let read = vault.read("guide/a.md").unwrap();
    assert_eq!(read.as_deref(), Some("새 글\r\n"));
    assert_eq!(files(&dir.path().join("guide")), ["a.md"]);
}

fn a_save_leaves_a_document_that_was_changed_outside(open: Open) {
    let dir = folder_with(&["a.md"]);
    let vault = open(dir.path());
    write(dir.path(), "a.md", "theirs");

    let saved = vault.save("a.md", "a.md", "mine");

    assert!(matches!(saved, Err(SaveError::Changed)), "{saved:?}");
    assert_eq!(vault.read("a.md").unwrap().as_deref(), Some("theirs"));
    assert_eq!(files(dir.path()), ["a.md"]);
}

fn a_save_does_not_bring_back_a_document_that_was_deleted_outside(open: Open) {
    let dir = folder_with(&["a.md"]);
    let vault = open(dir.path());
    fs::remove_file(dir.path().join("a.md")).unwrap();

    let saved = vault.save("a.md", "a.md", "mine");
    assert!(matches!(saved, Err(SaveError::Changed)), "{saved:?}");
    assert!(files(dir.path()).is_empty());

    // Unlike one whose Vault is gone, as with a disk that was taken out.
    let vault = open(&dir.path().join("gone"));
    let saved = vault.save("a.md", "a.md", "mine");
    assert!(matches!(saved, Err(SaveError::Failed(_))), "{saved:?}");
}

fn a_deleted_document_is_restored_with_its_folder_unless_it_is_back(open: Open) {
    let dir = folder_with(&["b.md"]);
    let vault = open(dir.path());

    vault.restore("deep/er/a.md", "mine\n").unwrap();
    assert_eq!(
        vault.read("deep/er/a.md").unwrap().as_deref(),
        Some("mine\n")
    );
    assert_eq!(files(&dir.path().join("deep/er")), ["a.md"]);

    let restored = vault.restore("b.md", "mine");
    assert!(matches!(restored, Err(SaveError::Changed)), "{restored:?}");
    assert_eq!(fs::read_to_string(dir.path().join("b.md")).unwrap(), "b.md");
    assert_eq!(vault.read("b.md").unwrap().as_deref(), Some("b.md"));

    let vault = open(&dir.path().join("gone"));
    let restored = vault.restore("a.md", "mine");
    assert!(
        matches!(restored, Err(SaveError::Failed(_))),
        "{restored:?}"
    );
    assert!(!dir.path().join("gone").exists());
}

fn a_read_only_document_is_not_saved(open: Open) {
    let dir = folder_with(&["a.md"]);
    let file = dir.path().join("a.md");
    let writable = fs::metadata(&file).unwrap().permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&file, read_only).unwrap();

    let saved = open(dir.path()).save("a.md", "a.md", "mine");

    // Windows does not delete it otherwise.
    fs::set_permissions(&file, writable).unwrap();
    assert!(matches!(saved, Err(SaveError::Failed(_))), "{saved:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "a.md");
    assert_eq!(files(dir.path()), ["a.md"]);
}

#[cfg(unix)]
fn a_save_keeps_the_permissions_and_a_symlink(open: Open) {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    let elsewhere = folder_with(&["real.md"]);
    let real = elsewhere.path().join("real.md");
    fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
    let dir = folder_with(&[]);
    let link = dir.path().join("link.md");
    symlink(&real, &link).unwrap();

    open(dir.path()).save("link.md", "real.md", "new").unwrap();

    assert!(link.is_symlink());
    assert_eq!(fs::read_to_string(&real).unwrap(), "new");
    let mode = fs::metadata(&real).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
}

#[cfg(unix)]
fn a_document_in_a_read_only_folder_is_not_saved(open: Open) {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = folder_with(&["a.md"]);
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o555)).unwrap();

    let saved = open(dir.path()).save("a.md", "a.md", "mine");

    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(saved, Err(SaveError::Failed(_))), "{saved:?}");
    assert_eq!(fs::read_to_string(dir.path().join("a.md")).unwrap(), "a.md");
}

fn documents_that_are_gone_can_be_added_in_their_places(open: Open) {
    let dir = folder_with(&["b/x.md", "c.md"]);
    let vault = open(dir.path());
    let mut entries = vault.entries().unwrap();

    let gone = ["a/deep/y.md", "b/a.md", "c.md"];
    add_documents(&mut entries, gone.map(String::from).to_vec());

    let paths: Vec<_> = entries.iter().map(|entry| &*entry.path).collect();
    assert_eq!(
        paths,
        [
            "a",
            "a/deep",
            "a/deep/y.md",
            "b",
            "b/a.md",
            "b/x.md",
            "c.md"
        ]
    );
}
