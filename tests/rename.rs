//! Renaming and moving in a Vault with its Links and Drafts, in real folders, on this computer and on
//! another one.

#[cfg(unix)]
mod ssh;

use std::fs;
use std::path::Path;

use markcenter::document::{Document, Theirs};
use markcenter::draft::{Draft, Drafts, Pending};
use markcenter::rename::{Journal, NotRepaired, Plan, Why};
use markcenter::vault::{CreateError, Vault};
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
    a_rename_tells_what_it_changes_and_then_does_it,
    a_draft_moves_with_its_document_and_stays_out_of_the_file,
    a_save_that_waits_moves_with_its_document,
    a_draft_that_links_to_what_moves_is_repaired_with_its_file,
    a_conflict_stays_one,
    the_draft_of_a_deleted_document_is_not_replaced,
    what_was_changed_since_is_left_alone_and_named,
    a_document_that_cannot_be_read_is_named_before,
    a_document_that_cannot_be_written_is_named_and_stays_whole,
    nothing_changes_when_the_item_cannot_move,
    a_move_that_a_crash_cut_off_is_finished,
    a_folder_moves_with_its_documents_and_drafts,
}

/// The Vault in `folder`.
fn open(folder: &Path) -> Vault {
    Vault::local(folder)
}

/// A Vault, and where the app keeps its own files.
struct Folders {
    vault: Vault,
    folder: TempDir,
    own: TempDir,
}

impl Folders {
    fn on(open: Open, files: &[(&str, &str)]) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let folders = Self {
            vault: open(folder.path()),
            folder,
            own: tempfile::tempdir().unwrap(),
        };
        for (file, text) in files {
            folders.write(file, text);
        }
        folders
    }

    fn vault(&self) -> Vault {
        self.vault.clone()
    }

    fn drafts(&self) -> Drafts {
        Drafts::new(self.own.path().join("drafts"))
    }

    fn journal(&self) -> Journal {
        Journal::new(self.own.path().join("moves"))
    }

    fn write(&self, file: &str, text: impl AsRef<[u8]>) {
        let file = self.folder.path().join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.folder.path().join(file)).unwrap()
    }

    fn keep_draft(&self, document: &str, base: &str, text: &str) {
        let draft = Draft {
            vault: self.vault().id(),
            document: document.into(),
            base: base.into(),
            text: text.into(),
            pending: Pending::default(),
        };
        self.drafts().keep(&draft).unwrap();
    }

    /// The base and the text of the Draft.
    fn draft(&self, document: &str) -> Option<(String, String)> {
        let draft = self.drafts().load(&self.vault().id(), document).unwrap()?;
        Some((draft.base, draft.text))
    }

    fn plan(&self, from: &str, to: &str) -> Plan {
        Plan::new(&self.vault(), &self.drafts(), from, to).unwrap()
    }

    fn carry_out(&self, plan: &mut Plan) -> Result<Vec<NotRepaired>, CreateError> {
        plan.carry_out(&self.vault(), &self.drafts(), &self.journal())
    }

    /// Finishes a move as the app does after a start.
    fn finish(&self) -> Option<(Plan, Vec<NotRepaired>)> {
        let journal = self.journal();
        let resumed = journal.resume(&self.vault(), &self.drafts()).unwrap();
        let (mut plan, mut not_repaired) = resumed?;
        not_repaired.extend(plan.repair(&self.vault(), &journal));
        Some((plan, not_repaired))
    }

    fn open(&self, document: &str) -> Document {
        let document = Document::open(self.vault(), document.into(), self.drafts());
        document.unwrap().unwrap()
    }
}

/// The Links that change, by the Document that they are in.
fn links(plan: &Plan) -> Vec<(&str, usize)> {
    let links = plan.links.iter();
    links.map(|(path, count)| (&**path, *count)).collect()
}

fn a_rename_tells_what_it_changes_and_then_does_it(open: Open) {
    let folders = Folders::on(
        open,
        &[
            ("a.md", "[[note]] [n](guide/note.md)\r\n[[b]]"),
            ("b.md", "nothing"),
            ("guide/note.md", "[a](../a.md) ![p](p.png)"),
            ("guide/other.md", "[n](note.md)"),
        ],
    );

    let mut plan = folders.plan("guide/note.md", "memo.md");

    assert_eq!(
        links(&plan),
        [("a.md", 2), ("guide/note.md", 2), ("guide/other.md", 1)]
    );
    // Only told so far.
    assert_eq!(folders.read("guide/other.md"), "[n](note.md)");

    assert!(folders.carry_out(&mut plan).unwrap().is_empty());

    assert_eq!(folders.read("a.md"), "[[memo]] [n](memo.md)\r\n[[b]]");
    assert_eq!(folders.read("memo.md"), "[a](a.md) ![p](guide/p.png)");
    assert_eq!(folders.read("guide/other.md"), "[n](../memo.md)");
    assert_eq!(
        folders.vault().documents().unwrap(),
        ["guide/other.md", "a.md", "b.md", "memo.md"]
    );
}

fn a_draft_moves_with_its_document_and_stays_out_of_the_file(open: Open) {
    let folders = Folders::on(open, &[("guide/note.md", "[a](a.md)"), ("guide/a.md", "")]);
    folders.keep_draft("guide/note.md", "[a](a.md)", "[a](a.md) typed [b](a.md)");

    let mut plan = folders.plan("guide/note.md", "note.md");
    assert_eq!(links(&plan), [("guide/note.md", 2)]);
    assert!(folders.carry_out(&mut plan).unwrap().is_empty());

    assert_eq!(folders.read("note.md"), "[a](guide/a.md)");
    assert_eq!(folders.draft("guide/note.md"), None);
    let document = folders.open("note.md");
    assert_eq!(document.text(), "[a](guide/a.md) typed [b](guide/a.md)");
    assert_eq!(document.find_conflict().unwrap(), None);
    document.save().unwrap();
    assert_eq!(
        folders.read("note.md"),
        "[a](guide/a.md) typed [b](guide/a.md)"
    );
}

/// As on another Machine that cannot be reached.
fn a_save_that_waits_moves_with_its_document(open: Open) {
    let folders = Folders::on(open, &[("guide/note.md", "[a](a.md)"), ("guide/a.md", "")]);
    folders.keep_draft("guide/note.md", "[a](a.md)", "later");
    let id = folders.vault().id();
    let mut draft = folders
        .drafts()
        .load(&id, "guide/note.md")
        .unwrap()
        .unwrap();
    draft.pending.asked = Some("[a](a.md) asked".into());
    folders.drafts().keep(&draft).unwrap();

    let mut plan = folders.plan("guide/note.md", "note.md");
    assert!(folders.carry_out(&mut plan).unwrap().is_empty());

    assert_eq!(folders.drafts().waiting(&id).unwrap(), ["note.md"]);
    let document = folders.open("note.md");
    document.save_asked().unwrap();
    assert_eq!(folders.read("note.md"), "[a](guide/a.md) asked");
    assert_eq!(document.text(), "later");
    assert!(document.has_draft() && document.waiting().is_none());
}

fn a_draft_that_links_to_what_moves_is_repaired_with_its_file(open: Open) {
    let folders = Folders::on(
        open,
        &[("a.md", "[[note]]"), ("b.md", "x"), ("note.md", "")],
    );
    folders.keep_draft("a.md", "[[note]]", "[[note]] typed");
    // Only its Draft has a Link.
    folders.keep_draft("b.md", "x", "x [[note]]");

    let mut plan = folders.plan("note.md", "memo.md");
    assert_eq!(links(&plan), [("a.md", 1), ("b.md", 1)]);
    assert!(folders.carry_out(&mut plan).unwrap().is_empty());

    assert_eq!(folders.read("a.md"), "[[memo]]");
    assert_eq!(folders.read("b.md"), "x");
    for (path, text) in [("a.md", "[[memo]] typed"), ("b.md", "x [[memo]]")] {
        let document = folders.open(path);
        assert_eq!(document.text(), text);
        assert_eq!(document.find_conflict().unwrap(), None);
    }
}

fn a_conflict_stays_one(open: Open) {
    let folders = Folders::on(open, &[("a.md", "[[note]] theirs"), ("note.md", "")]);
    folders.keep_draft("a.md", "[[note]]", "[[note]] mine");

    let mut plan = folders.plan("note.md", "memo.md");
    assert!(folders.carry_out(&mut plan).unwrap().is_empty());

    let document = folders.open("a.md");
    assert_eq!(document.text(), "[[memo]] mine");
    assert_eq!(
        document.find_conflict().unwrap(),
        Some(Theirs::Text("[[memo]] theirs".into()))
    );
}

fn the_draft_of_a_deleted_document_is_not_replaced(open: Open) {
    let folders = Folders::on(open, &[("note.md", "")]);
    folders.keep_draft("gone.md", "", "all that is left");
    folders.keep_draft("guide/gone.md", "", "all that is left");

    for to in ["gone.md", "guide"] {
        let plan = Plan::new(&folders.vault(), &folders.drafts(), "note.md", to);
        assert!(matches!(plan, Err(CreateError::Exists)), "{plan:?}");
    }
}

fn what_was_changed_since_is_left_alone_and_named(open: Open) {
    let folders = Folders::on(
        open,
        &[
            ("a.md", "[[note]]"),
            ("b.md", "[[note]]"),
            ("c.md", "[[note]]"),
            ("d.md", ""),
            ("note.md", ""),
        ],
    );
    folders.keep_draft("d.md", "", "[[note]]");
    let mut plan = folders.plan("note.md", "memo.md");
    folders.write("a.md", "[[note]] changed");
    fs::remove_file(folders.folder.path().join("b.md")).unwrap();
    folders.keep_draft("d.md", "", "[[note]] typed");

    let not_repaired = folders.carry_out(&mut plan).unwrap();

    let named: Vec<_> = not_repaired.iter().map(|it| &*it.document).collect();
    assert_eq!(named, ["a.md", "b.md", "d.md"]);
    assert!(not_repaired.iter().all(|it| matches!(it.why, Why::Changed)));
    assert_eq!(folders.read("a.md"), "[[note]] changed");
    assert_eq!(folders.draft("d.md").unwrap().1, "[[note]] typed");
    // The others are repaired all the same.
    assert_eq!(folders.read("c.md"), "[[memo]]");
}

fn a_document_that_cannot_be_read_is_named_before(open: Open) {
    let folders = Folders::on(open, &[("a.md", ""), ("note.md", "")]);
    folders.write("latin.md", b"[[note]] \xe9");

    let plan = folders.plan("note.md", "memo.md");

    assert_eq!(plan.unchecked, ["latin.md"]);
    assert!(links(&plan).is_empty());
}

fn a_document_that_cannot_be_written_is_named_and_stays_whole(open: Open) {
    let folders = Folders::on(open, &[("a.md", "[[note]]"), ("note.md", "")]);
    let file = folders.folder.path().join("a.md");
    let mut permissions = fs::metadata(&file).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&file, permissions).unwrap();

    let not_repaired = folders
        .carry_out(&mut folders.plan("note.md", "memo.md"))
        .unwrap();

    assert_eq!(not_repaired.len(), 1);
    assert_eq!(not_repaired[0].document, "a.md");
    assert!(matches!(not_repaired[0].why, Why::Failed(_)));
    assert_eq!(folders.read("a.md"), "[[note]]");
}

fn nothing_changes_when_the_item_cannot_move(open: Open) {
    let folders = Folders::on(open, &[("a.md", "[[note]]"), ("note.md", "file")]);
    folders.keep_draft("note.md", "file", "draft");
    let mut plan = folders.plan("note.md", "memo.md");
    // Created by another program meanwhile.
    folders.write("memo.md", "other");

    let moved = folders.carry_out(&mut plan);

    assert!(matches!(moved, Err(CreateError::Exists)), "{moved:?}");
    assert_eq!(folders.read("a.md"), "[[note]]");
    assert_eq!(folders.read("memo.md"), "other");
    assert_eq!(folders.draft("note.md").unwrap().1, "draft");
    assert!(folders.finish().is_none());
}

fn a_move_that_a_crash_cut_off_is_finished(open: Open) {
    let new = || {
        let folders = Folders::on(
            open,
            &[
                ("a.md", "[[note]]"),
                ("b.md", "[[note]]"),
                ("c.md", "[[note]]"),
                ("guide/note.md", "[a](../a.md)"),
            ],
        );
        folders.keep_draft("guide/note.md", "[a](../a.md)", "[a](../a.md) typed");
        folders.keep_draft("c.md", "[[note]]", "[[note]] typed");
        folders
    };
    let finish = |folders: &Folders| {
        let finished = folders.finish();
        // Only once.
        assert!(!folders.journal().has(&folders.vault()) && folders.finish().is_none());
        finished
    };

    // Before the item moved.
    let folders = new();
    let plan = folders.plan("guide/note.md", "memo.md");
    folders.journal().begin(&folders.vault(), &plan).unwrap();
    assert!(finish(&folders).is_none());
    assert_eq!(folders.read("a.md"), "[[note]]");
    assert_eq!(folders.draft("c.md").unwrap().1, "[[note]] typed");

    // In the middle of the repairs, after which one file was changed.
    let folders = new();
    let plan = folders.plan("guide/note.md", "memo.md");
    folders.journal().begin(&folders.vault(), &plan).unwrap();
    folders.vault().rename("guide/note.md", "memo.md").unwrap();
    folders.write("a.md", "[[memo]]");
    folders.write("b.md", "[[note]] changed");

    let journal = folders.journal();
    let now = journal.path(&folders.vault(), "guide/note.md").unwrap();
    assert_eq!(now, "memo.md");
    let (finished, not_repaired) = finish(&folders).unwrap();

    assert_eq!(finished.path("guide/note.md"), "memo.md");
    let named: Vec<_> = not_repaired.iter().map(|it| &*it.document).collect();
    assert_eq!(named, ["b.md"]);
    assert_eq!(folders.read("a.md"), "[[memo]]");
    assert_eq!(folders.read("b.md"), "[[note]] changed");
    assert_eq!(folders.read("c.md"), "[[memo]]");
    assert_eq!(folders.read("memo.md"), "[a](a.md)");
    assert_eq!(folders.draft("guide/note.md"), None);
    for (path, text) in [("memo.md", "[a](a.md) typed"), ("c.md", "[[memo]] typed")] {
        let document = folders.open(path);
        assert_eq!(document.text(), text);
        assert_eq!(document.find_conflict().unwrap(), None);
    }
}

fn a_folder_moves_with_its_documents_and_drafts(open: Open) {
    let folders = Folders::on(
        open,
        &[
            ("a.md", "[c](guide/deep/c.md)"),
            ("guide/deep/c.md", "[a](../../a.md)"),
            ("Manual/x.md", ""),
        ],
    );
    folders.keep_draft("guide/deep/c.md", "[a](../../a.md)", "typed");
    folders.keep_draft("guide/deleted.md", "", "all that is left");

    // In a folder that is there, also where the disk tells upper from lower case.
    let mut plan = folders.plan("guide", "manual/guide");
    assert_eq!(plan.to(), "Manual/guide");
    assert!(folders.carry_out(&mut plan).unwrap().is_empty());

    assert_eq!(folders.read("a.md"), "[c](Manual/guide/deep/c.md)");
    assert_eq!(folders.read("Manual/guide/deep/c.md"), "[a](../../../a.md)");
    assert_eq!(folders.draft("Manual/guide/deep/c.md").unwrap().1, "typed");
    assert_eq!(
        folders.draft("Manual/guide/deleted.md").unwrap().1,
        "all that is left"
    );
}
