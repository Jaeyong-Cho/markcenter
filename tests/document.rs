//! What becomes of the changes to an open Document, in real folders.

#[cfg(unix)]
mod ssh;

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;

use markcenter::document::{self, Document, Theirs, Unsaved, Why};
use markcenter::draft::{Draft, Drafts, Pending};
use markcenter::vault::{Trash, Vault};
use tempfile::TempDir;

/// Opens the Vault in a folder.
type Open = fn(&Path) -> Vault;

/// Runs each test on this computer, and on another Machine.
macro_rules! on_each_machine {
    ($($name:ident,)*) => {
        mod local {
            $(#[test] fn $name() { super::$name(super::local_vault); })*
        }
        #[cfg(unix)]
        mod remote {
            $(#[test] fn $name() { super::$name(super::ssh::open); })*
        }
    };
}

on_each_machine! {
    every_save_goes_on_from_the_one_before,
    a_document_without_changes_is_not_written,
    a_draft_that_cannot_be_saved_is_there_after_a_restart,
    a_draft_is_there_though_its_document_is_not,
    a_draft_that_was_undone_is_not_kept,
    a_draft_that_the_file_already_holds_is_none,
    a_conflict_tells_what_the_file_holds,
    keeping_a_draft_leaves_the_file_as_it_is,
    a_draft_that_cannot_be_kept_can_still_be_saved,
    the_same_change_on_both_sides_is_no_conflict,
    keeping_mine_has_the_next_save_replace_what_the_file_holds,
    keeping_mine_spares_a_change_that_the_user_has_not_seen,
    keeping_mine_brings_a_deleted_document_back_with_its_folder,
    keeping_mine_spares_a_document_that_came_back,
    keeping_mine_does_not_replace_what_is_no_text,
    a_discarded_draft_is_not_kept_again,
    a_draft_that_can_neither_be_saved_nor_kept_says_so,
    saves_at_the_same_time_end_with_the_last_text,
    a_save_past_the_longest_text_is_no_change_outside,
    a_document_that_is_only_a_draft_can_be_discarded,
}

fn local_vault(folder: &Path) -> Vault {
    Vault::local(folder)
}

/// A Vault with one Document, and the folder for Drafts.
struct Folders {
    open: Open,
    vault: TempDir,
    drafts: TempDir,
}

impl Folders {
    fn new(text: &str) -> Self {
        Self::on(local_vault, text)
    }

    fn on(open: Open, text: &str) -> Self {
        let folders = Self {
            open,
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
        open((self.open)(self.vault.path()), self.drafts())
    }
}

fn open(vault: Vault, drafts: Drafts) -> Document {
    Document::open(vault, "a.md".into(), drafts)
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
    assert!(matches!(unsaved.why, Why::Conflict(_)), "{unsaved:?}");
    assert!(unsaved.not_kept.is_none(), "{unsaved:?}");
}

/// The Conflict that a save of the `document` runs into.
fn conflict(document: &Document) -> Theirs {
    match document.save().unwrap_err().why {
        Why::Conflict(theirs) => theirs,
        why => panic!("{why:?}"),
    }
}

fn every_save_goes_on_from_the_one_before(open: Open) {
    let folders = Folders::on(open, "one");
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
fn a_place_in_the_file_is_found_in_the_draft() {
    let folders = Folders::new("one\r\ntwo\r\nthree\r\n");
    let document = folders.open();
    assert_eq!(document.from_file(10), 10);
    document.set_source("zero\none\ntwo\nthree\n");
    assert_eq!(document.from_file(10), 16);
    assert_eq!(&document.text()[16..], "three\r\n");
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

fn a_document_without_changes_is_not_written(open: Open) {
    let folders = Folders::on(open, "a\r\n");
    let document = folders.open();
    folders.write("theirs");

    document.set_source("a\n");
    document.save().unwrap();

    assert_eq!(folders.read(), "theirs");
}

fn a_draft_that_cannot_be_saved_is_there_after_a_restart(open: Open) {
    let folders = Folders::on(open, "a\r\n");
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

fn a_draft_is_there_though_its_document_is_not(open: Open) {
    let folders = Folders::on(open, "a");
    let document = folders.open();
    fs::remove_file(folders.file()).unwrap();
    document.set_source("mine");
    assert_changed(document.save());

    let document = folders.open();

    assert_eq!(document.source(), "mine");
    assert_changed(document.save());
    assert!(!folders.file().exists());
}

fn a_draft_that_was_undone_is_not_kept(open: Open) {
    let folders = Folders::on(open, "a");
    let document = folders.open();
    folders.write("theirs");
    document.set_source("mine");
    assert_changed(document.save());

    document.set_source("a");
    assert!(!document.keep().unwrap());

    let document = folders.open();
    assert_eq!(document.source(), "theirs");
}

/// As when the app stopped between the save and the removal of the Draft.
fn a_draft_that_the_file_already_holds_is_none(open: Open) {
    let folders = Folders::on(open, "a");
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

fn a_conflict_tells_what_the_file_holds(open: Open) {
    let folders = Folders::on(open, "a");
    let document = folders.open();
    document.set_source("mine");

    folders.write("theirs");
    assert_eq!(conflict(&document), Theirs::Text("theirs".into()));
    // Also after a restart.
    assert_eq!(conflict(&folders.open()), Theirs::Text("theirs".into()));

    fs::write(folders.file(), b"caf\xe9").unwrap();
    assert_eq!(conflict(&document), Theirs::NoText);

    fs::remove_file(folders.file()).unwrap();
    assert_eq!(conflict(&document), Theirs::Deleted);
}

#[test]
fn a_save_by_the_app_is_no_change_outside() {
    let folders = Folders::new("a");
    let document = folders.open();
    document.set_source("mine");
    document.save().unwrap();
    // Not saved yet.
    document.set_source("mine, later");
    assert!(!document.is_changed_outside());

    folders.write("theirs");
    assert!(document.is_changed_outside());

    fs::remove_file(folders.file()).unwrap();
    assert!(document.is_changed_outside());
}

fn keeping_a_draft_leaves_the_file_as_it_is(open: Open) {
    let folders = Folders::on(open, "a\r\n");
    let document = folders.open();

    document.set_source("mine\n");
    assert!(document.keep().unwrap());

    assert_eq!(folders.read(), "a\r\n");
    let document = folders.open();
    assert!(document.has_draft());
    assert_eq!(document.source(), "mine\n");
    document.save().unwrap();
    assert_eq!(folders.read(), "mine\r\n");
    assert!(!folders.open().has_draft());
}

#[test]
fn a_draft_is_kept_during_a_conflict_too() {
    let folders = Folders::new("a");
    let document = folders.open();
    document.set_source("mine");
    folders.write("theirs");
    conflict(&document);

    document.set_source("mine, later");
    assert!(document.keep().unwrap());

    assert_eq!(folders.read(), "theirs");
    let document = folders.open();
    assert_eq!(document.source(), "mine, later");
    assert_eq!(
        document.find_conflict().unwrap(),
        Some(Theirs::Text("theirs".into()))
    );
}

fn a_draft_that_cannot_be_kept_can_still_be_saved(open: Open) {
    let folders = Folders::on(open, "a");
    let document = folders.open();
    // Where the folder for Drafts would be.
    fs::write(folders.drafts.path().join("drafts"), "").unwrap();
    document.set_source("mine");
    document.keep().unwrap_err();

    document.save().unwrap();

    assert_eq!(folders.read(), "mine");
}

#[test]
fn looking_for_a_conflict_writes_nothing_to_the_file() {
    let folders = Folders::new("a");
    let document = folders.open();
    document.set_source("mine");
    assert_eq!(document.find_conflict().unwrap(), None);
    assert_eq!(folders.read(), "a");

    folders.write("theirs");
    let theirs = Some(Theirs::Text("theirs".into()));
    assert_eq!(document.find_conflict().unwrap(), theirs);
    assert_eq!(folders.read(), "theirs");

    folders.write("a");
    assert_eq!(document.find_conflict().unwrap(), None);
    assert_eq!(folders.read(), "a");
    assert!(document.has_draft());

    folders.write("mine");
    assert_eq!(document.find_conflict().unwrap(), None);
    assert!(!document.has_draft());
}

#[test]
fn a_document_without_a_draft_has_no_conflict() {
    let folders = Folders::new("a");
    let document = folders.open();
    folders.write("theirs");
    assert_eq!(document.find_conflict().unwrap(), None);
}

fn the_same_change_on_both_sides_is_no_conflict(open: Open) {
    let folders = Folders::on(open, "a");
    let document = folders.open();
    document.set_source("same");
    folders.write("same");

    document.save().unwrap();

    document.set_source("next");
    document.save().unwrap();
    assert_eq!(folders.read(), "next");
}

fn keeping_mine_has_the_next_save_replace_what_the_file_holds(open: Open) {
    let folders = Folders::on(open, "a");
    let document = folders.open();
    document.set_source("mine");
    folders.write("theirs");
    let theirs = conflict(&document);

    document.keep_mine(&theirs);
    assert_eq!(document.find_conflict().unwrap(), None);
    document.keep().unwrap();
    assert_eq!(folders.read(), "theirs");

    // The choice outlasts a restart.
    let document = folders.open();
    assert_eq!(document.find_conflict().unwrap(), None);
    document.save().unwrap();

    assert_eq!(folders.read(), "mine");
    assert!(!folders.open().has_draft());
    // Saved as usual from then on.
    document.set_source("mine, later");
    document.save().unwrap();
    assert_eq!(folders.read(), "mine, later");
}

fn keeping_mine_spares_a_change_that_the_user_has_not_seen(open: Open) {
    let folders = Folders::on(open, "a");
    let document = folders.open();
    document.set_source("mine");
    folders.write("theirs");
    let theirs = conflict(&document);
    folders.write("newer");

    document.keep_mine(&theirs);
    assert_changed(document.save());

    assert_eq!(folders.read(), "newer");
    assert_eq!(folders.open().source(), "mine");
}

fn keeping_mine_brings_a_deleted_document_back_with_its_folder(open: Open) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("deep/er");
    let file = folder.join("a.md");
    fs::create_dir_all(&folder).unwrap();
    fs::write(&file, "a").unwrap();
    let drafts = tempfile::tempdir().unwrap();
    let drafts = Drafts::new(drafts.path());
    let vault = open(dir.path());
    let document = Document::open(vault, "deep/er/a.md".into(), drafts);
    let document = document.unwrap().unwrap();
    document.set_source("mine");
    fs::remove_dir_all(dir.path().join("deep")).unwrap();
    let theirs = conflict(&document);

    document.keep_mine(&theirs);
    assert_eq!(document.find_conflict().unwrap(), None);
    assert!(!file.exists());
    document.save().unwrap();

    assert_eq!(fs::read_to_string(file).unwrap(), "mine");
}

fn keeping_mine_spares_a_document_that_came_back(open: Open) {
    let folders = Folders::on(open, "a");
    let document = folders.open();
    document.set_source("mine");
    fs::remove_file(folders.file()).unwrap();
    let theirs = conflict(&document);
    folders.write("theirs");

    document.keep_mine(&theirs);
    assert_changed(document.save());

    assert_eq!(folders.read(), "theirs");
}

/// The app could not tell whether it is still what the user saw.
fn keeping_mine_does_not_replace_what_is_no_text(open: Open) {
    let folders = Folders::on(open, "a");
    let document = folders.open();
    document.set_source("mine");
    fs::write(folders.file(), b"caf\xe9").unwrap();
    let theirs = conflict(&document);

    document.keep_mine(&theirs);
    assert_changed(document.save());

    assert_eq!(fs::read(folders.file()).unwrap(), b"caf\xe9");
}

#[test]
fn reading_theirs_leaves_the_draft_until_it_is_discarded() {
    let folders = Folders::new("a\n");
    let document = folders.open();
    document.set_source("mine\n");
    folders.write("theirs\r\n");
    conflict(&document);

    let theirs = document.read_again().unwrap().unwrap();

    assert_eq!(theirs.text(), "theirs\r\n");
    assert!(!theirs.has_draft());
    assert_eq!(folders.open().source(), "mine\n");
    document.discard_draft().unwrap();
    assert_eq!(folders.open().source(), "theirs\n");
    // With the line breaks of the file.
    theirs.set_source("theirs\nnew\n");
    theirs.save().unwrap();
    assert_eq!(folders.read(), "theirs\r\nnew\r\n");
}

/// As when the app keeps it while the user discards it.
fn a_discarded_draft_is_not_kept_again(open: Open) {
    let folders = Folders::on(open, "a");
    let document = folders.open();
    document.set_source("mine");
    document.keep().unwrap();

    document.discard_draft().unwrap();

    assert!(!document.keep().unwrap());
    assert!(!folders.open().has_draft());
}

/// As when the app stopped while it kept one.
#[test]
fn a_half_kept_draft_is_not_listed() {
    let folders = Folders::new("a");
    let vault = Vault::local(folders.vault.path()).id();
    let document = folders.open();
    document.set_source("mine");
    document.keep().unwrap();
    let kept = folders.drafts.path().join("drafts");
    let file = fs::read_dir(&kept).unwrap().next().unwrap().unwrap();
    fs::rename(file.path(), kept.join(".markcenter-1-0.tmp")).unwrap();

    assert!(folders.drafts().documents(&vault).unwrap().is_empty());
}

/// So that they can be shown when their Documents are gone.
#[test]
fn the_kept_drafts_of_a_vault_can_be_listed() {
    let folders = Folders::new("a");
    let vault = Vault::local(folders.vault.path()).id();
    assert!(folders.drafts().documents(&vault).unwrap().is_empty());
    let document = folders.open();
    document.set_source("mine");
    folders.write("theirs");
    conflict(&document);

    assert_eq!(folders.drafts().documents(&vault).unwrap(), ["a.md"]);
    assert!(folders.drafts().documents("other").unwrap().is_empty());
}

#[test]
fn drafts_of_different_vaults_are_kept_apart() {
    let folders = Folders::new("a");
    let other = Folders::new("a");
    let document = folders.open();
    folders.write("theirs");
    document.set_source("mine");
    assert_changed(document.save());

    assert!(!open(local_vault(other.vault.path()), folders.drafts()).has_draft());
}

fn a_draft_that_can_neither_be_saved_nor_kept_says_so(open: Open) {
    let folders = Folders::on(open, "a");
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

/// As when the user presses the key again before the last save ended.
fn saves_at_the_same_time_end_with_the_last_text(open: Open) {
    let folders = Folders::on(open, "0");
    let document = folders.open();
    thread::scope(|scope| {
        for ix in 1..=50 {
            document.set_source(&ix.to_string());
            scope.spawn(|| document.save().unwrap());
        }
    });

    assert_eq!(folders.read(), "50");
}

fn a_save_past_the_longest_text_is_no_change_outside(open: Open) {
    let folders = Folders::on(open, "a");
    let vault = open(folders.vault.path());
    let document = self::open(vault.clone(), folders.drafts());
    let long = "y".repeat(1024 * 1024 + 1);
    document.set_source(&long);
    document.save().unwrap();
    vault.documents().unwrap();
    assert!(!document.is_changed_outside());

    document.set_source(&(long.clone() + "more"));
    document.keep().unwrap();
    assert_eq!(document.find_conflict().unwrap(), None);
    // Also after a restart.
    assert_eq!(folders.open().find_conflict().unwrap(), None);
    document.save().unwrap();
    assert_eq!(folders.read(), long.clone() + "more");

    document.set_source("mine");
    folders.write(&(long + "outs"));
    let theirs = conflict(&document);
    assert_eq!(theirs, Theirs::NoText);
}

/// Its file was deleted outside the app.
fn a_document_that_is_only_a_draft_can_be_discarded(open: Open) {
    let folders = Folders::on(open, "a");
    let vault = open(folders.vault.path());
    let document = self::open(vault.clone(), folders.drafts());
    document.set_source("mine");
    document.keep().unwrap();
    fs::remove_file(folders.file()).unwrap();

    document::delete(&vault, "a.md", &folders.drafts()).unwrap();
    assert!(folders.drafts().documents(&vault.id()).unwrap().is_empty());
    document::delete(&vault, "a.md", &folders.drafts()).unwrap_err();

    // It may be back once the folder of the Vault is.
    document.set_source("again");
    document.keep().unwrap();
    fs::remove_dir(folders.vault.path()).unwrap();
    document::delete(&vault, "a.md", &folders.drafts()).unwrap_err();
    assert_eq!(folders.drafts().documents(&vault.id()).unwrap(), ["a.md"]);
    fs::create_dir(folders.vault.path()).unwrap();
}

#[test]
fn a_draft_is_found_however_the_folder_was_written() {
    let folders = Folders::new("a");
    let written = |end: &str| format!("{}{end}", folders.vault.path().display());
    let keep = |text: &str| {
        // As it was kept before the paths were normalized.
        let draft = Draft {
            vault: written("/"),
            document: "a.md".into(),
            base: "a".into(),
            text: text.into(),
            pending: Pending::default(),
        };
        folders.drafts().keep(&draft).unwrap();
    };
    keep("mine");
    let vault = Vault::local(written("/"));
    assert_eq!(vault.id(), Vault::local(written("")).id());

    folders.drafts().adopt(&vault.id()).unwrap();

    assert_eq!(folders.drafts().documents(&vault.id()).unwrap(), ["a.md"]);
    assert_eq!(folders.open().text(), "mine");
    assert!(
        folders
            .drafts()
            .documents(&written("/"))
            .unwrap()
            .is_empty()
    );

    // The newer one stays, and the other is not lost.
    keep("older");
    folders.drafts().adopt(&vault.id()).unwrap();
    assert_eq!(folders.open().text(), "mine");
    assert_eq!(folders.drafts().documents(&written("/")).unwrap(), ["a.md"]);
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

#[test]
fn deleting_a_document_drops_its_draft_but_only_once_it_is_in_the_trash() {
    let folders = Folders::new("a");
    let document = folders.open();
    folders.write("theirs");
    document.set_source("mine");
    assert_changed(document.save());
    let trash = tempfile::tempdir().unwrap();
    let vault = |trash: PathBuf| {
        Vault::local(folders.vault.path()).with_trash(Trash::Folder(trash.join("trash")))
    };

    // There is no such trash yet.
    document::delete(&vault(trash.path().into()), "a.md", &folders.drafts()).unwrap_err();
    assert!(folders.open().has_draft());

    fs::create_dir(trash.path().join("trash")).unwrap();
    document::delete(&vault(trash.path().into()), "a.md", &folders.drafts()).unwrap();
    assert!(!folders.file().exists());

    // A new one of the same name starts anew.
    folders.write("");
    assert_eq!(folders.open().source(), "");
}

#[test]
fn a_document_that_is_still_open_does_not_come_back_once_deleted() {
    let folders = Folders::new("a");
    let trash = tempfile::tempdir().unwrap();
    let vault = Vault::local(folders.vault.path()).with_trash(Trash::Folder(trash.path().into()));
    let document = folders.open();
    document.set_source("mine");
    document.save().unwrap();

    document::delete(&vault, "a.md", &folders.drafts()).unwrap();
    document.set_source("typed later");

    assert_changed(document.save());
    assert!(!folders.file().exists());
    let trashed = fs::read_to_string(trash.path().join("a.md")).unwrap();
    assert_eq!(trashed, "mine");
}

#[test]
fn the_drafts_within_a_folder_are_known() {
    let folders = Folders::new("a");
    let drafts = folders.drafts();
    assert!(drafts.within("vault", "guide").unwrap().is_empty());
    for (vault, document) in [
        ("vault", "guide/b.md"),
        ("vault", "guide/deep/a.md"),
        ("vault", "guide.md"),
        ("vault", "guide-2/a.md"),
        ("other", "guide/c.md"),
    ] {
        let [vault, document, base, text] = [vault, document, "", "text"].map(String::from);
        let draft = Draft {
            vault,
            document,
            base,
            text,
            pending: Pending::default(),
        };
        drafts.keep(&draft).unwrap();
    }

    let within = |path| drafts.within("vault", path).unwrap();
    assert_eq!(within("guide"), ["guide/b.md", "guide/deep/a.md"]);
    assert_eq!(within("guide.md"), ["guide.md"]);
}
