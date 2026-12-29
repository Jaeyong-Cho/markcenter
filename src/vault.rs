//! A Vault: a folder of Documents. Independent of GPUI.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Write as _};
use std::iter;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use ignore::{DirEntry, WalkBuilder};
use serde::{Deserialize, Serialize};

use crate::git_index::{index_of, tracked};
use crate::language::tr;
use crate::remote::{Place, Remote};
use crate::search::comparable;

/// The longest Document the app shows. A longer one is slow to lay out.
pub(crate) const MAX_BYTES: u64 = 1024 * 1024;

/// A folder that the user has registered, with the Documents below it.
#[derive(Clone, Debug)]
pub struct Vault {
    machine: Machine,
    trash: Trash,
    opened: Opened,
}

/// The paths of the Documents that the app opened. A Vault does not list each: a Link can lead to one
/// that is hidden or that git ignores.
pub(crate) type Opened = Arc<Mutex<BTreeSet<String>>>;

impl PartialEq for Vault {
    fn eq(&self, other: &Self) -> bool {
        self.machine == other.machine && self.trash == other.trash
    }
}

impl Eq for Vault {}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Machine {
    /// This computer, with the folder of the Vault.
    This(PathBuf),
    Other(Arc<Remote>),
}

/// Where a Vault is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    /// The Machine, as the user's SSH configuration names it. `None` for this computer.
    pub host: Option<String>,
    /// The folder. On another Machine it may start with `~/`.
    pub path: PathBuf,
}

impl From<PathBuf> for Address {
    /// On this computer.
    fn from(path: PathBuf) -> Self {
        Self { host: None, path }
    }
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

/// Why nothing was created or renamed.
#[derive(Debug)]
pub enum CreateError {
    Name(BadName),
    /// Something has the name.
    Exists,
    /// Git ignores the name, so the Vault would not show it.
    Ignored,
    /// The folder would be within itself.
    Inside,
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
            machine: Machine::This(normal(&folder.into())),
            trash: Trash::System,
            opened: Opened::default(),
        }
    }

    /// The Vault in a folder of another Machine, which has no trash.
    pub fn remote(place: Place) -> Self {
        let opened = Opened::default();
        Self {
            machine: Machine::Other(Arc::new(Remote::new(place, opened.clone()))),
            trash: Trash::System,
            opened,
        }
    }

    pub fn with_trash(self, trash: Trash) -> Self {
        Self { trash, ..self }
    }

    /// What tells it from every other Vault, also after a restart of the app.
    pub fn id(&self) -> String {
        match &self.machine {
            Machine::This(folder) => folder.display().to_string(),
            Machine::Other(remote) => remote.id(),
        }
    }

    pub fn address(&self) -> Address {
        match &self.machine {
            Machine::This(folder) => folder.clone().into(),
            Machine::Other(remote) => Address {
                host: Some(remote.host().into()),
                path: remote.path().into(),
            },
        }
    }

    /// The name of the other Machine that the Vault is on.
    pub fn host(&self) -> Option<&str> {
        match &self.machine {
            Machine::This(_) => None,
            Machine::Other(remote) => Some(remote.host()),
        }
    }

    /// Whether the Vault is on another Machine.
    pub fn is_elsewhere(&self) -> bool {
        self.host().is_some()
    }

    /// Has the reports of the Vault tell of the Document at `path` from now on, also when it is not
    /// listed.
    pub(crate) fn follow(&self, path: &str) {
        lock(&self.opened).insert(path.into());
    }

    /// Whether the app opened the Document at `path`.
    pub(crate) fn follows(&self, path: &str) -> bool {
        lock(&self.opened).contains(path)
    }

    /// Whether the Vault could be reached when it was last tried.
    pub fn is_connected(&self) -> bool {
        match &self.machine {
            Machine::This(_) => true,
            Machine::Other(remote) => remote.is_connected(),
        }
    }

    /// Whether the other Machine was reached again since this was last asked, or for the first time.
    pub(crate) fn take_reconnected(&self) -> bool {
        match &self.machine {
            Machine::This(_) => false,
            Machine::Other(remote) => remote.take_reconnected(),
        }
    }

    /// Where the file at `path` is on this computer. For a Vault on another Machine that is where
    /// `fetch` puts the copy.
    pub fn file(&self, path: &str) -> PathBuf {
        match &self.machine {
            Machine::This(folder) => folder.join(path),
            Machine::Other(remote) => remote.copy(path),
        }
    }

    /// Like `file`, once the file is there as it is now. Waits for the other Machine when it takes
    /// that. When that cannot be reached, an earlier copy will do.
    pub fn fetch(&self, path: &str) -> io::Result<PathBuf> {
        match &self.machine {
            Machine::This(folder) => {
                let file = folder.join(path);
                fs::metadata(&file).map(|_| file)
            }
            Machine::Other(remote) => remote.fetch(path),
        }
    }

    /// Whether a file is at `path`. On another Machine one that is hidden or ignored by git is not
    /// found either, since this never waits.
    pub fn find(&self, path: &str) -> io::Result<()> {
        match &self.machine {
            Machine::This(folder) => folder.join(path).metadata().map(|_| ()),
            Machine::Other(remote) if remote.lists(path) => Ok(()),
            Machine::Other(_) => Err(io::ErrorKind::NotFound.into()),
        }
    }

    /// Every folder and Document that is neither hidden nor ignored by git, each folder followed by
    /// what it holds: its folders, then its Documents, by name. Of a Vault on another Machine, as it
    /// was last seen, if it ever was.
    pub fn entries(&self) -> io::Result<Vec<Entry>> {
        let state = self.last_state().map_or_else(|| self.state(), Ok)?;
        Ok(state.entries)
    }

    /// The `entries`, and what tells whether a file changed, for every file that is neither hidden
    /// nor ignored by git. Copies the Documents that changed on another Machine.
    pub(crate) fn state(&self) -> io::Result<State> {
        let folder = match &self.machine {
            Machine::This(folder) => folder,
            Machine::Other(remote) => return remote.state(),
        };
        // The walk reports a folder that it cannot read and goes on, also when that is the Vault.
        fs::read_dir(folder)?;
        let mut state = State::default();
        for found in walk(folder).build().flatten() {
            state.entries.extend(entry(folder, &found));
            // Of what a symlink leads to. It may be gone by now.
            if let Ok(file) = fs::metadata(found.path())
                && file.is_file()
                && let Some(path) = relative(folder, found.path())
            {
                state.files.insert(path, Stamp::of(&file));
            }
        }
        let mut tracked = Vec::new();
        for path in tracked_too(folder, &state) {
            if let Ok(file) = fs::metadata(folder.join(&path)) {
                state.files.insert(path.clone(), Stamp::of(&file));
                tracked.push(path);
            }
        }
        tracked.retain(|path| is_document(Path::new(path)));
        // Sorts them too.
        add_documents(&mut state.entries, tracked);
        for path in lock(&self.opened).iter() {
            if !state.files.contains_key(path)
                && let Ok(file) = fs::metadata(folder.join(path))
            {
                state.unlisted.insert(path.clone(), Stamp::of(&file));
            }
        }
        Ok(state)
    }

    /// What is known of a Vault on another Machine before it is looked at.
    pub(crate) fn last_state(&self) -> Option<State> {
        match &self.machine {
            Machine::This(_) => None,
            Machine::Other(remote) => remote.last_state(),
        }
    }

    /// The folder in which the system can tell of changes.
    pub(crate) fn watchable(&self) -> Option<&Path> {
        match &self.machine {
            Machine::This(folder) => Some(folder),
            Machine::Other(_) => None,
        }
    }

    /// Removes what saves left beside their files when the app stopped in the middle. Another Machine
    /// does so at each look.
    pub(crate) fn clean(&self, last: &State) {
        /// No save takes that long: one of another app that runs may be under way.
        const AGE: Duration = Duration::from_secs(10);
        let Machine::This(vault) = &self.machine else {
            return;
        };
        let folders = last.entries.iter().filter(|entry| entry.folder);
        let folders = folders.map(|entry| vault.join(&entry.path));
        for folder in iter::once(vault.clone()).chain(folders) {
            for file in fs::read_dir(folder).into_iter().flatten().flatten() {
                let old = || file.metadata().ok()?.modified().ok()?.elapsed().ok();
                if is_temporary(&file.file_name().to_string_lossy())
                    && old().is_some_and(|age| age > AGE)
                {
                    // It takes space at most.
                    let _ = fs::remove_file(file.path());
                }
            }
        }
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
        let file = match &self.machine {
            Machine::This(folder) => folder.join(document),
            Machine::Other(remote) => match remote.document(document)? {
                Some(copy) => copy,
                None => return Ok(None),
            },
        };
        if fs::metadata(&file)?.len() > MAX_BYTES {
            return Ok(None);
        }
        Ok(String::from_utf8(fs::read(file)?).ok())
    }

    /// Whether the file of the `document` holds just the `text`, which may be too long for `read`. Of a
    /// Vault on another Machine, as it was last seen.
    pub(crate) fn holds(&self, document: &str, text: &str) -> bool {
        let file = match &self.machine {
            Machine::This(folder) => Some(folder.join(document)),
            Machine::Other(remote) => remote.last_copy(document),
        };
        file.is_some_and(|file| {
            // Before the file is read, which may be of any length.
            fs::metadata(&file).is_ok_and(|file| file.len() == text.len() as u64)
                && fs::read(&file).is_ok_and(|held| held == text.as_bytes())
        })
    }

    /// Saves `text` as the Document, but only while that still holds `base`, its text as last read.
    /// The file is replaced at once, so that it is never half written. When the connection to another
    /// Machine is lost meanwhile, the error is a `Problem`, and it may be saved or not.
    pub fn save(&self, document: &str, base: &str, text: &str) -> Result<(), SaveError> {
        let folder = match &self.machine {
            Machine::This(folder) => folder,
            Machine::Other(remote) => {
                refuse_nul(base).and_then(|()| refuse_nul(text))?;
                return remote.replace(document, base, text);
            }
        };
        // Where a symlink leads to, so that it stays one.
        let file = match folder.join(document).canonicalize() {
            Err(error) if error.kind() == io::ErrorKind::NotFound && folder.is_dir() => {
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
        let folder = match &self.machine {
            Machine::This(folder) => folder,
            Machine::Other(remote) => {
                refuse_nul(text)?;
                return remote.restore(document, text);
            }
        };
        // Else it would create the folder of a Vault that is gone.
        fs::read_dir(folder)?;
        let file = folder.join(document);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        // Under another name at first: half of it would look like a change by another program.
        let new = temporary_beside(&file);
        let written = write_through(&new, text).and_then(|()| rename_new(&new, &file));
        if written.is_err() {
            // It may not even be there.
            let _ = fs::remove_file(&new);
        }
        written.map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => SaveError::Changed,
            _ => SaveError::Failed(error),
        })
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
        let vault = match &self.machine {
            Machine::This(vault) => vault,
            Machine::Other(remote) => return remote.create(path, folder),
        };
        let mut created = Vec::new();
        let result = Self::create_all(vault, path, folder, &mut created);
        if result.is_err() {
            remove_created(&created);
        }
        result
    }

    /// Adds to `created` all that it creates.
    fn create_all(
        vault: &Path,
        path: &str,
        folder: bool,
        created: &mut Vec<PathBuf>,
    ) -> Result<String, CreateError> {
        create_parents(vault, path, created)?;
        let new = vault.join(path);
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
        listed(vault, path).ok_or(CreateError::Ignored)
    }

    /// Whether the Document or folder at `from` can be at `to`, as far as can be told before.
    pub fn check_rename(&self, from: &str, to: &str) -> Result<(), CreateError> {
        check_new_names(from, to)?;
        let vault = match &self.machine {
            Machine::This(vault) => vault,
            Machine::Other(remote) => return remote.check_rename(from, to),
        };
        if is_inside(vault, from, to) {
            return Err(CreateError::Inside);
        }
        if vault.join(to).symlink_metadata().is_ok() && !differs_in_case(vault, from, to)? {
            return Err(CreateError::Exists);
        }
        Ok(())
    }

    /// Moves the Document or folder at `from` to `to`, with the folders on the way that are missing.
    /// Never replaces what is there. Returns its path as `entries` gives it.
    pub fn rename(&self, from: &str, to: &str) -> Result<String, CreateError> {
        let vault = match &self.machine {
            Machine::This(vault) => vault,
            Machine::Other(remote) => {
                check_new_names(from, to)?;
                return remote.rename(from, to);
            }
        };
        self.check_rename(from, to)?;
        let mut created = Vec::new();
        let result = Self::rename_into(vault, from, to, &mut created);
        if result.is_err() {
            remove_created(&created);
        }
        result
    }

    /// Adds to `created` all folders that it creates.
    fn rename_into(
        vault: &Path,
        from: &str,
        to: &str,
        created: &mut Vec<PathBuf>,
    ) -> Result<String, CreateError> {
        create_parents(vault, to, created)?;
        let [old, new] = [from, to].map(|path| vault.join(path));
        if differs_in_case(vault, from, to)? {
            patiently(|| fs::rename(&old, &new))?;
        } else {
            patiently(|| rename_new(&old, &new)).map_err(|error| match error.kind() {
                // What Windows says where something has the name.
                io::ErrorKind::PermissionDenied if new.symlink_metadata().is_ok() => {
                    CreateError::Exists
                }
                _ => error.into(),
            })?;
        }
        // Only now, since the rules of git tell files from folders.
        if let Some(listed) = listed(vault, to) {
            return Ok(listed);
        }
        patiently(|| fs::rename(&new, &old))?;
        Err(CreateError::Ignored)
    }

    /// Moves the Document or folder at `path` to the trash, with all that is in it. On another Machine
    /// it is deleted for good. Never touches the Vault itself, nor what is outside it. The error is
    /// `NotFound` only when the Vault is there and has nothing at `path`.
    pub fn delete(&self, path: &str) -> io::Result<()> {
        if path.split('/').any(|name| ["", ".", ".."].contains(&name)) || path.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                tr(
                    format!("“{path}” names nothing in the vault."),
                    format!("“{path}”는 Vault 안의 항목이 아닙니다."),
                ),
            ));
        }
        let item = match &self.machine {
            Machine::This(vault) => {
                fs::read_dir(vault).map_err(io::Error::other)?;
                vault.join(path)
            }
            Machine::Other(remote) => return remote.delete(path),
        };
        item.symlink_metadata()?;
        let moved = match &self.trash {
            Trash::System => move_to_trash(&item),
            Trash::Folder(trash) => {
                let name = item.file_name().unwrap_or_default();
                fs::rename(&item, trash.join(name))
            }
        };
        // Whatever is missing now, it is not the item.
        moved.map_err(io::Error::other)
    }
}

/// Whether every system allows the names in `to`. Those that are in `from` may stay.
fn check_new_names(from: &str, to: &str) -> Result<(), CreateError> {
    for name in to.split('/') {
        if !from.split('/').any(|old| old == name) {
            check_name(name).map_err(CreateError::Name)?;
        }
    }
    Ok(())
}

/// No shell takes such a character.
fn refuse_nul(text: &str) -> io::Result<()> {
    if text.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            tr(
                "A document with a NUL character cannot be saved on another machine.",
                "NUL 문자가 든 문서는 다른 컴퓨터에 저장할 수 없습니다.",
            ),
        ));
    }
    Ok(())
}

/// Creates the folders of `path` that are missing, and adds them to `created`. One by one, so that the
/// folder of a Vault that is gone is not created.
fn create_parents(vault: &Path, path: &str, created: &mut Vec<PathBuf>) -> io::Result<()> {
    for (slash, _) in path.match_indices('/') {
        let parent = vault.join(&path[..slash]);
        match fs::create_dir(&parent) {
            Ok(()) => created.push(parent),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn remove_created(created: &[PathBuf]) {
    for new in created.iter().rev() {
        // Only what is still empty: another program may have used it already.
        if new.is_dir() {
            let _ = fs::remove_dir(new);
        } else if new.metadata().is_ok_and(|new| new.len() == 0) {
            let _ = fs::remove_file(new);
        }
    }
}

/// Whether `to` is in the folder at `from`, by the rules of the disk, which may take two names that
/// differ for the same.
fn is_inside(vault: &Path, from: &str, to: &str) -> bool {
    let to = vault.join(to);
    // Not all folders on the way have to be there.
    let folder = to.ancestors().skip(1).find_map(|it| it.canonicalize().ok());
    let from = vault.join(from).canonicalize().ok();
    folder
        .zip(from)
        .is_some_and(|(folder, from)| folder.starts_with(from))
}

/// Whether `to` only writes the name of the item at `from` in another way, which the disk takes for
/// the same.
fn differs_in_case(vault: &Path, from: &str, to: &str) -> io::Result<bool> {
    if from == to || comparable(from) != comparable(to) {
        return Ok(false);
    }
    let new = vault.join(to);
    let (Some(folder), Some(name)) = (new.parent(), new.file_name()) else {
        return Ok(false);
    };
    // On other disks it is another item.
    if new.symlink_metadata().is_err() {
        return Ok(false);
    }
    for item in fs::read_dir(folder)? {
        if item?.file_name() == name {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Does the `rename`. Windows refuses that of a folder while any program has something in it open,
/// as virus scanners and the app itself do for a moment. A lack of permission looks the same there,
/// and is returned in the end.
fn patiently(rename: impl Fn() -> io::Result<()>) -> io::Result<()> {
    const SHARING_VIOLATION: i32 = 32;
    const PAUSE: Duration = Duration::from_millis(50);
    if cfg!(windows) {
        for _ in 0..10 {
            match rename() {
                Err(error)
                    if error.kind() == io::ErrorKind::PermissionDenied
                        || error.raw_os_error() == Some(SHARING_VIOLATION) =>
                {
                    thread::sleep(PAUSE);
                }
                done => return done,
            }
        }
    }
    rename()
}

/// Renames `old` to `new`, and fails when that is there.
fn rename_new(old: &Path, new: &Path) -> io::Result<()> {
    match rename_exclusive(old, new) {
        // Not every disk can do it at once.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
            ) =>
        {
            if new.symlink_metadata().is_ok() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            fs::rename(old, new)
        }
        renamed => renamed,
    }
}

#[cfg(any(target_vendor = "apple", target_os = "linux"))]
fn rename_exclusive(old: &Path, new: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(CWD, old, CWD, new, RenameFlags::NOREPLACE)?)
}

#[cfg(windows)]
fn rename_exclusive(old: &Path, new: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let wide = |path: &Path| -> io::Result<Vec<u16>> {
        // Only the folder, since the item may be a symlink. In this form a path can be long.
        let folder = path.parent().unwrap_or(path).canonicalize()?;
        let path = folder.join(path.file_name().unwrap_or_default());
        Ok(path.as_os_str().encode_wide().chain([0]).collect())
    };
    let (old, new) = (wide(old)?, wide(new)?);
    // SAFETY: both are strings that end in a zero, and live until it returns.
    if unsafe { MoveFileExW(old.as_ptr(), new.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(target_vendor = "apple", target_os = "linux", windows)))]
fn rename_exclusive(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// What `entries` calls the item at `path`. `None` when it leaves it out.
fn listed(vault: &Path, path: &str) -> Option<String> {
    let sought = comparable(path);
    let (folder, target) = (vault.to_owned(), PathBuf::from(&sought));
    let on_the_way = move |found: &DirEntry| {
        if is_hidden(found) {
            return false;
        }
        let found = found.path().strip_prefix(&folder).ok();
        let found = found.and_then(Path::to_str);
        found.is_some_and(|found| target.starts_with(comparable(found)))
    };
    let found: Vec<String> = walk(vault)
        .filter_entry(on_the_way)
        .build()
        .filter_map(|found| Some(entry(vault, &found.ok()?)?.path))
        .filter(|found| comparable(found) == sought)
        .collect();
    // On some disks several differ only in case.
    let exact = found.iter().find(|found| *found == path);
    exact.or(found.first()).cloned()
}

/// The path among the `entries` that the disk takes for `path`, if it is there.
pub(crate) fn listed_among(entries: &[Entry], path: &str) -> Option<String> {
    let sought = comparable(path);
    let exact = entries.iter().find(|entry| entry.path == path);
    let found = exact.or_else(|| entries.iter().find(|it| comparable(&it.path) == sought));
    found.map(|entry| entry.path.clone())
}

/// `None` for what a Vault does not show, the Vault's own folder included.
fn entry(vault: &Path, found: &DirEntry) -> Option<Entry> {
    // That of a symlink itself, so that one to a folder is none.
    let folder = found.file_type()?.is_dir();
    let found = found.path();
    if !folder && !(is_document(found) && found.is_file()) {
        return None;
    }
    let path = relative(vault, found)?;
    (!path.is_empty()).then_some(Entry { path, folder })
}

/// The path of `found` in the `vault`, as `Entry::path` is.
fn relative(vault: &Path, found: &Path) -> Option<String> {
    let parts = found.strip_prefix(vault).ok()?.iter();
    let parts: Option<Vec<&str>> = parts.map(|part| part.to_str()).collect();
    Some(parts?.join("/"))
}

fn walk(vault: &Path) -> WalkBuilder {
    let mut walk = WalkBuilder::new(vault);
    // For other programs than git.
    walk.ignore(false);
    // Also when a rule of git includes it again.
    walk.filter_entry(|found| !is_hidden(found));
    walk
}

fn is_hidden(found: &DirEntry) -> bool {
    // The Vault itself may be.
    found.depth() > 0 && found.file_name().to_string_lossy().starts_with('.')
}

/// The files of the `vault` that its walk left out by a rule of git, but that git tracks and so does
/// not ignore. The `state` holds what the walk found.
fn tracked_too(vault: &Path, state: &State) -> Vec<String> {
    let is_repository = |folder: &Path| folder.join(".git").exists();
    let read = |repository: &Path| tracked(&fs::read(index_of(repository)).unwrap_or_default());
    let mut found = Vec::new();
    // As the system calls it, for the folders above.
    if let Ok(whole) = vault.canonicalize()
        && let Some(repository) = whole.ancestors().find(|folder| is_repository(folder))
        && let Some(own) = relative(repository, &whole)
    {
        let files = read(repository).into_iter();
        found.extend(files.filter_map(|file| {
            if own.is_empty() {
                return Some(file);
            }
            Some(file.strip_prefix(&own)?.strip_prefix('/')?.to_owned())
        }));
    }
    for folder in state.entries.iter().filter(|entry| entry.folder) {
        let repository = vault.join(&folder.path);
        if is_repository(&repository) {
            let files = read(&repository).into_iter();
            found.extend(files.map(|file| format!("{}/{file}", folder.path)));
        }
    }
    found.retain(|file| !state.files.contains_key(file) && vault.join(file).is_file());
    without_known(found, state.files.keys())
}

/// The `found` paths without those that a disk may take for one that is `known`.
pub(crate) fn without_known<'a>(
    mut found: Vec<String>,
    known: impl Iterator<Item = &'a String>,
) -> Vec<String> {
    if !found.is_empty() {
        let mut known: HashSet<String> = known.map(|path| comparable(path)).collect();
        found.retain(|path| known.insert(comparable(path)));
    }
    found
}

/// A Vault at one moment.
#[derive(Default)]
pub(crate) struct State {
    pub entries: Vec<Entry>,
    /// By their paths, which are as `Entry::path` is.
    pub files: BTreeMap<String, Stamp>,
    /// The same of the Documents that the app opened although the Vault does not list them.
    pub unlisted: BTreeMap<String, Stamp>,
}

/// Differs once a file was written or replaced. Starts with the length of the file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Stamp(String);

impl From<String> for Stamp {
    fn from(stamp: String) -> Self {
        Self(stamp)
    }
}

impl Stamp {
    fn of(file: &Metadata) -> Self {
        // That of the file itself, for one that is replaced by another as old and as long.
        #[cfg(unix)]
        let inode = std::os::unix::fs::MetadataExt::ino(file);
        #[cfg(not(unix))]
        let inode = "";
        Self(format!("{} {:?} {inode}", file.len(), file.modified().ok()))
    }

    pub fn length(&self) -> Option<u64> {
        self.0.split(' ').next()?.parse().ok()
    }

    /// Whether another Machine said that it is of a file, and not of a folder.
    pub fn is_of_file(&self) -> bool {
        self.0.contains("egular")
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

/// Whether `temporary_beside` gives such a `name`.
fn is_temporary(name: &str) -> bool {
    let numbers = name.strip_prefix(".markcenter-");
    let numbers = numbers.and_then(|it| it.strip_suffix(".tmp")?.split_once('-'));
    let is_number = |it: &str| !it.is_empty() && it.bytes().all(|byte| byte.is_ascii_digit());
    numbers.is_some_and(|(process, count)| is_number(process) && is_number(count))
}

/// The path of a `folder` without what makes no difference, such as a `/` at its end.
pub(crate) fn normal(folder: &Path) -> PathBuf {
    folder.components().collect()
}

/// Also after a panic elsewhere: what the app keeps in one is whole.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Puts a file with the `text` in place of `file` at once, so that it is never half written.
pub(crate) fn replace_file(file: &Path, text: &str) -> io::Result<()> {
    let new = temporary_beside(file);
    let replaced = write_through(&new, text).and_then(|()| fs::rename(&new, file));
    if replaced.is_err() {
        // It may not even be there.
        let _ = fs::remove_file(&new);
    }
    replaced
}

/// Writes `text` to `file`, down to the disk.
fn write_through(file: &Path, text: &str) -> io::Result<()> {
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
pub(crate) fn check_name(name: &str) -> Result<(), BadName> {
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
