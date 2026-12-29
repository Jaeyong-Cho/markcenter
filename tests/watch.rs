//! What a Vault reports of changes to a real folder.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use markcenter::vault::Vault;
use markcenter::watch::{Changes, Watch, watch};
use tempfile::TempDir;

/// Longer than any report takes, also on a busy computer.
const PATIENCE: Duration = Duration::from_secs(20);
/// Longer than a report usually takes.
const QUIET: Duration = Duration::from_millis(1500);

struct Watched {
    dir: TempDir,
    watch: Watch,
    reports: Receiver<io::Result<Changes>>,
}

impl Watched {
    /// Watches a folder that holds `files`, once the first report is there.
    fn new(files: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for file in files {
            write(dir.path(), file, "old");
        }
        let (send, reports) = channel();
        let watch = watch(Vault::local(dir.path()), move |report| {
            // Fails only once the test is over.
            let _ = send.send(report);
        });
        let first = reports.recv_timeout(PATIENCE).unwrap().unwrap();
        assert!(first.entries.is_some());
        Self {
            dir,
            watch,
            reports,
        }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Waits until the `files` were reported, in one report or several. Returns the last list.
    fn expect(&self, files: &[&str]) -> Option<Vec<String>> {
        let expected: BTreeSet<String> = files.iter().map(|file| file.to_string()).collect();
        let mut reported = BTreeSet::new();
        let mut listed = None;
        let until = Instant::now() + PATIENCE;
        while reported != expected {
            let left = until.saturating_duration_since(Instant::now());
            let changes = match self.reports.recv_timeout(left) {
                Ok(changes) => changes.unwrap(),
                Err(_) => panic!("reported {reported:?} instead of {expected:?}"),
            };
            reported.extend(changes.files);
            assert!(reported.is_subset(&expected), "{reported:?}");
            if let Some(entries) = changes.entries {
                listed = Some(entries.into_iter().map(|entry| entry.path).collect());
            }
        }
        listed
    }

    fn expect_nothing(&self) {
        match self.reports.recv_timeout(QUIET) {
            Err(RecvTimeoutError::Timeout) => {}
            report => panic!("{report:?}"),
        }
    }
}

fn write(folder: &Path, file: &str, text: &str) {
    let file = folder.join(file);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

#[test]
fn the_first_report_holds_everything() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "a/b.md", "");
    write(dir.path(), "picture.png", "");
    let (send, reports) = channel();
    let _watch = watch(Vault::local(dir.path()), move |report| {
        let _ = send.send(report);
    });

    let first = reports.recv_timeout(PATIENCE).unwrap().unwrap();

    let paths = first.entries.unwrap().into_iter().map(|entry| entry.path);
    assert_eq!(paths.collect::<Vec<_>>(), ["a", "a/b.md"]);
    assert_eq!(first.files, ["a/b.md", "picture.png"]);
}

#[test]
fn a_changed_file_is_reported_without_a_list() {
    let vault = Watched::new(&["a.md", "sub/b.md", "picture.png"]);

    write(vault.path(), "sub/b.md", "new text");
    assert_eq!(vault.expect(&["sub/b.md"]), None);

    write(vault.path(), "picture.png", "new picture");
    assert_eq!(vault.expect(&["picture.png"]), None);
}

#[test]
fn files_that_come_and_go_are_reported_with_the_list() {
    let vault = Watched::new(&["a.md"]);

    write(vault.path(), "new/deep/b.md", "");
    let listed = vault.expect(&["new/deep/b.md"]).unwrap();
    assert_eq!(listed, ["new", "new/deep", "new/deep/b.md", "a.md"]);

    // In a folder that was not there at the start.
    write(vault.path(), "new/deep/c.md", "");
    vault.expect(&["new/deep/c.md"]);

    fs::remove_file(vault.path().join("a.md")).unwrap();
    let listed = vault.expect(&["a.md"]).unwrap();
    assert!(!listed.contains(&"a.md".to_owned()));

    fs::rename(vault.path().join("new"), vault.path().join("old")).unwrap();
    vault.expect(&[
        "new/deep/b.md",
        "new/deep/c.md",
        "old/deep/b.md",
        "old/deep/c.md",
    ]);
}

/// As git and many editors save.
#[test]
fn a_file_that_another_one_replaces_is_reported() {
    let vault = Watched::new(&["a.md"]);

    for text in ["one", "two"] {
        write(vault.path(), ".a.md.swp", text);
        fs::rename(vault.path().join(".a.md.swp"), vault.path().join("a.md")).unwrap();
        assert_eq!(vault.expect(&["a.md"]), None);
    }
}

#[test]
fn git_is_noticed() {
    let vault = Watched::new(&["a.md", "b.md"]);
    let git = |args: &[&str]| {
        let git = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "core.autocrlf=false"])
            .args(args)
            .current_dir(vault.path())
            .output()
            .unwrap();
        assert!(git.status.success(), "{git:?}");
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "one"]);
    write(vault.path(), "a.md", "changed");
    vault.expect(&["a.md"]);

    git(&["checkout", "-q", "--", "a.md"]);

    vault.expect(&["a.md"]);
    assert_eq!(
        fs::read_to_string(vault.path().join("a.md")).unwrap(),
        "old"
    );
}

#[test]
fn what_is_hidden_or_ignored_is_not_reported() {
    let vault = Watched::new(&["a.md"]);
    fs::create_dir(vault.path().join(".git")).unwrap();
    write(vault.path(), ".gitignore", "/out\n");
    write(vault.path(), "out/b.md", "");
    write(vault.path(), ".hidden/c.md", "");
    write(vault.path(), "out/b.md", "again");
    vault.expect_nothing();

    // What git ignores can change.
    write(vault.path(), ".gitignore", "");
    vault.expect(&["out/b.md"]);
}

#[test]
fn a_vault_that_is_gone_is_an_error_until_it_is_back() {
    let vault = Watched::new(&["sub/a.md"]);
    let folder = vault.path().to_owned();

    fs::remove_dir_all(&folder).unwrap();
    vault.watch.check();
    let until = Instant::now() + PATIENCE;
    // The Documents may be gone before the folder is.
    while vault.reports.recv_timeout(PATIENCE).unwrap().is_ok() {
        assert!(Instant::now() < until);
    }

    write(&folder, "a.md", "new");
    vault.watch.check();
    let mut back = vault.reports.recv_timeout(PATIENCE).unwrap().unwrap();
    while back.files.is_empty() {
        back = vault.reports.recv_timeout(PATIENCE).unwrap().unwrap();
    }
    assert!(back.files.contains(&"a.md".into()), "{back:?}");
    assert!(back.entries.is_some());

    // It is still watched.
    write(&folder, "b.md", "");
    vault.expect(&["b.md"]);
}

#[test]
fn a_check_without_changes_reports_nothing() {
    let vault = Watched::new(&["a.md"]);
    vault.watch.check();
    vault.expect_nothing();
}
