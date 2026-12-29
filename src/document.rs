//! An open Document and the saving of its Draft. Independent of GPUI.

use std::io;
use std::iter;
use std::sync::Mutex;

use crate::compare::Edits;
use crate::draft::{Draft, Drafts, Pending};
use crate::remote::Problem;
use crate::vault::{SaveError, Vault, lock};

/// A Document that the user has open. It can be saved from any thread.
#[derive(Debug)]
pub struct Document {
    vault: Vault,
    path: String,
    drafts: Drafts,
    /// The line break of new lines.
    line_break: &'static str,
    /// Locked throughout a save, which can take long on another Machine, so that the next one waits.
    turn: Mutex<()>,
    /// Never locked for long, also while the Draft is kept.
    base: Mutex<Base>,
    /// Locked after the `base` when it takes both.
    text: Mutex<String>,
}

/// What the Draft was made from.
#[derive(Clone, Debug, Default)]
struct Base {
    /// The text of the Document as last read or saved.
    text: String,
    /// Whether the user keeps the Draft although the file was deleted since. The next save creates
    /// it anew.
    deleted: bool,
    /// The save that the user asked for and that is not done.
    asked: Option<Asked>,
    /// What the file may hold because of saves that are under way, or whose connection was lost.
    sent: Vec<String>,
    /// How many saves the user asked for.
    count: usize,
}

#[derive(Clone, Debug)]
struct Asked {
    /// The text of that moment.
    text: String,
    /// The `count` then.
    id: usize,
}

impl Base {
    fn new(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }

    /// The file turned out to hold the `text`, by a save of the app or as if by one.
    fn settle(&mut self, text: String) {
        self.text = text;
        self.deleted = false;
        self.sent.clear();
    }

    /// Whether the `text` is not in the file, or the user asked to save another one.
    fn is_draft(&self, text: &str) -> bool {
        self.text != text || self.asked.is_some()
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
    /// The other Machine cannot be reached. `save_asked` has to be called again once it can.
    Waiting,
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
        vault.follow(&path);
        let draft = drafts.load(&vault.id(), &path)?;
        let (base, text) = match (vault.read(&path), draft) {
            (Ok(Some(text)), Some(draft))
                if text == draft.text
                    && draft.pending.asked.as_ref().is_none_or(|it| *it == text) =>
            {
                // Saved, but the app stopped before it could remove the Draft.
                drafts.discard(&vault.id(), &path)?;
                (Base::new(text.clone()), text)
            }
            // Whatever became of the file.
            (_, Some(draft)) => {
                let Pending {
                    asked,
                    sent,
                    deleted,
                } = draft.pending;
                let base = Base {
                    text: draft.base,
                    deleted,
                    asked: asked.map(|text| Asked { text, id: 0 }),
                    sent,
                    count: 0,
                };
                (base, draft.text)
            }
            (read, None) => match read? {
                Some(text) => (Base::new(text.clone()), text),
                None => return Ok(None),
            },
        };
        Ok(Some(Self::new(vault, path, drafts, base, text)))
    }

    fn new(vault: Vault, path: String, drafts: Drafts, base: Base, text: String) -> Self {
        Self {
            vault,
            path,
            drafts,
            line_break: line_break(&base.text),
            turn: Mutex::default(),
            base: Mutex::new(base),
            text: Mutex::new(text),
        }
    }

    /// The Document as its file has it now, without the Draft. `None` as for `open`.
    pub fn read_again(&self) -> io::Result<Option<Self>> {
        let (vault, drafts) = (self.vault.clone(), self.drafts.clone());
        let text = vault.read(&self.path)?;
        Ok(text.map(|text| {
            Self::new(
                vault,
                self.path.clone(),
                drafts,
                Base::new(text.clone()),
                text,
            )
        }))
    }

    /// Goes back to the text as last read or saved, and removes the Draft from this computer. Does not
    /// wait for a save that is under way.
    pub fn discard_draft(&self) -> io::Result<()> {
        let mut base = lock(&self.base);
        self.drafts.discard(&self.vault.id(), &self.path)?;
        base.asked = None;
        // Else a `keep` that waits would bring it back.
        lock(&self.text).clone_from(&base.text);
        Ok(())
    }

    /// Keeps the Draft on this computer, and returns whether there is one. Never writes to the
    /// file, nor waits for a save that is under way.
    pub fn keep(&self) -> io::Result<bool> {
        self.keep_with(&lock(&self.base))
    }

    fn keep_with(&self, base: &Base) -> io::Result<bool> {
        let text = self.text();
        if !base.is_draft(&text) {
            self.drafts.discard(&self.vault.id(), &self.path)?;
            return Ok(false);
        }
        // On this computer nothing waits: a save works or fails.
        let asked = base.asked.as_ref().filter(|_| self.vault.is_elsewhere());
        self.drafts.keep(&Draft {
            vault: self.vault.id(),
            document: self.path.clone(),
            base: base.text.clone(),
            text,
            pending: Pending {
                asked: asked.map(|asked| asked.text.clone()),
                sent: base.sent.clone(),
                deleted: base.deleted,
            },
        })?;
        Ok(true)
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

    /// Where the `offset` of the file, as last read or saved, is in `text`.
    pub fn from_file(&self, offset: usize) -> usize {
        Edits::between(&lock(&self.base).text, &self.text()).moved(offset)
    }

    /// Whether there are changes that are not saved.
    pub fn has_draft(&self) -> bool {
        lock(&self.base).is_draft(&lock(&self.text))
    }

    /// Whether a save waits for a connection, and then whether it is of the text as it is now.
    pub fn waiting(&self) -> Option<bool> {
        let base = lock(&self.base);
        let asked = base.asked.as_ref()?;
        Some(asked.text == *lock(&self.text))
    }

    /// Whether the file holds something else than the text as last read or saved. Waits for a save
    /// that is under way.
    pub fn is_changed_outside(&self) -> bool {
        let _turn = lock(&self.turn);
        let theirs = self.read_theirs();
        let base = lock(&self.base);
        match theirs {
            Ok(Theirs::Text(text)) => base.deleted || text != base.text,
            Ok(Theirs::Deleted) => !base.deleted,
            _ => true,
        }
    }

    /// What the file holds, when the Draft is in a Conflict. Never writes to the file. Waits for a
    /// save that is under way.
    pub fn find_conflict(&self) -> io::Result<Option<Theirs>> {
        let _turn = lock(&self.turn);
        if !self.has_draft() {
            return Ok(None);
        }
        let theirs = self.read_theirs()?;
        let mut base = lock(&self.base);
        let theirs = match theirs {
            Theirs::Deleted if base.deleted => return Ok(None),
            Theirs::Text(theirs) => theirs,
            theirs => return Ok(Some(theirs)),
        };
        if theirs == base.text && !base.deleted {
            return Ok(None);
        }
        let is_mine = theirs == *lock(&self.text);
        let is_asked = base.asked.as_ref().is_some_and(|it| it.text == theirs);
        if !is_mine && !is_asked && !base.sent.contains(&theirs) {
            return Ok(Some(Theirs::Text(theirs)));
        }
        base.settle(theirs);
        if is_mine || is_asked {
            base.asked = None;
        }
        self.keep_saved(&base);
        Ok(None)
    }

    /// What the file holds.
    fn read_theirs(&self) -> io::Result<Theirs> {
        match self.vault.read(&self.path) {
            Ok(Some(theirs)) => Ok(Theirs::Text(theirs)),
            // A save of the app can make it too long.
            Ok(None) => {
                let base = lock(&self.base).clone();
                let mut own = iter::once(base.text).chain(base.sent);
                let own = own.find(|text| self.vault.holds(&self.path, text));
                Ok(own.map_or(Theirs::NoText, Theirs::Text))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Theirs::Deleted),
            Err(error) => Err(error),
        }
    }

    /// Settles a Conflict with the Draft: the next save puts it in place of `theirs`, which the user
    /// has seen. Anything newer is a Conflict again. Waits for a save that is under way.
    pub fn keep_mine(&self, theirs: &Theirs) {
        let _turn = lock(&self.turn);
        let mut base = lock(&self.base);
        // The user has yet to ask for that save.
        base.asked = None;
        match theirs {
            Theirs::Text(theirs) => base.settle(theirs.clone()),
            Theirs::Deleted => base.deleted = true,
            // There is no telling whether it is still the same.
            Theirs::NoText => {}
        }
    }

    /// Saves the Draft, if there is one. When that fails, keeps it on this computer.
    pub fn save(&self) -> Result<(), Unsaved> {
        self.ask_to_save();
        self.save_asked()
    }

    /// Has the next `save_asked` save the text as it is now. Until then the save waits, and `keep` has
    /// it outlast the app.
    pub fn ask_to_save(&self) {
        let mut base = lock(&self.base);
        let text = self.text();
        base.count += 1;
        // What was sent before may be there instead.
        let there = text == base.text && !base.deleted && base.sent.is_empty();
        base.asked = (!there).then_some(Asked {
            text,
            id: base.count,
        });
    }

    /// Does the save that was last asked for, if it is not done. The user may have changed the text
    /// since: that stays a Draft.
    pub fn save_asked(&self) -> Result<(), Unsaved> {
        let _turn = lock(&self.turn);
        let Some(Asked { text, id }) = lock(&self.base).asked.clone() else {
            return Ok(());
        };
        loop {
            let base = self.before_save(&text);
            let saved = if base.deleted {
                self.vault.restore(&self.path, &text)
            } else {
                self.vault.save(&self.path, &base.text, &text)
            };
            let failed = match saved {
                Ok(()) => {
                    self.saved(id, &base.text, text);
                    return Ok(());
                }
                Err(SaveError::Failed(error)) => Err(error),
                Err(SaveError::Changed) => self.read_theirs(),
            };
            let why = match failed {
                Ok(Theirs::Text(theirs)) if theirs == text => {
                    self.saved(id, &base.text, text);
                    return Ok(());
                }
                Ok(Theirs::Text(theirs)) if base.sent.contains(&theirs) => {
                    // An earlier save arrived although nobody said so.
                    lock(&self.base).settle(theirs);
                    continue;
                }
                Ok(theirs) => Why::Conflict(theirs),
                Err(error) if Problem::of(&error).is_some() => Why::Waiting,
                Err(error) => Why::Failed(error),
            };
            let mut base = lock(&self.base);
            if !matches!(why, Why::Waiting) {
                // It is up to the user now.
                base.asked.take_if(|asked| asked.id == id);
            }
            return Err(Unsaved {
                why,
                not_kept: self.keep_with(&base).err(),
            });
        }
    }

    /// Notes that the `text` may soon be in the file, also for after a restart. Returns the base.
    fn before_save(&self, text: &str) -> Base {
        let mut base = lock(&self.base);
        if !base.sent.iter().any(|sent| sent == text) {
            base.sent.push(text.into());
            if self.vault.is_elsewhere()
                && let Err(error) = self.keep_with(&base)
            {
                // It is still in memory.
                eprintln!("{}: {error}", self.path);
            }
        }
        base.clone()
    }

    /// The `text` of the save `id` is in the file, in place of `before`.
    fn saved(&self, id: usize, before: &str, text: String) {
        let mut base = lock(&self.base);
        if base.asked.take_if(|asked| asked.id == id).is_none() && base.asked.is_none() {
            // Discarded meanwhile: there is nothing to go back to but this.
            let mut now = lock(&self.text);
            if *now == before {
                now.clone_from(&text);
            }
        }
        base.settle(text);
        self.keep_saved(&base);
    }

    /// Keeps what was changed since the save, or else removes the Draft.
    fn keep_saved(&self, base: &Base) {
        if let Err(error) = self.keep_with(base) {
            // Harmless as long as the file stays the same: `open` tries again.
            eprintln!("{}: {error}", self.path);
        }
    }
}

/// Deletes the Document or folder at `path` as `Vault::delete` does, then drops the Drafts of what was
/// in it: kept, they would turn up in a new Document of the same name. The user has to agree to that.
/// Of what was deleted outside the app, it only drops the Drafts.
pub fn delete(vault: &Vault, path: &str, drafts: &Drafts) -> io::Result<()> {
    let within = drafts.within(&vault.id(), path)?;
    match vault.delete(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound && !within.is_empty() => {}
        deleted => deleted?,
    }
    for document in within {
        if let Err(error) = drafts.discard(&vault.id(), &document) {
            eprintln!("{document}: {error}");
        }
    }
    Ok(())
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
