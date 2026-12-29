//! A Vault: a folder of Documents. Independent of GPUI.

use std::collections::BTreeMap;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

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

/// Why a Document was not saved.
#[derive(Debug)]
pub enum SaveError {
    /// It was changed or deleted outside the app since it was last read.
    Changed,
    Failed(io::Error),
}

impl From<io::Error> for SaveError {
    fn from(error: io::Error) -> Self {
        Self::Failed(error)
    }
}

impl Vault {
    /// The Vault in a folder of this computer.
    pub fn local(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
        }
    }

    /// What tells it from every other Vault, also after a restart of the app.
    pub fn id(&self) -> String {
        self.folder.display().to_string()
    }

    /// Every folder and Document that is neither hidden nor ignored by git, each folder followed by what it holds: its folders, then its
    /// Documents, by name.
    pub fn entries(&self) -> io::Result<Vec<Entry>> {
        // The walk reports a folder that it cannot read and goes on, also when that is the Vault.
        fs::read_dir(&self.folder)?;
        let mut entries: Vec<Entry> = self
            .walk()
            .build()
            .filter_map(|found| self.entry(&found.ok()?))
            .collect();
        entries.sort_by_cached_key(Entry::place);
        Ok(entries)
    }

    /// The `entries`, and what tells whether a file changed, for every file that is neither hidden
    /// nor ignored by git.
    pub(crate) fn state(&self) -> io::Result<State> {
        fs::read_dir(&self.folder)?;
        let mut state = State::default();
        for found in self.walk().build().flatten() {
            state.entries.extend(self.entry(&found));
            // Of what a symlink leads to. It may be gone by now.
            if let Ok(file) = fs::metadata(found.path())
                && file.is_file()
                && let Some(path) = self.relative(found.path())
            {
                state.files.insert(path, Stamp::of(&file));
            }
        }
        state.entries.sort_by_cached_key(Entry::place);
        Ok(state)
    }

    pub(crate) fn folder(&self) -> &Path {
        &self.folder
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

    /// Saves `text` as the Document, but only while that still holds `base`, its text as last read.
    /// The file is replaced at once, so that it is never half written.
    pub fn save(&self, document: &str, base: &str, text: &str) -> Result<(), SaveError> {
        // Where a symlink leads to, so that it stays one.
        let file = match self.folder.join(document).canonicalize() {
            Err(error) if error.kind() == io::ErrorKind::NotFound && self.folder.is_dir() => {
                return Err(SaveError::Changed);
            }
            found => found?,
        };
        // To replace a file takes no right to write to it.
        OpenOptions::new().write(true).open(&file)?;
        let new = temporary_beside(&file);
        // A copy, for the permissions and all else that the system keeps about the file.
        let saved = fs::copy(&file, &new)
            .and_then(|_| write_through(&new, text))
            .map_err(SaveError::Failed)
            .and_then(|()| {
                // Last, to leave other programs the least time to change it in between.
                if fs::read(&file)? != base.as_bytes() {
                    return Err(SaveError::Changed);
                }
                Ok(fs::rename(&new, &file)?)
            });
        if saved.is_err() {
            // It may not even be there.
            let _ = fs::remove_file(&new);
        }
        saved
    }

    /// Writes `text` as a Document that was deleted outside the app, with the folders it was in.
    /// `Changed` when there is one again.
    pub fn restore(&self, document: &str, text: &str) -> Result<(), SaveError> {
        // Else it would create the folder of a Vault that is gone.
        fs::read_dir(&self.folder)?;
        let file = self.folder.join(document);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut new = File::create_new(&file).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => SaveError::Changed,
            _ => SaveError::Failed(error),
        })?;
        let written = new.write_all(text.as_bytes()).and_then(|()| new.sync_all());
        if written.is_err() {
            // Else half of it would look like a change by another program.
            let _ = fs::remove_file(&file);
        }
        Ok(written?)
    }

    /// `None` for what a Vault does not show, the Vault's own folder included.
    fn entry(&self, found: &DirEntry) -> Option<Entry> {
        // That of a symlink itself, so that one to a folder is none.
        let folder = found.file_type()?.is_dir();
        let found = found.path();
        if !folder && !(is_document(found) && found.is_file()) {
            return None;
        }
        let path = self.relative(found)?;
        (!path.is_empty()).then_some(Entry { path, folder })
    }

    /// The path of `found` as `Entry::path` is.
    fn relative(&self, found: &Path) -> Option<String> {
        let parts = found.strip_prefix(&self.folder).ok()?.iter();
        let parts: Option<Vec<&str>> = parts.map(|part| part.to_str()).collect();
        Some(parts?.join("/"))
    }

    fn walk(&self) -> WalkBuilder {
        let mut walk = WalkBuilder::new(&self.folder);
        // For other programs than git.
        walk.ignore(false);
        walk
    }
}

/// A Vault at one moment.
#[derive(Default)]
pub(crate) struct State {
    pub entries: Vec<Entry>,
    /// By their paths, which are as `Entry::path` is.
    pub files: BTreeMap<String, Stamp>,
}

/// Differs once a file was written or replaced.
#[derive(PartialEq, Eq)]
pub(crate) struct Stamp {
    length: u64,
    modified: Option<SystemTime>,
    /// That of the file itself, for one that is replaced by another as old and as long.
    #[cfg(unix)]
    inode: u64,
}

impl Stamp {
    fn of(file: &Metadata) -> Self {
        Self {
            length: file.len(),
            modified: file.modified().ok(),
            #[cfg(unix)]
            inode: std::os::unix::fs::MetadataExt::ino(file),
        }
    }
}

/// Adds those of the `documents` that are not among the `entries`, with the folders they are in.
pub fn add_documents(entries: &mut Vec<Entry>, documents: Vec<String>) {
    for path in documents {
        let folders = path.match_indices('/').map(|(slash, _)| Entry {
            path: path[..slash].into(),
            folder: true,
        });
        let document = Entry {
            path: path.clone(),
            folder: false,
        };
        for entry in folders.chain([document]) {
            if !entries.contains(&entry) {
                entries.push(entry);
            }
        }
    }
    entries.sort_by_cached_key(Entry::place);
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

/// A path in the folder of `file` for what is to replace it. Hidden, so no Vault shows it.
pub(crate) fn temporary_beside(file: &Path) -> PathBuf {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    file.with_file_name(format!(".markcenter-{}-{count}.tmp", process::id()))
}

/// Writes `text` to `file`, down to the disk.
pub(crate) fn write_through(file: &Path, text: &str) -> io::Result<()> {
    let mut file = File::create(file)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// Whether the name of `file` is one of a Document.
pub fn is_document(file: &Path) -> bool {
    file.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown")
    })
}
