//! An open Document and the saving of its Draft. Independent of GPUI.

use std::io;
use std::iter;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::compare::Edits;
use crate::draft::{Draft, Drafts};
use crate::vault::{SaveError, Vault};

/// A Document that the user has open. It can be saved from any thread.
#[derive(Debug)]
pub struct Document {
    vault: Vault,
    path: String,
    drafts: Drafts,
    /// The line break of new lines.
    line_break: &'static str,
    text: Mutex<String>,
    /// Locked throughout a save and while the Draft is kept, so that the next one waits.
    base: Mutex<Base>,
}

/// What the Draft was made from.
#[derive(Debug)]
struct Base {
    /// The text of the Document as last read or saved.
    text: String,
    /// Whether the user keeps the Draft although the file was deleted since. The next save creates
    /// it anew.
    deleted: bool,
}

impl Base {
    fn new(text: String) -> Self {
        Self {
            text,
            deleted: false,
        }
    }
}

/// A Draft that was not saved.
#[derive(Debug)]
pub struct Unsaved {
    pub why: Why,
    /// Why it could not be kept on this computer either. Then it is only in memory.
    pub not_kept: Option<io::Error>,
}

#[derive(Debug)]
pub enum Why {
    Conflict(Theirs),
    Failed(io::Error),
}

/// What a Conflict finds in place of the text that was last read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Theirs {
    Text(String),
    /// Something that the app cannot show, as `Vault::read` says.
    NoText,
    Deleted,
}

impl Document {
    /// Opens the Document at `path` in the `vault`, with its Draft if one is kept. `None` when the
    /// app cannot show it, as `Vault::read` says.
    pub fn open(vault: Vault, path: String, drafts: Drafts) -> io::Result<Option<Self>> {
        let draft = drafts.load(&vault.id(), &path)?;
        let (base, text) = match (vault.read(&path), draft) {
            (Ok(Some(text)), Some(draft)) if text == draft.text => {
                // Saved, but the app stopped before it could remove the Draft.
                drafts.discard(&vault.id(), &path)?;
                (text.clone(), text)
            }
            // Whatever became of the file.
            (_, Some(draft)) => (draft.base, draft.text),
            (read, None) => match read? {
                Some(text) => (text.clone(), text),
                None => return Ok(None),
            },
        };
        Ok(Some(Self::new(vault, path, drafts, base, text)))
    }

    fn new(vault: Vault, path: String, drafts: Drafts, base: String, text: String) -> Self {
        Self {
            vault,
            path,
            drafts,
            line_break: line_break(&base),
            text: Mutex::new(text),
            base: Mutex::new(Base::new(base)),
        }
    }

    /// The Document as its file has it now, without the Draft. `None` as for `open`.
    pub fn read_again(&self) -> io::Result<Option<Self>> {
        let (vault, drafts) = (self.vault.clone(), self.drafts.clone());
        let text = vault.read(&self.path)?;
        Ok(text.map(|text| Self::new(vault, self.path.clone(), drafts, text.clone(), text)))
    }

    /// Goes back to the text as last read or saved, and removes the Draft from this computer.
    pub fn discard_draft(&self) -> io::Result<()> {
        let base = lock(&self.base);
        self.remove_draft()?;
        // Else a `keep` that waits would bring it back.
        lock(&self.text).clone_from(&base.text);
        Ok(())
    }

    fn remove_draft(&self) -> io::Result<()> {
        self.drafts.discard(&self.vault.id(), &self.path)
    }

    /// Keeps the Draft on this computer, and returns whether there is one. Never writes to the
    /// file.
    pub fn keep(&self) -> io::Result<bool> {
        let base = lock(&self.base);
        let text = self.text();
        let draft = base.text != text;
        if draft {
            self.keep_draft(&base, text)?;
        } else {
            self.remove_draft()?;
        }
        Ok(draft)
    }

    fn keep_draft(&self, base: &Base, text: String) -> io::Result<()> {
        self.drafts.keep(&Draft {
            vault: self.vault.id(),
            document: self.path.clone(),
            base: base.text.clone(),
            text,
        })
    }

    /// The path in its Vault.
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn vault(&self) -> &Vault {
        &self.vault
    }

    /// The text, with the line breaks of the file.
    pub fn text(&self) -> String {
        lock(&self.text).clone()
    }

    /// The text for the editor, which knows only `\n` as a line break.
    pub fn source(&self) -> String {
        plain(&lock(&self.text))
    }

    /// Takes the text from the editor. Lines that were not edited keep their line breaks.
    pub fn set_source(&self, source: &str) {
        let mut text = lock(&self.text);
        if plain(&text) != source {
            *text = with_line_breaks_of(&text, source, self.line_break);
        }
    }

    /// Where the `offset` of `text` is in `source`.
    pub fn to_source(&self, offset: usize) -> usize {
        let text = lock(&self.text);
        let breaks = text.match_indices("\r\n");
        offset - breaks.take_while(|(at, _)| *at < offset).count()
    }

    /// Where the `offset` of `source` is in `text`.
    pub fn from_source(&self, offset: usize) -> usize {
        let text = lock(&self.text);
        let breaks = text.match_indices("\r\n").enumerate();
        offset + breaks.take_while(|(ix, (at, _))| at - ix < offset).count()
    }

    /// Where the `offset` of the file, as last read or saved, is in `text`. Waits for a save that is
    /// under way.
    pub fn from_file(&self, offset: usize) -> usize {
        Edits::between(&lock(&self.base).text, &self.text()).moved(offset)
    }

    /// Whether there are changes that are not saved. Waits for a save that is under way.
    pub fn has_draft(&self) -> bool {
        lock(&self.base).text != *lock(&self.text)
    }

    /// Whether the file holds something else than the text as last read or saved. Waits for a save
    /// that is under way.
    pub fn is_changed_outside(&self) -> bool {
        self.is_other_than(&lock(&self.base))
    }

    fn is_other_than(&self, base: &Base) -> bool {
        match self.vault.read(&self.path) {
            Ok(Some(text)) => base.deleted || text != base.text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => !base.deleted,
            _ => true,
        }
    }

    /// What the file holds, when the Draft is in a Conflict. Never writes to the file.
    pub fn find_conflict(&self) -> io::Result<Option<Theirs>> {
        let mut base = lock(&self.base);
        let text = self.text();
        if base.text == text || !self.is_other_than(&base) {
            return Ok(None);
        }
        self.theirs(&mut base, text)
    }

    /// Saves the Draft, if there is one. When that fails, keeps it on this computer.
    pub fn save(&self) -> Result<(), Unsaved> {
        self.save_over(&mut lock(&self.base))
    }

    /// Settles a Conflict with the Draft: the next save puts it in place of `theirs`, which the user
    /// has seen. Anything newer is a Conflict again.
    pub fn keep_mine(&self, theirs: &Theirs) {
        let mut base = lock(&self.base);
        match theirs {
            Theirs::Text(theirs) => *base = Base::new(theirs.clone()),
            Theirs::Deleted => base.deleted = true,
            // There is no telling whether it is still the same.
            Theirs::NoText => {}
        }
    }

    /// Saves the text, but only over `base`.
    fn save_over(&self, base: &mut Base) -> Result<(), Unsaved> {
        // Only now, so that of several saves the last one has the last text.
        let text = self.text();
        let saved = if base.deleted {
            self.vault.restore(&self.path, &text)
        } else if base.text != text {
            self.vault.save(&self.path, &base.text, &text)
        } else {
            Ok(())
        };
        let why = match saved {
            Ok(()) => {
                self.saved(base, text);
                return Ok(());
            }
            Err(SaveError::Failed(error)) => Why::Failed(error),
            Err(SaveError::Changed) => match self.theirs(base, text.clone()) {
                Ok(Some(theirs)) => Why::Conflict(theirs),
                Ok(None) => return Ok(()),
                Err(error) => Why::Failed(error),
            },
        };
        Err(Unsaved {
            why,
            not_kept: self.keep_draft(base, text).err(),
        })
    }

    fn saved(&self, base: &mut Base, text: String) {
        *base = Base::new(text);
        if let Err(error) = self.remove_draft() {
            // Harmless as long as the file stays the same: `open` tries again.
            eprintln!("{}: {error}", self.path);
        }
    }

    /// What the file holds in place of `base`. `None` when that turns out to be the `text`, which
    /// then counts as saved.
    fn theirs(&self, base: &mut Base, text: String) -> io::Result<Option<Theirs>> {
        match self.vault.read(&self.path) {
            Ok(Some(theirs)) if theirs == text => {
                self.saved(base, text);
                Ok(None)
            }
            Ok(Some(theirs)) => Ok(Some(Theirs::Text(theirs))),
            Ok(None) => Ok(Some(Theirs::NoText)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Some(Theirs::Deleted)),
            Err(error) => Err(error),
        }
    }
}

/// Moves the Document or folder at `path` to the trash, then drops the Drafts of what was in it:
/// kept, they would turn up in a new Document of the same name. The user has to agree to that.
pub fn delete(vault: &Vault, path: &str, drafts: &Drafts) -> io::Result<()> {
    let within = drafts.within(&vault.id(), path)?;
    vault.delete(path)?;
    for document in within {
        if let Err(error) = drafts.discard(&vault.id(), &document) {
            eprintln!("{document}: {error}");
        }
    }
    Ok(())
}

/// Also after a panic elsewhere: the text in it is whole, and must not be lost.
fn lock<T>(text: &Mutex<T>) -> MutexGuard<'_, T> {
    text.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The `text` with `\n` as its only line break.
pub(crate) fn plain(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// The more frequent line break of the `text`.
fn line_break(text: &str) -> &'static str {
    let both = text.matches('\n').count();
    let windows = text.matches("\r\n").count();
    if windows * 2 > both { "\r\n" } else { "\n" }
}

/// The `source` with the line breaks of `text` in the lines before and after what differs, and
/// `line_break` in those between.
fn with_line_breaks_of(text: &str, source: &str, line_break: &str) -> String {
    let old: Vec<&str> = text.split_inclusive('\n').collect();
    let new: Vec<&str> = source.split_inclusive('\n').collect();
    let same = |(old, new): &(&&str, &&str)| plain(old) == **new;
    let before = iter::zip(&old, &new).take_while(same).count();
    let after = iter::zip(old[before..].iter().rev(), new[before..].iter().rev())
        .take_while(same)
        .count();
    let mut result = old[..before].concat();
    for line in &new[before..new.len() - after] {
        result += &plain(line).replace('\n', line_break);
    }
    result + &old[old.len() - after..].concat()
}
