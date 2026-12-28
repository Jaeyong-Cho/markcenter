//! What becomes of the changes to an open Document, in real folders.

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;

use markcenter::document::{Document, Unsaved};
use markcenter::draft::Drafts;
use markcenter::vault::{SaveError, Vault};
use tempfile::TempDir;

/// A Vault with one Document, and the folder for Drafts.
struct Folders {
    vault: TempDir,
    drafts: TempDir,
}

impl Folders {
    fn new(text: &str) -> Self {
        let folders = Self {
            vault: tempfile::tempdir().unwrap(),
            drafts: tempfile::tempdir().unwrap(),
        };
        folders.write(text);
        folders
    }

    fn file(&self) -> PathBuf {
        self.vault.path().join("a.md")
    }

    fn write(&self, text: &str) {
        fs::write(self.file(), text).unwrap();
    }

    fn read(&self) -> String {
        fs::read_to_string(self.file()).unwrap()
    }

    fn drafts(&self) -> Drafts {
        // Not there until the first one is kept.
        Drafts::new(self.drafts.path().join("drafts"))
    }

    /// Opens the Document, as after a start of the app.
    fn open(&self) -> Document {
        open(self.vault.path(), self.drafts())
    }
}

fn open(vault: &Path, drafts: Drafts) -> Document {
    Document::open(Vault::local(vault), "a.md".into(), drafts)
        .unwrap()
        .unwrap()
}

/// What is in the file once the `source` in the editor was edited to `edited`.
fn saved(file: &str, edited: &str) -> String {
    let folders = Folders::new(file);
    let document = folders.open();
    document.set_source(edited);
    document.save().unwrap();
    folders.read()
}

fn assert_changed(saved: Result<(), Unsaved>) {
    let unsaved = saved.unwrap_err();
    assert!(matches!(unsaved.why, SaveError::Changed), "{unsaved:?}");
    assert!(unsaved.not_kept.is_none(), "{unsaved:?}");
}

#[test]
fn every_save_goes_on_from_the_one_before() {
    let folders = Folders::new("one");
    let document = folders.open();

    document.set_source("two");
    document.save().unwrap();
    document.set_source("three");
    document.save().unwrap();

    assert_eq!(folders.read(), "three");
    assert!(!folders.open().has_draft());
}

#[test]
fn the_editor_sees_plain_line_breaks_and_the_file_keeps_its_own() {
    assert_eq!(Folders::new("a\r\nb\r\n").open().source(), "a\nb\n");

    assert_eq!(saved("a\r\nb\r\n", "a\nnew\nb\n"), "a\r\nnew\r\nb\r\n");
    assert_eq!(saved("a\nb\n", "a\nnew\nb\n"), "a\nnew\nb\n");
    assert_eq!(saved("one line", "two\nlines"), "two\nlines");
    // Pasted from elsewhere.
    assert_eq!(saved("a\nb\n", "a\nnew\r\nb\n"), "a\nnew\nb\n");
}

#[test]
fn places_in_the_editor_and_in_the_file_match() {
    let document = Folders::new("가\r\nb\nc\r\n\r\nd").open();
    let (text, source) = (document.text(), document.source());

    for letter in ["가", "b", "c", "d"] {
        let (in_text, in_source) = (text.find(letter).unwrap(), source.find(letter).unwrap());
        assert_eq!(document.to_source(in_text), in_source);
        assert_eq!(document.from_source(in_source), in_text);
    }
}

#[test]
fn a_file_with_both_line_breaks_changes_only_where_it_was_edited() {
    let file = "a\r\nb\nc\r\nd\r\r\ne";

    assert_eq!(saved(file, "a\nb\nc\nd\r\ne"), file);
    assert_eq!(
        saved(file, "a\nb\nnew\nc\nd\r\ne"),
        "a\r\nb\nnew\r\nc\r\nd\r\r\ne"
    );
}

#[test]
fn line_breaks_outlast_a_save_without_any() {
    let folders = Folders::new("a\r\nb\r\n");
    let document = folders.open();

    document.set_source("");
    document.save().unwrap();
    document.set_source("x\ny");
    document.save().unwrap();

    assert_eq!(folders.read(), "x\r\ny");
}

#[test]
fn a_document_without_changes_is_not_written() {
    let folders = Folders::new("a\r\n");
    let document = folders.open();
    folders.write("theirs");

    document.set_source("a\n");
    document.save().unwrap();

    assert_eq!(folders.read(), "theirs");
}

#[test]
fn a_draft_that_cannot_be_saved_is_there_after_a_restart() {
    let folders = Folders::new("a\r\n");
    let document = folders.open();
    folders.write("theirs");
    document.set_source("mine\n");

    assert_changed(document.save());
    drop(document);

    let document = folders.open();
    assert!(document.has_draft());
    assert_eq!(document.source(), "mine\n");
    // It still knows what it was made from.
    assert_changed(document.save());
    assert_eq!(folders.read(), "theirs");

    folders.write("a\r\n");
    document.save().unwrap();
    assert_eq!(folders.read(), "mine\r\n");
    assert!(!folders.open().has_draft());
}

#[test]
fn a_draft_is_there_though_its_document_is_not() {
    let folders = Folders::new("a");
    let document = folders.open();
    fs::remove_file(folders.file()).unwrap();
    document.set_source("mine");
    assert_changed(document.save());

    let document = folders.open();

    assert_eq!(document.source(), "mine");
    assert_changed(document.save());
    assert!(!folders.file().exists());
}

#[test]
fn a_draft_that_was_undone_is_not_kept() {
    let folders = Folders::new("a");
    let document = folders.open();
    folders.write("theirs");
    document.set_source("mine");
    assert_changed(document.save());

    document.set_source("a");
    document.save().unwrap();

    let document = folders.open();
    assert_eq!(document.source(), "theirs");
}

/// As when the app stopped between the save and the removal of the Draft.
#[test]
fn a_draft_that_the_file_already_holds_is_none() {
    let folders = Folders::new("a");
    let document = folders.open();
    folders.write("theirs");
    document.set_source("mine");
    assert_changed(document.save());

    folders.write("mine");
    assert!(!folders.open().has_draft());

    // Also from then on.
    folders.write("newer");
    assert_eq!(folders.open().source(), "newer");
}

#[test]
fn drafts_of_different_vaults_are_kept_apart() {
    let folders = Folders::new("a");
    let other = Folders::new("a");
    let document = folders.open();
    folders.write("theirs");
    document.set_source("mine");
    assert_changed(document.save());

    assert!(!open(other.vault.path(), folders.drafts()).has_draft());
}

#[test]
fn a_draft_that_can_neither_be_saved_nor_kept_says_so() {
    let folders = Folders::new("a");
    let document = folders.open();
    // Where the folder for Drafts would be.
    fs::write(folders.drafts.path().join("drafts"), "").unwrap();
    folders.write("theirs");
    document.set_source("mine");

    let unsaved = document.save().unwrap_err();

    assert!(unsaved.not_kept.is_some());
    // It is still in memory.
    assert_eq!(document.source(), "mine");
}

/// As when the app quits during an automatic save.
#[test]
fn saves_at_the_same_time_end_with_the_last_text() {
    let folders = Folders::new("0");
    let document = folders.open();
    thread::scope(|scope| {
        for ix in 1..=50 {
            document.set_source(&ix.to_string());
            scope.spawn(|| document.save().unwrap());
        }
    });

    assert_eq!(folders.read(), "50");
}

#[test]
fn a_document_without_text_does_not_open() {
    let folders = Folders::new("");
    fs::write(folders.file(), b"caf\xe9").unwrap();
    let opened = Document::open(
        Vault::local(folders.vault.path()),
        "a.md".into(),
        folders.drafts(),
    );
    assert!(opened.unwrap().is_none());
}
