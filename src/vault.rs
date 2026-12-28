//! A Vault: a folder of Documents. Independent of GPUI.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ignore::{DirEntry, WalkBuilder};

/// The longest Document the app shows. A longer one is slow to lay out.
const MAX_BYTES: u64 = 1024 * 1024;

/// A folder that the user has registered, with the Documents below it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vault {
    folder: PathBuf,
}

/// A Document, or a folder that may hold some.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Relative to the Vault, with `/` between its parts on every system.
    pub path: String,
    pub folder: bool,
}

impl Vault {
    /// The Vault in a folder of this computer.
    pub fn local(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
        }
    }

    /// Every folder and Document that is neither hidden nor ignored by git, each folder followed by what it holds: its folders, then its
    /// Documents, by name.
    pub fn entries(&self) -> io::Result<Vec<Entry>> {
        // The walk reports a folder that it cannot read and goes on, also when that is the Vault.
        fs::read_dir(&self.folder)?;
        let mut entries: Vec<Entry> = WalkBuilder::new(&self.folder)
            // For other programs than git.
            .ignore(false)
            .build()
            .filter_map(|found| self.entry(&found.ok()?))
            .collect();
        entries.sort_by_cached_key(Entry::place);
        Ok(entries)
    }

    /// The paths of the Documents among the `entries`.
    pub fn documents(&self) -> io::Result<Vec<String>> {
        let entries = self.entries()?.into_iter();
        Ok(entries
            .filter(|entry| !entry.folder)
            .map(|entry| entry.path)
            .collect())
    }

    /// The text of the Document at a path that `entries` gives. `None` when the app cannot show it:
    /// it is no UTF-8 or too long.
    pub fn read(&self, document: &str) -> io::Result<Option<String>> {
        let file = self.folder.join(document);
        if fs::metadata(&file)?.len() > MAX_BYTES {
            return Ok(None);
        }
        Ok(String::from_utf8(fs::read(file)?).ok())
    }

    /// `None` for what a Vault does not show, the Vault's own folder included.
    fn entry(&self, found: &DirEntry) -> Option<Entry> {
        // That of a symlink itself, so that one to a folder is none.
        let folder = found.file_type()?.is_dir();
        let found = found.path();
        if !folder && !(is_document(found) && found.is_file()) {
            return None;
        }
        let parts: Option<Vec<&str>> = found
            .strip_prefix(&self.folder)
            .ok()?
            .iter()
            .map(|part| part.to_str())
            .collect();
        let path = parts?.join("/");
        (!path.is_empty()).then_some(Entry { path, folder })
    }
}

impl Entry {
    /// What to sort by: for each part of the path whether it is the Document, then its name.
    fn place(&self) -> Vec<(bool, String, String)> {
        let last = self.path.matches('/').count();
        self.path
            .split('/')
            .enumerate()
            .map(|(ix, name)| (ix == last && !self.folder, name.to_lowercase(), name.into()))
            .collect()
    }
}

/// Whether the name of `file` is one of a Document.
pub fn is_document(file: &Path) -> bool {
    file.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown")
    })
}
