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
    /// Its text as last read or saved. Locked throughout a save, so that the next one waits.
    base: Mutex<String>,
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
            base: Mutex::new(base),
        }
    }

    /// The Document as its file has it now, without the Draft. `None` as for `open`.
    pub fn read_again(&self) -> io::Result<Option<Self>> {
        let (vault, drafts) = (self.vault.clone(), self.drafts.clone());
        let text = vault.read(&self.path)?;
        Ok(text.map(|text| Self::new(vault, self.path.clone(), drafts, text.clone(), text)))
    }

    /// Removes the Draft from this computer.
    pub fn discard_draft(&self) -> io::Result<()> {
        self.drafts.discard(&self.vault.id(), &self.path)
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
        Edits::between(&lock(&self.base), &self.text()).moved(offset)
    }

    /// Whether there are changes that are not saved. Waits for a save that is under way.
    pub fn has_draft(&self) -> bool {
        *lock(&self.base) != *lock(&self.text)
    }

    /// Whether the file holds something else than the text as last read or saved. Waits for a save
    /// that is under way.
    pub fn is_changed_outside(&self) -> bool {
        self.is_other_than(&lock(&self.base))
    }

    fn is_other_than(&self, base: &str) -> bool {
        !matches!(self.vault.read(&self.path), Ok(Some(text)) if text == base)
    }

    /// Whether the Draft, if there is one, is in a Conflict. Then keeps it on this computer, as a
    /// save would. Never writes to the file.
    pub fn find_conflict(&self) -> Result<(), Unsaved> {
        let mut base = lock(&self.base);
        let text = self.text();
        if *base == text || !self.is_other_than(&base) {
            return Ok(());
        }
        self.not_saved(&mut base, text, SaveError::Changed)
    }

    /// Saves the Draft, if there is one. When that fails, keeps it on this computer.
    pub fn save(&self) -> Result<(), Unsaved> {
        self.save_over(&mut lock(&self.base))
    }

    /// Settles a Conflict with the Draft: saves it in place of `theirs`, which the user has seen.
    /// Anything newer is a Conflict again.
    pub fn keep_mine(&self, theirs: &Theirs) -> Result<(), Unsaved> {
        let mut base = lock(&self.base);
        match theirs {
            Theirs::Text(theirs) => base.clone_from(theirs),
            Theirs::Deleted => {
                let text = self.text();
                return match self.vault.restore(&self.path, &text) {
                    Ok(()) => {
                        self.saved(&mut base, text);
                        Ok(())
                    }
                    Err(error) => self.not_saved(&mut base, text, error),
                };
            }
            // There is no telling whether it is still the same.
            Theirs::NoText => {}
        }
        self.save_over(&mut base)
    }

    /// Saves the text, but only over `base`.
    fn save_over(&self, base: &mut String) -> Result<(), Unsaved> {
        // Only now, so that of several saves the last one has the last text.
        let text = self.text();
        if *base != text
            && let Err(error) = self.vault.save(&self.path, base, &text)
        {
            return self.not_saved(base, text, error);
        }
        self.saved(base, text);
        Ok(())
    }

    fn saved(&self, base: &mut String, text: String) {
        *base = text;
        if let Err(error) = self.discard_draft() {
            // Harmless as long as the file stays the same: `open` tries again.
            eprintln!("{}: {error}", self.path);
        }
    }

    /// Keeps the `text` on this computer, unless the file turns out to hold it.
    fn not_saved(&self, base: &mut String, text: String, error: SaveError) -> Result<(), Unsaved> {
        let why = match error {
            SaveError::Failed(error) => Why::Failed(error),
            SaveError::Changed => match self.vault.read(&self.path) {
                Ok(Some(theirs)) if theirs == text => {
                    self.saved(base, text);
                    return Ok(());
                }
                Ok(Some(theirs)) => Why::Conflict(Theirs::Text(theirs)),
                Ok(None) => Why::Conflict(Theirs::NoText),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    Why::Conflict(Theirs::Deleted)
                }
                Err(error) => Why::Failed(error),
            },
        };
        let kept = self.drafts.keep(&Draft {
            vault: self.vault.id(),
            document: self.path.clone(),
            base: base.clone(),
            text,
        });
        Err(Unsaved {
            why,
            not_kept: kept.err(),
        })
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
fn lock(text: &Mutex<String>) -> MutexGuard<'_, String> {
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
