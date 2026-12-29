//! A Vault: a folder of Documents. Independent of GPUI.

use std::collections::BTreeMap;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

use ignore::{DirEntry, WalkBuilder};

use crate::search::comparable;

/// The longest Document the app shows. A longer one is slow to lay out.
const MAX_BYTES: u64 = 1024 * 1024;

/// A folder that the user has registered, with the Documents below it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vault {
    folder: PathBuf,
    trash: Trash,
}

/// Where what is deleted goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trash {
    /// That of the system.
    System,
    /// A folder that stands in for it in tests, on the same disk as the Vault.
    Folder(PathBuf),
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

/// Why nothing was created.
#[derive(Debug)]
pub enum CreateError {
    Name(BadName),
    /// Something has the name.
    Exists,
    /// Git ignores the name, so the Vault would not show it.
    Ignored,
    Failed(io::Error),
}

impl From<io::Error> for CreateError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::AlreadyExists => Self::Exists,
            _ => Self::Failed(error),
        }
    }
}

/// Why something cannot have a name, on one of the systems at least.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadName {
    Empty,
    /// It starts with a dot, so the Vault would not show it.
    Hidden,
    Character(char),
    /// It ends in a dot or a space, which Windows drops.
    End,
    /// Windows has a device of that name.
    Reserved,
    TooLong,
}

impl Vault {
    /// The Vault in a folder of this computer.
    pub fn local(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
            trash: Trash::System,
        }
    }

    pub fn with_trash(self, trash: Trash) -> Self {
        Self { trash, ..self }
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

    /// Creates an empty Document at `path`, and the folders on the way that are missing. Returns its
    /// path as `entries` gives it.
    pub fn create_document(&self, path: &str) -> Result<String, CreateError> {
        self.create(path, false)
    }

    /// Creates a folder, as `create_document` does a Document.
    pub fn create_folder(&self, path: &str) -> Result<String, CreateError> {
        self.create(path, true)
    }

    fn create(&self, path: &str, folder: bool) -> Result<String, CreateError> {
        for name in path.split('/') {
            check_name(name).map_err(CreateError::Name)?;
        }
        let mut created = Vec::new();
        let result = self.create_all(path, folder, &mut created);
        if result.is_err() {
            for new in created.iter().rev() {
                // Only what is still empty: another program may have used it already.
                if new.is_dir() {
                    let _ = fs::remove_dir(new);
                } else if new.metadata().is_ok_and(|new| new.len() == 0) {
                    let _ = fs::remove_file(new);
                }
            }
        }
        result
    }

    /// Adds to `created` all that it creates.
    fn create_all(
        &self,
        path: &str,
        folder: bool,
        created: &mut Vec<PathBuf>,
    ) -> Result<String, CreateError> {
        // One by one, so that the folder of a Vault that is gone is not created.
        for (slash, _) in path.match_indices('/') {
            let parent = self.folder.join(&path[..slash]);
            match fs::create_dir(&parent) {
                Ok(()) => created.push(parent),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        let new = self.folder.join(path);
        // Both fail when something has the name, by the rules of the disk.
        let result = if folder {
            fs::create_dir(&new)
        } else {
            File::create_new(&new).map(drop)
        };
        if let Err(error) = result {
            // What Windows says of a new file where a folder has the name.
            let denied = error.kind() == io::ErrorKind::PermissionDenied;
            return Err(if denied && new.symlink_metadata().is_ok() {
                CreateError::Exists
            } else {
                error.into()
            });
        }
        created.push(new);
        // Only now, since the rules of git tell files from folders.
        self.listed(path).ok_or(CreateError::Ignored)
    }

    /// What `entries` calls the item at `path`. `None` when it leaves it out.
    fn listed(&self, path: &str) -> Option<String> {
        let sought = comparable(path);
        let (folder, target) = (self.folder.clone(), PathBuf::from(&sought));
        let on_the_way = move |found: &DirEntry| {
            let found = found.path().strip_prefix(&folder).ok();
            let found = found.and_then(Path::to_str);
            found.is_some_and(|found| target.starts_with(comparable(found)))
        };
        let found: Vec<String> = self
            .walk()
            .filter_entry(on_the_way)
            .build()
            .filter_map(|found| Some(self.entry(&found.ok()?)?.path))
            .filter(|found| comparable(found) == sought)
            .collect();
        // On some disks several differ only in case.
        let exact = found.iter().find(|found| *found == path);
        exact.or(found.first()).cloned()
    }

    /// Moves the Document or folder at `path` to the trash, with all that is in it.
    pub fn delete(&self, path: &str) -> io::Result<()> {
        let item = self.folder.join(path);
        match &self.trash {
            Trash::System => move_to_trash(&item),
            Trash::Folder(trash) => {
                let name = item.file_name().unwrap_or_default();
                fs::rename(&item, trash.join(name))
            }
        }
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

fn move_to_trash(item: &Path) -> io::Result<()> {
    #[allow(unused_mut, reason = "changed only on macOS")]
    let mut trash = trash::TrashContext::new();
    // The other way asks the Finder, for which the user would have to allow the app to control it.
    #[cfg(target_os = "macos")]
    trash::macos::TrashContextExtMacos::set_delete_method(
        &mut trash,
        trash::macos::DeleteMethod::NsFileManager,
    );
    trash.delete(item).map_err(|error| match error {
        trash::Error::Unknown { description } | trash::Error::Os { description, .. } => {
            io::Error::other(description)
        }
        error => io::Error::other(error),
    })
}

/// Whether macOS, Linux and Windows all allow the `name`, and a Vault shows it.
fn check_name(name: &str) -> Result<(), BadName> {
    /// In bytes, as Linux counts. The others allow no less.
    const MAX_LENGTH: usize = 255;
    if name.is_empty() {
        return Err(BadName::Empty);
    }
    if name.starts_with('.') {
        return Err(BadName::Hidden);
    }
    let refused = |c: &char| c.is_control() || r#"<>:"/\|?*"#.contains(*c);
    if let Some(refused) = name.chars().find(refused) {
        return Err(BadName::Character(refused));
    }
    if name.ends_with(['.', ' ']) {
        return Err(BadName::End);
    }
    if name.len() > MAX_LENGTH {
        return Err(BadName::TooLong);
    }
    let device = name.split('.').next().unwrap_or(name);
    let device = device.trim_end().to_uppercase();
    let numbered = ["COM", "LPT"]
        .iter()
        .filter_map(|port| device.strip_prefix(port))
        .any(|number| {
            let mut number = number.chars();
            let digit = |c| "0123456789¹²³".contains(c);
            number.next().is_some_and(digit) && number.next().is_none()
        });
    if numbered || ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&&*device) {
        return Err(BadName::Reserved);
    }
    Ok(())
}

/// Whether the `document` is the item at `path`, or is somewhere in that folder.
pub fn is_within(document: &str, path: &str) -> bool {
    let rest = document.strip_prefix(path);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The path of the Document that the user means by `typed`, which may leave out the extension.
pub fn document_path(typed: &str) -> String {
    if typed.is_empty() || typed.ends_with('/') || is_document(Path::new(typed)) {
        typed.into()
    } else {
        format!("{typed}.md")
    }
}

/// Whether the name of `file` is one of a Document.
pub fn is_document(file: &Path) -> bool {
    file.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown")
    })
}
