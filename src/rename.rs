//! Moving a Document or folder, with the Links and the Drafts that it concerns. Independent of GPUI.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::mem;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::draft::{Draft, Drafts, Pending, hash};
use crate::language::tr;
use crate::relink::{Move, moved};
use crate::remote::Problem;
use crate::search::comparable;
use crate::vault::{
    CreateError, Entry, SaveError, Vault, is_within, temporary_beside, write_through,
};

/// What it takes to rename or move a Document or folder so that every Link leads where it led.
/// Nothing is changed until it is carried out.
#[derive(Clone, Debug, Serialize, Deserialize)]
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
#[derive(Clone, Debug, Serialize, Deserialize)]
struct File {
    document: String,
    /// Its text when it was planned.
    base: String,
    text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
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
    /// The connection to its Machine was lost. The journal keeps what is left to repair.
    Waiting,
    Failed(io::Error),
}

impl Plan {
    /// Reads every Document of the `vault` for what changes when the item at `from` moves to `to`.
    pub fn new(vault: &Vault, drafts: &Drafts, from: &str, to: &str) -> Result<Self, CreateError> {
        // As they are now, also on another Machine.
        let entries = vault.state()?.entries;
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
    /// has changed, unless it is a `Problem`: then the `journal` finds out once connected. Returns the
    /// Documents that were not repaired.
    pub fn carry_out(
        &mut self,
        vault: &Vault,
        drafts: &Drafts,
        journal: &Journal,
    ) -> Result<Vec<NotRepaired>, CreateError> {
        // One that cannot be read will never be finished.
        if matches!(journal.load(vault), Ok(Some(_))) {
            return Err(CreateError::Failed(io::Error::other(tr(
                "An earlier move is not finished yet. Try again in a moment.",
                "이전에 옮긴 것이 아직 끝나지 않았습니다. 잠시 뒤에 다시 시도하세요.",
            ))));
        }
        journal.begin(vault, self)?;
        match vault.rename(&self.from, &self.to) {
            Ok(to) => self.to = to,
            Err(CreateError::Failed(error)) if Problem::of(&error).is_some() => {
                return Err(CreateError::Failed(error));
            }
            Err(error) => {
                journal.end(vault);
                return Err(error);
            }
        }
        let mut not_repaired = self.repair_drafts(drafts);
        not_repaired.extend(self.repair(vault, journal));
        not_repaired.sort_by(|a, b| a.document.cmp(&b.document));
        Ok(not_repaired)
    }

    /// Repairs and moves the Drafts, once the item is moved. This never waits for another Machine, and
    /// from then on the user can go on with them.
    fn repair_drafts(&mut self, drafts: &Drafts) -> Vec<NotRepaired> {
        let mut not_repaired = Vec::new();
        for draft in mem::take(&mut self.drafts) {
            let mut pending = draft.pending;
            // The app is about to save that. It is no Conflict, whether it arrives or not.
            let same =
                |file: &&File| file.document == draft.old.document && file.base == draft.old.base;
            if let Some(file) = self.files.iter().find(same) {
                pending.sent.push(file.text.clone());
            }
            let document = self.path(&draft.old.document);
            let new = Draft {
                document: document.clone(),
                text: draft.text,
                pending,
                ..draft.old.clone()
            };
            let why = match replace(drafts, &draft.old, new) {
                Ok(true) => continue,
                Ok(false) => Why::Changed,
                Err(error) => Why::Failed(error),
            };
            not_repaired.push(NotRepaired { document, why });
        }
        not_repaired
    }

    /// Repairs the files that are not repaired yet, once the item and the Drafts are moved. Can take
    /// long. What a lost connection leaves stays in the `journal`.
    pub fn repair(&mut self, vault: &Vault, journal: &Journal) -> Vec<NotRepaired> {
        let mut not_repaired = Vec::new();
        let mut files = mem::take(&mut self.files).into_iter();
        for file in files.by_ref() {
            let document = self.path(&file.document);
            let why = match vault.save(&document, &file.base, &file.text) {
                Ok(()) => continue,
                Err(SaveError::Changed) => match vault.read(&document) {
                    // Before the app stopped, or by a save without an answer.
                    Ok(Some(text)) if text == file.text => continue,
                    _ => Why::Changed,
                },
                Err(SaveError::Failed(error)) if Problem::of(&error).is_some() => {
                    self.files.push(file);
                    break;
                }
                Err(SaveError::Failed(error)) => Why::Failed(error),
            };
            not_repaired.push(NotRepaired { document, why });
        }
        self.files.extend(files);
        if self.files.is_empty() {
            journal.end(vault);
        } else if let Err(error) = journal.begin(vault, self) {
            // The one from before does no harm: what is repaired stays so.
            eprintln!("The move cannot be noted: {error}");
        }
        let waiting = self.unrepaired().into_iter().map(|document| NotRepaired {
            document,
            why: Why::Waiting,
        });
        not_repaired.extend(waiting);
        not_repaired
    }

    /// The Documents whose files are still to be repaired, by their paths after the move.
    pub fn unrepaired(&self) -> Vec<String> {
        let files = self.files.iter();
        files.map(|file| self.path(&file.document)).collect()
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
/// stops or the connection is lost in the middle.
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

    /// Whether a move in the `vault` is not finished.
    pub fn has(&self, vault: &Vault) -> bool {
        self.file(vault).exists()
    }

    fn load(&self, vault: &Vault) -> io::Result<Option<Plan>> {
        match fs::read(self.file(vault)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            plan => Ok(Some(serde_json::from_slice(&plan?)?)),
        }
    }

    /// Where the `document` is after a move that is not finished, as far as is known without waiting
    /// for another Machine.
    pub fn path(&self, vault: &Vault, document: &str) -> io::Result<String> {
        let plan = self.load(vault)?;
        let entries = vault.entries()?;
        let path = plan.and_then(|mut plan| {
            plan.to = plan.moved_to(&entries)?;
            Some(plan.path(document))
        });
        Ok(path.unwrap_or_else(|| document.into()))
    }

    /// Goes on with a move in the `vault` during which the app stopped or the connection was lost.
    /// Returns that move, whose files are still to `repair`, and the Documents whose Drafts were not
    /// repaired. `None` when there is none, or it never began.
    pub fn resume(
        &self,
        vault: &Vault,
        drafts: &Drafts,
    ) -> io::Result<Option<(Plan, Vec<NotRepaired>)>> {
        let Some(mut plan) = self.load(vault)? else {
            return Ok(None);
        };
        let Some(to) = plan.moved_to(&vault.state()?.entries) else {
            self.end(vault);
            return Ok(None);
        };
        plan.to = to;
        let not_repaired = plan.repair_drafts(drafts);
        // The user may change the Drafts from now on.
        self.begin(vault, &plan)?;
        Ok(Some((plan, not_repaired)))
    }
}
