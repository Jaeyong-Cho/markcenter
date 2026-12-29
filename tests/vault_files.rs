//! Creating and deleting the Documents and folders of a Vault, in real folders.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;
use std::thread;

use markcenter::vault::{BadName, CreateError, Trash, Vault, document_path};
use tempfile::TempDir;

/// A Vault, and the folder that stands in for the trash.
struct Folders {
    folder: TempDir,
    trash: TempDir,
}

impl Folders {
    /// With `files`, each with its path as its text.
    fn new(files: &[&str]) -> Self {
        let folders = Self {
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
        Vault::local(self.folder.path()).with_trash(trash)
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

#[test]
fn a_new_document_is_empty_and_listed() {
    let folders = Folders::new(&["guide/a.md"]);

    let created = folders.vault().create_document("guide/첫 글.md");

    assert_eq!(created.unwrap(), "guide/첫 글.md");
    assert_eq!(folders.read("guide/첫 글.md"), "");
    assert_eq!(folders.listed(), ["guide/", "guide/a.md", "guide/첫 글.md"]);
}

#[test]
fn a_new_folder_is_listed() {
    let folders = Folders::new(&["guide/a.md"]);

    let created = folders.vault().create_folder("guide/deep");

    assert_eq!(created.unwrap(), "guide/deep");
    assert_eq!(folders.listed(), ["guide/", "guide/deep/", "guide/a.md"]);
}

#[test]
fn folders_that_miss_on_the_way_are_created() {
    let folders = Folders::new(&[]);

    folders.vault().create_document("a/b/c.md").unwrap();

    assert_eq!(folders.listed(), ["a/", "a/b/", "a/b/c.md"]);
}

#[test]
fn nothing_is_created_in_place_of_what_is_there() {
    let folders = Folders::new(&["a.md", "guide/b.md"]);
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
#[test]
fn a_lack_of_permission_is_told_from_a_name_that_is_taken() {
    use std::os::unix::fs::PermissionsExt as _;

    let folders = Folders::new(&["guide/a.md"]);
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
#[test]
fn a_document_is_not_created_through_a_broken_symlink() {
    let folders = Folders::new(&[]);
    let elsewhere = folders.trash.path().join("elsewhere.md");
    std::os::unix::fs::symlink(&elsewhere, folders.folder.path().join("a.md")).unwrap();

    let created = folders.vault().create_document("a.md");

    assert!(matches!(created, Err(CreateError::Exists)), "{created:?}");
    assert!(!elsewhere.exists());
}

#[test]
fn of_several_that_create_the_same_document_one_does() {
    let folders = Folders::new(&[]);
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

#[test]
fn a_name_that_differs_only_in_case_is_the_same_where_the_disk_says_so() {
    let folders = Folders::new(&["Guide/Note.md"]);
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

#[test]
fn a_name_that_one_of_the_systems_refuses_is_refused_on_all() {
    let folders = Folders::new(&[]);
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

#[test]
fn what_git_ignores_is_not_created() {
    let folders = Folders::new(&[]);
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

#[test]
fn a_vault_that_is_gone_is_not_created_again() {
    let folders = Folders::new(&[]);
    let gone = folders.folder.path().join("gone");

    let created = Vault::local(&gone).create_document("a/b.md");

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
