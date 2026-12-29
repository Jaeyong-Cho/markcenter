//! An open Document and the saving of its Draft. Independent of GPUI.

use std::io;
use std::iter;
use std::sync::{Mutex, MutexGuard, PoisonError};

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
    pub why: SaveError,
    /// Why it could not be kept on this computer either. Then it is only in memory.
    pub not_kept: Option<io::Error>,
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
        Ok(Some(Self {
            vault,
            path,
            drafts,
            line_break: line_break(&base),
            text: Mutex::new(text),
            base: Mutex::new(base),
        }))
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

    /// Whether there are changes that are not saved. Waits for a save that is under way.
    pub fn has_draft(&self) -> bool {
        *lock(&self.base) != *lock(&self.text)
    }

    /// Saves the Draft, if there is one. When that fails, keeps it on this computer.
    pub fn save(&self) -> Result<(), Unsaved> {
        let mut base = lock(&self.base);
        // Only now, so that of several saves the last one has the last text.
        let text = self.text();
        let vault = self.vault.id();
        if *base != text
            && let Err(why) = self.vault.save(&self.path, &base, &text)
        {
            let kept = self.drafts.keep(&Draft {
                vault,
                document: self.path.clone(),
                base: base.clone(),
                text,
            });
            return Err(Unsaved {
                why,
                not_kept: kept.err(),
            });
        }
        *base = text;
        if let Err(error) = self.drafts.discard(&vault, &self.path) {
            // Harmless as long as the file stays the same: `open` tries again.
            eprintln!("{}: {error}", self.path);
        }
        Ok(())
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
fn plain(text: &str) -> String {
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
