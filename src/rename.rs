//! Moving a Document or folder, with the Links and the Drafts that it concerns. Independent of GPUI.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::draft::{Draft, Drafts, Pending, hash};
use crate::relink::{Move, moved};
use crate::search::comparable;
use crate::vault::{
    CreateError, Entry, SaveError, Vault, is_within, temporary_beside, write_through,
};

/// What it takes to rename or move a Document or folder so that every Link leads where it led.
/// Nothing is changed until it is carried out.
#[derive(Debug, Serialize, Deserialize)]
pub struct Plan {
    from: String,
    to: String,
    /// The Documents in which Links change, and how many. Their paths are those before the move.
    pub links: Vec<(String, usize)>,
    /// The Documents whose Links could not be read or repaired. They stay as they are.
    pub unchecked: Vec<String>,
    files: Vec<File>,
    drafts: Vec<Redraft>,
}

/// The file of a Document, by its path before the move.
#[derive(Debug, Serialize, Deserialize)]
struct File {
    document: String,
    /// Its text when it was planned.
    base: String,
    text: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Redraft {
    /// As it was kept when it was planned.
    old: Draft,
    text: String,
    pending: Pending,
}

/// A Document that a move left with its old Links.
#[derive(Debug)]
pub struct NotRepaired {
    /// Its path now.
    pub document: String,
    pub why: Why,
}

#[derive(Debug)]
pub enum Why {
    /// It was changed since the move was planned.
    Changed,
    Failed(io::Error),
}

impl Plan {
    /// Reads every Document of the `vault` for what changes when the item at `from` moves to `to`.
    pub fn new(vault: &Vault, drafts: &Drafts, from: &str, to: &str) -> Result<Self, CreateError> {
        let entries = vault.entries()?;
        let to = in_listed_folder(&entries, to);
        vault.check_rename(from, &to)?;
        let id = vault.id();
        let kept = drafts.documents(&id)?;
        // One may be left of a Document that was deleted outside the app.
        if kept
            .iter()
            .any(|draft| is_within(draft, &to) && !is_within(draft, from))
        {
            return Err(CreateError::Exists);
        }
        let documents = entries.into_iter().filter(|entry| !entry.folder);
        let documents: Vec<String> = documents.map(|entry| entry.path).collect();
        let all: BTreeSet<String> = documents.iter().chain(&kept).cloned().collect();
        let step = Move::new(documents, from.into(), to.clone());
        let mut plan = Self {
            from: from.into(),
            to,
            links: Vec::new(),
            unchecked: Vec::new(),
            files: Vec::new(),
            drafts: Vec::new(),
        };
        for document in all {
            plan.add(document, &step, vault, drafts)?;
        }
        Ok(plan)
    }

    fn add(
        &mut self,
        document: String,
        step: &Move,
        vault: &Vault,
        drafts: &Drafts,
    ) -> io::Result<()> {
        let mut unchecked = false;
        let mut links = 0;
        let mut repaired = |text: &str| match step.repair(&document, text) {
            Ok(repaired) => repaired.map(|repaired| {
                links = links.max(repaired.links);
                repaired.text
            }),
            Err(_) => {
                unchecked = true;
                None
            }
        };
        let draft = drafts.load(&vault.id(), &document)?;
        let file = vault.read(&document);
        let mut file_changes = false;
        if let Ok(Some(base)) = &file
            && let Some(text) = repaired(base)
        {
            file_changes = true;
            self.files.push(File {
                document: document.clone(),
                base: base.clone(),
                text,
            });
        }
        let has_draft = draft.is_some();
        if let Some(old) = draft {
            let text = repaired(&old.text);
            let asked = old.pending.asked.as_deref().and_then(&mut repaired);
            if file_changes || text.is_some() || asked.is_some() || is_within(&document, &self.from)
            {
                let text = text.unwrap_or_else(|| old.text.clone());
                let pending = Pending {
                    asked: asked.or_else(|| old.pending.asked.clone()),
                    ..old.pending.clone()
                };
                self.drafts.push(Redraft { old, text, pending });
            }
        }
        unchecked |= match file {
            Ok(Some(_)) => false,
            Err(error) if error.kind() == io::ErrorKind::NotFound => !has_draft,
            _ => true,
        };
        if links > 0 {
            self.links.push((document.clone(), links));
        }
        if unchecked {
            self.unchecked.push(document);
        }
        Ok(())
    }

    /// The path that the item gets.
    pub fn to(&self) -> &str {
        &self.to
    }

    /// Where the item at `path` is after the move.
    pub fn path(&self, path: &str) -> String {
        moved(path, &self.from, &self.to)
    }

    /// Whether the file or the Draft of the `document` changes, or its path.
    pub fn concerns(&self, document: &str) -> bool {
        is_within(document, &self.from)
            || self.files.iter().any(|file| file.document == document)
            || self.drafts.iter().any(|it| it.old.document == document)
    }

    /// Moves the item, then repairs the Links. Every file is whole at any time. On an error nothing
    /// has changed. Returns the Documents that were not repaired.
    pub fn carry_out(
        &mut self,
        vault: &Vault,
        drafts: &Drafts,
        journal: &Journal,
    ) -> Result<Vec<NotRepaired>, CreateError> {
        journal.begin(vault, self)?;
        let renamed = vault.rename(&self.from, &self.to);
        let not_repaired = renamed.map(|to| {
            self.to = to;
            self.repair(vault, drafts)
        });
        journal.end(vault);
        not_repaired
    }

    /// Repairs what is not repaired yet, once the item is moved.
    fn repair(&self, vault: &Vault, drafts: &Drafts) -> Vec<NotRepaired> {
        let mut not_repaired = Vec::new();
        let mut fail = |document: String, why| not_repaired.push(NotRepaired { document, why });
        let mut saved = Vec::new();
        for file in &self.files {
            let document = self.path(&file.document);
            match vault.save(&document, &file.base, &file.text) {
                Ok(()) => saved.push(file),
                Err(SaveError::Changed) => match vault.read(&document) {
                    Ok(Some(text)) if text == file.text => saved.push(file),
                    _ => fail(document, Why::Changed),
                },
                Err(SaveError::Failed(error)) => fail(document, Why::Failed(error)),
            }
        }
        for draft in &self.drafts {
            // Only a file that was repaired is a new base. Else the next save would take the Draft
            // for one of the text that it replaces.
            let base = saved
                .iter()
                .find(|file| file.document == draft.old.document && file.base == draft.old.base);
            let new = Draft {
                document: self.path(&draft.old.document),
                base: base.map_or(&draft.old.base, |file| &file.text).clone(),
                text: draft.text.clone(),
                vault: draft.old.vault.clone(),
                pending: draft.pending.clone(),
            };
            let document = new.document.clone();
            match replace(drafts, &draft.old, new) {
                Ok(true) => {}
                Ok(false) => fail(document, Why::Changed),
                Err(error) => fail(document, Why::Failed(error)),
            }
        }
        not_repaired
    }

    /// The path of the item among the `entries` of the Vault, if it was moved. The disk may write
    /// the name in its own way.
    fn moved_to(&self, entries: &[Entry]) -> Option<String> {
        let find = |is: &dyn Fn(&str) -> bool| entries.iter().find(|entry| is(&entry.path));
        let to = comparable(&self.to);
        let found = find(&|path| path == self.to).or_else(|| {
            let stayed = find(&|path| path == self.from).is_some();
            find(&|path| !stayed && comparable(path) == to)
        })?;
        Some(found.path.clone())
    }
}

/// Keeps the `new` Draft in place of the `old` one, which may have another path. When that is no
/// longer what is kept, it only moves. Returns whether the `new` one is kept.
fn replace(drafts: &Drafts, old: &Draft, new: Draft) -> io::Result<bool> {
    let moves = old.document != new.document;
    let Some(kept) = drafts.load(&old.vault, &old.document)? else {
        // Moved before, or discarded.
        return Ok(true);
    };
    let known = kept == *old;
    if known {
        drafts.keep(&new)?;
    } else if moves {
        drafts.keep(&Draft {
            document: new.document.clone(),
            ..kept.clone()
        })?;
    }
    if moves {
        drafts.discard(&old.vault, &old.document)?;
    }
    Ok(known || !moves && kept == new)
}

/// `path` with its folders as the Vault lists them, which may differ in case.
fn in_listed_folder(entries: &[Entry], path: &str) -> String {
    let mut folders = path
        .rmatch_indices('/')
        .map(|(slash, _)| path.split_at(slash));
    let listed = folders.find_map(|(folder, rest)| {
        let known = || entries.iter().filter(|entry| entry.folder);
        let wanted = comparable(folder);
        let found = known()
            .find(|entry| entry.path == folder)
            .or_else(|| known().find(|entry| comparable(&entry.path) == wanted))?;
        Some(found.path.clone() + rest)
    });
    listed.unwrap_or_else(|| path.into())
}

/// The moves that are under way, each in a file of its own on this computer. One is left when the app
/// stops in the middle.
#[derive(Clone, Debug)]
pub struct Journal {
    folder: PathBuf,
}

impl Journal {
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
        }
    }

    fn file(&self, vault: &Vault) -> PathBuf {
        self.folder.join(format!("{}.json", hash(&[&vault.id()])))
    }

    /// Notes that the `plan` is being carried out in the `vault`.
    pub fn begin(&self, vault: &Vault, plan: &Plan) -> io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        let file = self.file(vault);
        let new = temporary_beside(&file);
        let kept = write_through(&new, &serde_json::to_string(plan)?)
            .and_then(|()| fs::rename(&new, &file));
        if kept.is_err() {
            // It may not even be there.
            let _ = fs::remove_file(&new);
        }
        kept
    }

    fn end(&self, vault: &Vault) {
        let file = self.file(vault);
        if let Err(error) = fs::remove_file(&file) {
            // To finish it again only repairs what is again as it was.
            eprintln!("{}: {error}", file.display());
        }
    }

    /// Repairs what is left of a move in the `vault` during which the app stopped. Returns that move,
    /// and the Documents that were not repaired. `None` when there is none, or it never began.
    pub fn finish(
        &self,
        vault: &Vault,
        drafts: &Drafts,
    ) -> io::Result<Option<(Plan, Vec<NotRepaired>)>> {
        let plan = match fs::read(self.file(vault)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            plan => plan?,
        };
        let mut plan: Plan = serde_json::from_slice(&plan)?;
        let finished = plan.moved_to(&vault.entries()?).map(|to| {
            plan.to = to;
            let not_repaired = plan.repair(vault, drafts);
            (plan, not_repaired)
        });
        self.end(vault);
        Ok(finished)
    }
}
