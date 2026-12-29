//! Creating, moving and deleting the Documents and folders of a Vault, in real folders, on this
//! computer and on another one.

#[cfg(unix)]
mod ssh;

use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::Duration;

use markcenter::vault::{BadName, CreateError, Trash, Vault, document_path};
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
    a_new_document_is_empty_and_listed,
    a_new_folder_is_listed,
    folders_that_miss_on_the_way_are_created,
    nothing_is_created_in_place_of_what_is_there,
    #[cfg(unix)]
    a_lack_of_permission_is_told_from_a_name_that_is_taken,
    #[cfg(unix)]
    a_document_is_not_created_through_a_broken_symlink,
    of_several_that_create_the_same_document_one_does,
    a_name_that_differs_only_in_case_is_the_same_where_the_disk_says_so,
    a_name_that_one_of_the_systems_refuses_is_refused_on_all,
    what_git_ignores_is_not_created,
    a_vault_that_is_gone_is_not_created_again,
    what_is_renamed_is_there_whole_and_only_there,
    nothing_is_replaced_by_what_is_renamed,
    a_name_can_change_only_in_case,
    a_folder_does_not_move_into_itself,
    a_rename_that_fails_leaves_no_folders,
    #[cfg(unix)]
    a_rename_without_permission_says_so,
    what_git_would_ignore_stays_where_it_is,
}

/// The Vault in `folder`.
fn open(folder: &Path) -> Vault {
    Vault::local(folder)
}

/// A Vault, and the folder that stands in for the trash.
struct Folders {
    open: Open,
    folder: TempDir,
    trash: TempDir,
}

impl Folders {
    /// On this computer, with `files`, each with its path as its text.
    fn new(files: &[&str]) -> Self {
        Self::on(open, files)
    }

    fn on(open: Open, files: &[&str]) -> Self {
        let folders = Self {
            open,
            folder: tempfile::tempdir().unwrap(),
            trash: tempfile::tempdir().unwrap(),
        };
        for file in files {
            folders.write(file, file);
        }
        folders
    }

    fn vault(&self) -> Vault {
        let trash = Trash::Folder(self.trash.path().into());
        (self.open)(self.folder.path()).with_trash(trash)
    }

    fn write(&self, file: &str, text: &str) {
        let file = self.folder.path().join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.folder.path().join(file)).unwrap()
    }

    /// The paths that the Vault lists. Those of folders end in `/`.
    fn listed(&self) -> Vec<String> {
        let entries = self.vault().entries().unwrap().into_iter();
        entries
            .map(|entry| entry.path + if entry.folder { "/" } else { "" })
            .collect()
    }
}

/// The names of all that is in `folder`, hidden or not.
fn names(folder: &Path) -> Vec<String> {
    let files = fs::read_dir(folder).unwrap();
    let mut names: Vec<_> = files
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn a_new_document_is_empty_and_listed(open: Open) {
    let folders = Folders::on(open, &["guide/a.md"]);

    let created = folders.vault().create_document("guide/첫 글.md");

    assert_eq!(created.unwrap(), "guide/첫 글.md");
    assert_eq!(folders.read("guide/첫 글.md"), "");
    assert_eq!(folders.listed(), ["guide/", "guide/a.md", "guide/첫 글.md"]);
}

fn a_new_folder_is_listed(open: Open) {
    let folders = Folders::on(open, &["guide/a.md"]);

    let created = folders.vault().create_folder("guide/deep");

    assert_eq!(created.unwrap(), "guide/deep");
    assert_eq!(folders.listed(), ["guide/", "guide/deep/", "guide/a.md"]);
}

fn folders_that_miss_on_the_way_are_created(open: Open) {
    let folders = Folders::on(open, &[]);

    folders.vault().create_document("a/b/c.md").unwrap();

    assert_eq!(folders.listed(), ["a/", "a/b/", "a/b/c.md"]);
}

fn nothing_is_created_in_place_of_what_is_there(open: Open) {
    let folders = Folders::on(open, &["a.md", "guide/b.md"]);
    let vault = folders.vault();
    fs::create_dir(folders.folder.path().join("folder.md")).unwrap();

    for created in [
        vault.create_document("a.md"),
        vault.create_document("folder.md"),
        vault.create_folder("a.md"),
        vault.create_folder("guide"),
    ] {
        assert!(matches!(created, Err(CreateError::Exists)), "{created:?}");
    }
    assert_eq!(folders.read("a.md"), "a.md");
    assert_eq!(
        folders.listed(),
        ["folder.md/", "guide/", "guide/b.md", "a.md"]
    );
}

#[cfg(unix)]
fn a_lack_of_permission_is_told_from_a_name_that_is_taken(open: Open) {
    use std::os::unix::fs::PermissionsExt as _;

    let folders = Folders::on(open, &["guide/a.md"]);
    let vault = folders.vault();
    let guide = folders.folder.path().join("guide");
    fs::set_permissions(&guide, fs::Permissions::from_mode(0o555)).unwrap();

    let denied = [
        vault.create_document("guide/new.md"),
        vault.create_folder("guide/new"),
    ];
    let taken = vault.create_document("guide/a.md");

    fs::set_permissions(&guide, fs::Permissions::from_mode(0o755)).unwrap();
    for created in denied {
        match created {
            Err(CreateError::Failed(error)) => {
                assert_eq!(error.kind(), ErrorKind::PermissionDenied);
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(matches!(taken, Err(CreateError::Exists)), "{taken:?}");
}

/// Where a check before the write would see nothing, as for a file that appears in between.
#[cfg(unix)]
fn a_document_is_not_created_through_a_broken_symlink(open: Open) {
    let folders = Folders::on(open, &[]);
    let elsewhere = folders.trash.path().join("elsewhere.md");
    std::os::unix::fs::symlink(&elsewhere, folders.folder.path().join("a.md")).unwrap();

    let created = folders.vault().create_document("a.md");

    assert!(matches!(created, Err(CreateError::Exists)), "{created:?}");
    assert!(!elsewhere.exists());
}

fn of_several_that_create_the_same_document_one_does(open: Open) {
    let folders = Folders::on(open, &[]);
    let vault = folders.vault();

    let created = thread::scope(|scope| {
        let all: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| vault.create_document("a.md").is_ok()))
            .collect();
        all.into_iter()
            .map(|one| one.join().unwrap())
            .filter(|created| *created)
            .count()
    });

    assert_eq!(created, 1);
}

fn a_name_that_differs_only_in_case_is_the_same_where_the_disk_says_so(open: Open) {
    let folders = Folders::on(open, &["Guide/Note.md"]);
    let vault = folders.vault();
    let one_case = folders.folder.path().join("guide").exists();

    let same = vault.create_document("Guide/note.md");
    let beside = vault.create_document("guide/new.md");

    if one_case {
        assert!(matches!(same, Err(CreateError::Exists)), "{same:?}");
        // As the Vault lists it, so that it is found in the tree.
        assert_eq!(beside.unwrap(), "Guide/new.md");
    } else {
        assert_eq!(same.unwrap(), "Guide/note.md");
        assert_eq!(beside.unwrap(), "guide/new.md");
    }
    assert_eq!(folders.read("Guide/Note.md"), "Guide/Note.md");
}

fn a_name_that_one_of_the_systems_refuses_is_refused_on_all(open: Open) {
    let folders = Folders::on(open, &[]);
    let vault = folders.vault();
    let long = "가".repeat(85) + ".md";
    let refused = [
        ("", BadName::Empty),
        ("a//b.md", BadName::Empty),
        ("/a.md", BadName::Empty),
        ("a:b.md", BadName::Character(':')),
        (r"a\b.md", BadName::Character('\\')),
        ("what?.md", BadName::Character('?')),
        ("a\tb.md", BadName::Character('\t')),
        ("con.md", BadName::Reserved),
        ("Aux", BadName::Reserved),
        ("lpt1.old.md", BadName::Reserved),
        ("COM¹.md", BadName::Reserved),
        ("a./b.md", BadName::End),
        ("a ", BadName::End),
        (&long, BadName::TooLong),
        // The Vault would not show these.
        (".hidden.md", BadName::Hidden),
        (".github/a.md", BadName::Hidden),
        ("../a.md", BadName::Hidden),
    ];

    for (path, why) in refused {
        for created in [vault.create_document(path), vault.create_folder(path)] {
            match created {
                Err(CreateError::Name(found)) => assert_eq!(found, why, "{path}"),
                other => panic!("{path}: {other:?}"),
            }
        }
    }
    assert!(names(folders.folder.path()).is_empty());

    for path in ["console.md", "com.md", "v1.2.md", "[a] #1 (b)!.md"] {
        assert_eq!(vault.create_document(path).unwrap(), path);
    }
}

fn what_git_ignores_is_not_created(open: Open) {
    let folders = Folders::on(open, &[]);
    let git = Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(folders.folder.path())
        .status();
    assert!(git.unwrap().success());
    folders.write(".gitignore", "build/\ndraft*\n");
    let vault = folders.vault();

    for created in [
        vault.create_document("draft.md"),
        vault.create_document("new/deep/draft.md"),
        vault.create_document("build/a.md"),
        vault.create_folder("build"),
    ] {
        assert!(matches!(created, Err(CreateError::Ignored)), "{created:?}");
    }
    assert_eq!(names(folders.folder.path()), [".git", ".gitignore"]);

    vault.create_document("kept.md").unwrap();
}

fn a_vault_that_is_gone_is_not_created_again(open: Open) {
    let folders = Folders::on(open, &[]);
    let gone = folders.folder.path().join("gone");

    let created = open(&gone).create_document("a/b.md");

    match created {
        Err(CreateError::Failed(error)) => assert_eq!(error.kind(), ErrorKind::NotFound),
        other => panic!("{other:?}"),
    }
    assert!(!gone.exists());
}

#[test]
fn what_the_user_types_becomes_a_document() {
    assert_eq!(document_path("note"), "note.md");
    assert_eq!(document_path("guide/v1.2"), "guide/v1.2.md");
    assert_eq!(document_path("note.txt"), "note.txt.md");
    assert_eq!(document_path("note.MD"), "note.MD");
    assert_eq!(document_path("note.markdown"), "note.markdown");
    // Still no name.
    assert_eq!(document_path(""), "");
    assert_eq!(document_path("guide/"), "guide/");
}

#[test]
fn what_is_deleted_goes_to_the_trash_whole() {
    let folders = Folders::new(&["a.md", "guide/b.md", "guide/deep/picture.png", "kept.md"]);
    let vault = folders.vault();

    vault.delete("a.md").unwrap();
    vault.delete("guide").unwrap();

    assert_eq!(folders.listed(), ["kept.md"]);
    let trash = folders.trash.path();
    assert_eq!(fs::read_to_string(trash.join("a.md")).unwrap(), "a.md");
    assert_eq!(names(&trash.join("guide")), ["b.md", "deep"]);
    assert_eq!(names(&trash.join("guide/deep")), ["picture.png"]);
}

#[test]
fn deleting_what_is_gone_is_an_error() {
    let folders = Folders::new(&[]);

    assert!(folders.vault().delete("a.md").is_err());
    // Nothing is there, so nothing reaches the trash of the system either.
    assert!(Vault::local(folders.folder.path()).delete("a.md").is_err());
}

fn what_is_renamed_is_there_whole_and_only_there(open: Open) {
    let folders = Folders::on(open, &["a.md", "guide/b.md", "guide/deep/picture.png"]);
    let vault = folders.vault();

    let renamed = vault.rename("a.md", "new/deep/첫 글.md").unwrap();
    assert_eq!(renamed, folders.vault().documents().unwrap()[1]);
    vault.rename("guide", "new/manual").unwrap();

    assert_eq!(
        folders.listed(),
        [
            "new/",
            "new/deep/",
            "new/deep/첫 글.md",
            "new/manual/",
            "new/manual/deep/",
            "new/manual/b.md"
        ]
    );
    assert_eq!(folders.read("new/deep/첫 글.md"), "a.md");
    assert_eq!(
        folders.read("new/manual/deep/picture.png"),
        "guide/deep/picture.png"
    );
}

fn nothing_is_replaced_by_what_is_renamed(open: Open) {
    let folders = Folders::on(open, &["a.md", "b.md", "guide/c.md"]);
    let vault = folders.vault();
    fs::create_dir(folders.folder.path().join("empty")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("nowhere", folders.folder.path().join("broken.md")).unwrap();
    let before = names(folders.folder.path());

    for (from, to) in [
        ("a.md", "b.md"),
        ("a.md", "empty"),
        ("guide", "empty"),
        ("guide", "a.md"),
        #[cfg(unix)]
        ("a.md", "broken.md"),
    ] {
        let renamed = vault.rename(from, to);
        assert!(
            matches!(renamed, Err(CreateError::Exists)),
            "{from} {to}: {renamed:?}"
        );
    }
    assert_eq!(names(folders.folder.path()), before);
    assert_eq!(folders.read("b.md"), "b.md");
    assert_eq!(folders.read("guide/c.md"), "guide/c.md");
}

fn a_name_can_change_only_in_case(open: Open) {
    let folders = Folders::on(open, &["note.md", "guide/a.md", "x/b.md", "x/other.md"]);
    let vault = folders.vault();
    let one_case = folders.folder.path().join("NOTE.md").exists();

    vault.rename("note.md", "Note.md").unwrap();
    vault.rename("guide", "Guide").unwrap();
    // Another item has the name, where the disk says so.
    let taken = vault.rename("x/b.md", "x/OTHER.md");

    assert_eq!(names(folders.folder.path()), ["Guide", "Note.md", "x"]);
    assert_eq!(folders.read("Note.md"), "note.md");
    assert_eq!(folders.read("x/other.md"), "x/other.md");
    assert_eq!(matches!(taken, Err(CreateError::Exists)), one_case);
    if !one_case {
        // Then both can be there, and neither replaces the other.
        folders.write("note.md", "second");
        let renamed = vault.rename("note.md", "Note.md");
        assert!(matches!(renamed, Err(CreateError::Exists)), "{renamed:?}");
    }
}

fn a_folder_does_not_move_into_itself(open: Open) {
    let folders = Folders::on(open, &["guide/a.md", "guide 2/b.md"]);
    let vault = folders.vault();
    let one_case = folders.folder.path().join("GUIDE").exists();

    let mut inside = vec!["guide/x", "guide/deep/er/x"];
    if one_case {
        inside.push("GUIDE/deep/x");
    }
    for to in inside {
        // Told before, since each system has its own answer for it.
        let checked = vault.check_rename("guide", to);
        assert!(matches!(checked, Err(CreateError::Inside)), "{checked:?}");
        let renamed = vault.rename("guide", to);
        assert!(matches!(renamed, Err(CreateError::Inside)), "{renamed:?}");
    }
    assert_eq!(names(&folders.folder.path().join("guide")), ["a.md"]);
    // This is another folder.
    vault.rename("guide", "guide 2/guide").unwrap();
}

fn a_rename_that_fails_leaves_no_folders(open: Open) {
    // A name that this system allows, and another does not.
    let odd = if cfg!(windows) {
        "가".repeat(85) + ".md"
    } else {
        "b?.md".into()
    };
    let folders = Folders::on(open, &["a.md", &odd]);
    let vault = folders.vault();

    match vault.rename("gone.md", "x/y/gone.md") {
        Err(CreateError::Failed(error)) => assert_eq!(error.kind(), ErrorKind::NotFound),
        other => panic!("{other:?}"),
    }
    let bad = vault.rename("a.md", "x/a?.md");
    assert!(matches!(
        bad,
        Err(CreateError::Name(BadName::Character('?')))
    ));
    assert_eq!(names(folders.folder.path()), ["a.md", &odd]);
    // What had such a name before may keep it.
    vault.rename(&odd, &format!("x/{odd}")).unwrap();
}

#[cfg(unix)]
fn a_rename_without_permission_says_so(open: Open) {
    use std::os::unix::fs::PermissionsExt as _;

    let folders = Folders::on(open, &["guide/a.md", "x/b.md"]);
    let vault = folders.vault();
    let guide = folders.folder.path().join("guide");
    fs::set_permissions(&guide, fs::Permissions::from_mode(0o555)).unwrap();

    let denied = [
        vault.rename("guide/a.md", "guide/b.md"),
        vault.rename("guide/a.md", "a.md"),
        vault.rename("x", "guide/x"),
    ];

    fs::set_permissions(&guide, fs::Permissions::from_mode(0o755)).unwrap();
    for renamed in denied {
        match renamed {
            Err(CreateError::Failed(error)) => {
                assert_eq!(error.kind(), ErrorKind::PermissionDenied);
            }
            other => panic!("{other:?}"),
        }
    }
}

/// Windows refuses it as long as a program has something in the folder open.
#[test]
fn a_folder_that_is_in_use_for_a_moment_is_renamed() {
    let folders = Folders::new(&["guide/a.md"]);
    let open = fs::File::open(folders.folder.path().join("guide/a.md")).unwrap();
    let reader = thread::spawn(move || {
        thread::sleep(Duration::from_millis(150));
        drop(open);
    });

    folders.vault().rename("guide", "manual").unwrap();

    reader.join().unwrap();
    assert_eq!(folders.read("manual/a.md"), "guide/a.md");
}

fn what_git_would_ignore_stays_where_it_is(open: Open) {
    let folders = Folders::on(open, &["a.md", "guide/b.md"]);
    let git = Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(folders.folder.path())
        .status();
    assert!(git.unwrap().success());
    folders.write(".gitignore", "build/\ndraft*\n");
    let vault = folders.vault();

    for (from, to) in [
        ("a.md", "draft.md"),
        ("a.md", "x/draft.md"),
        ("guide", "build"),
    ] {
        let renamed = vault.rename(from, to);
        assert!(
            matches!(renamed, Err(CreateError::Ignored)),
            "{from} {to}: {renamed:?}"
        );
    }
    assert_eq!(folders.listed(), ["guide/", "guide/b.md", "a.md"]);
}
