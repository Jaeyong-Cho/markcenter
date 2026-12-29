//! A Vault on another Machine, reached through the `ssh` of the system (ADR 0002), and the copies of
//! its files on this computer. Independent of GPUI.
//!
//! One connection stays open and runs a shell, which gets each request on its input. The other
//! Machine needs only that shell, `find`, `cat` and `ls` or `stat`, and to change something `cmp`,
//! `cp`, `df`, `ln`, `mkdir`, `mv`, `rm`, `rmdir` and `wc`.

use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs;
use std::hash::{BuildHasher as _, Hasher as _};
use std::io::{self, Read, Write};
use std::iter;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde::{Deserialize, Serialize};

use crate::draft::hash;
use crate::git_index::tracked;
use crate::language::tr;
use crate::search::comparable;
use crate::vault::{
    CreateError, Entry, MAX_BYTES, Opened, SaveError, Stamp, State, add_documents, check_name,
    is_document, is_within, listed_among, lock, replace_file, temporary_beside, without_known,
};

/// Defines what the requests use, and prints the path of the user's own ignore rules.
const SETUP: &str = include_str!("remote.sh");

/// What the functions in `remote.sh` return.
const MISSING: u8 = 44;
const NOT_A_FILE: u8 = 45;
const DENIED: u8 = 46;
const CANNOT_LIST: u8 = 47;
const NOT_WRITTEN: u8 = 48;
const CHANGED: u8 = 49;
const TAKEN: u8 = 50;
const GONE: u8 = 51;
const REFUSED: u8 = 52;
const INSIDE: u8 = 53;
const OTHER_DISK: u8 = 54;
const OUTSIDE: u8 = 55;

/// How to reach a folder on another Machine, and where its copies go.
#[derive(Clone, Debug)]
pub struct Place {
    /// As the user's SSH configuration names it.
    pub host: String,
    /// Absolute, or below `~/`.
    pub path: String,
    /// The `ssh` program.
    pub ssh: PathBuf,
    /// How long the other Machine may stay silent.
    pub timeout: Duration,
    /// The folder with the copies of all Vaults.
    pub copies: PathBuf,
}

pub(crate) struct Remote {
    place: Place,
    /// Locked throughout a request, which can take long.
    connection: Mutex<Connection>,
    /// As `Vault` has it.
    opened: Opened,
    /// Never locked for long. `None` until it is loaded.
    kept: Mutex<Option<Kept>>,
    /// Whether the last request reached the other Machine.
    connected: AtomicBool,
    /// Whether that became so since `take_reconnected`.
    reconnected: AtomicBool,
}

#[derive(Default)]
struct Connection {
    session: Option<Session>,
    rules: RuleFiles,
    /// When it could not be opened last, and why.
    failed: Option<(Instant, Problem)>,
}

/// What was read of git.
#[derive(Default)]
struct RuleFiles {
    /// The rules by the file they are in and the folder they are for.
    rules: HashMap<(String, String), (Stamp, Arc<Gitignore>)>,
    /// What a repository tracks, by the file with its index.
    tracked: HashMap<String, (Stamp, Vec<String>)>,
}

/// What is known of the other Machine, also while it cannot be reached.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Kept {
    /// As the Vault was last seen. `None` until then.
    listing: Option<Listing>,
    /// The stamps that the files had when they were copied. Empty for one that is not listed.
    copies: BTreeMap<String, Stamp>,
    /// Why listed Documents were not copied: what `get` returned.
    refused: BTreeMap<String, u8>,
    /// The saves that may have been cut off, by the names of what they write beside their files.
    #[serde(default)]
    cut_off: BTreeMap<String, String>,
    /// The same of what was renamed, with the path before and the one after.
    #[serde(default)]
    cut_off_renames: BTreeMap<String, (String, String)>,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Listing {
    folders: Vec<String>,
    files: BTreeMap<String, Stamp>,
    /// As `State::unlisted` is.
    #[serde(default)]
    unlisted: BTreeMap<String, Stamp>,
}

impl fmt::Debug for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.place.fmt(f)
    }
}

impl PartialEq for Remote {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl Eq for Remote {}

impl Remote {
    pub fn new(place: Place, opened: Opened) -> Self {
        Self {
            place,
            connection: Mutex::default(),
            opened,
            kept: Mutex::default(),
            connected: AtomicBool::new(false),
            reconnected: AtomicBool::new(false),
        }
    }

    pub fn host(&self) -> &str {
        &self.place.host
    }

    pub fn path(&self) -> &str {
        &self.place.path
    }

    pub fn id(&self) -> String {
        id(&self.place.host, &self.place.path)
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    /// Whether the other Machine was reached again since this was last asked, or for the first time.
    pub fn take_reconnected(&self) -> bool {
        self.reconnected.swap(false, Ordering::Relaxed)
    }

    /// The folder with the copies of this Vault.
    fn folder(&self) -> PathBuf {
        self.place.copies.join(hash(&[&self.id()]))
    }

    /// Where the copy of the file at `path` belongs. Whatever the other Machine calls it, that is in
    /// a folder of its own, named by a hash: names that differ there may be the same here.
    pub fn copy(&self, path: &str) -> PathBuf {
        let name = path.rsplit('/').next().unwrap_or(path);
        let name = if check_name(name).is_ok() {
            name.to_owned()
        } else {
            // The extension tells which app opens it.
            let extension = name.rsplit_once('.').map(|(_, extension)| extension);
            let plain = |it: &&str| {
                (1..20).contains(&it.len()) && it.chars().all(|c| c.is_ascii_alphanumeric())
            };
            match extension.filter(plain) {
                Some(extension) => format!("file.{extension}"),
                None => "file".into(),
            }
        };
        self.folder().join(hash(&[path])).join(name)
    }

    /// Runs `with` on what is known. Never waits for the other Machine.
    fn kept<T>(&self, with: impl FnOnce(&mut Kept) -> T) -> T {
        let mut kept = lock(&self.kept);
        with(kept.get_or_insert_with(|| self.load()))
    }

    fn load(&self) -> Kept {
        // Only here, so that nothing brings it back once the Vault was taken off the list.
        if let Err(error) = create_private(&self.folder()) {
            eprintln!("{}: {error}", self.folder().display());
        }
        let kept = fs::read(self.folder().join("kept.json")).ok();
        let kept = kept.and_then(|kept| serde_json::from_slice::<Kept>(&kept).ok());
        let mut kept = kept.unwrap_or_default();
        kept.copies.retain(|path, stamp| {
            // The computer may have stopped before all of it was on the disk.
            let copy = fs::metadata(self.copy(path));
            copy.is_ok_and(|copy| stamp.length().is_none_or(|length| length == copy.len()))
        });
        kept
    }

    fn save(&self) -> io::Result<()> {
        let kept = self.kept(|kept| serde_json::to_string(kept))?;
        replace_file(&self.folder().join("kept.json"), &kept)
    }

    /// Like `save`, once the other Machine has made a change, which stands all the same. After the next
    /// start of the app, the copies are fetched again.
    fn save_if_possible(&self) {
        if let Err(error) = self.save() {
            eprintln!("{}: {error}", self.folder().display());
        }
    }

    /// The Vault as it was last seen.
    pub fn last_state(&self) -> Option<State> {
        self.kept(|kept| kept.listing.as_ref().map(Listing::state))
    }

    /// Whether the Vault, as it was last seen, has a file at `path`.
    pub fn lists(&self, path: &str) -> bool {
        self.kept(|kept| kept.stamp(path).is_some())
    }

    /// Looks at the Vault, and copies the Documents that changed.
    pub fn state(&self) -> io::Result<State> {
        self.connected(true, |session, rules| self.look(session, rules))
    }

    fn look(&self, session: &mut Session, rules: &mut RuleFiles) -> io::Result<State> {
        self.recover_renames(session)?;
        let known = self.kept(|kept| kept.listing.clone()).unwrap_or_default();
        let mut listing = self.list(session, rules, known.folders)?;
        listing.unlisted = self.look_beside(session, &listing, known.unlisted)?;
        let before = self.kept(|kept| kept.clone());
        let copied = self.copy_changed(session, &listing);
        let gone = self.kept(|kept| {
            if copied.is_ok() {
                kept.listing = Some(listing.clone());
            }
            kept.drop_gone()
        });
        if self.kept(|kept| *kept != before) {
            self.save()?;
        }
        for path in gone {
            // It takes space at most.
            let _ = self.copy(&path).parent().map(fs::remove_dir_all);
        }
        self.clean(session)?;
        copied.map(|()| listing.state())
    }

    /// The Documents that the app opened now or `before` and that the `listing` leaves out.
    fn look_beside(
        &self,
        session: &mut Session,
        listing: &Listing,
        before: BTreeMap<String, Stamp>,
    ) -> io::Result<BTreeMap<String, Stamp>> {
        let mut paths: BTreeSet<String> = before.into_keys().collect();
        paths.extend(lock(&self.opened).iter().cloned());
        paths.retain(|path| !listing.files.contains_key(path));
        for path in &paths {
            session.ask(&stamp_of(path));
        }
        let mut found = BTreeMap::new();
        for path in paths {
            let mut stamp = Vec::new();
            session.answer(&mut stamp)?;
            found.extend(stamp_in(&stamp).map(|stamp| (path, stamp)));
        }
        Ok(found)
    }

    fn copy_changed(&self, session: &mut Session, listing: &Listing) -> io::Result<()> {
        let changed: Vec<_> = self.kept(|kept| {
            kept.refused.clear();
            let documents = listing.files.iter().chain(&listing.unlisted);
            let documents = documents.filter(|(path, stamp)| {
                is_document(Path::new(path)) && kept.copies.get(*path) != Some(stamp)
            });
            documents.collect()
        });
        let (short, long): (Vec<_>, Vec<_>) = changed
            .into_iter()
            .partition(|(_, stamp)| stamp.length().is_some_and(|length| length <= MAX_BYTES));
        self.kept(|kept| {
            for (path, _) in long {
                kept.copies.remove(path);
            }
        });
        for (path, _) in &short {
            session.ask(&format!("enter && get {}", operand_file(path)));
        }
        for (path, stamp) in short {
            let status = self.receive(session, path)?;
            self.kept(|kept| {
                if status == 0 {
                    kept.copies.insert(path.clone(), stamp.clone());
                } else {
                    kept.copies.remove(path);
                    kept.refused.insert(path.clone(), status);
                }
            });
        }
        Ok(())
    }

    /// Removes what the saves that were cut off left on the other Machine.
    fn clean(&self, session: &mut Session) -> io::Result<()> {
        let cut_off = self.kept(|kept| kept.cut_off.clone());
        if cut_off.is_empty() {
            return Ok(());
        }
        for (name, path) in &cut_off {
            session.ask(&format!("enter && clean {} {name}", operand_file(path)));
        }
        for name in cut_off.keys() {
            session.answer(&mut io::sink())?;
            self.kept(|kept| kept.cut_off.remove(name));
        }
        self.save()
    }

    /// Has no item stay under the name that a rename gave it on the way, should it have been cut off.
    fn recover_renames(&self, session: &mut Session) -> io::Result<()> {
        let cut_off = self.kept(|kept| kept.cut_off_renames.clone());
        if cut_off.is_empty() {
            return Ok(());
        }
        for (name, (from, to)) in &cut_off {
            let (from, to) = (operand_file(from), operand_file(to));
            session.run(&format!("enter && recover {from} {to} {name}"))?;
            self.kept(|kept| kept.cut_off_renames.remove(name));
        }
        self.save()
    }

    /// Has `work` change something for which it must not be asked twice. Only a connection that
    /// was dead before is opened again. When it is lost later, the `Problem` leaves open whether the
    /// change was made. Afterwards what is known of the Vault is up to date.
    fn once<T>(
        &self,
        work: impl Fn(&mut Session, &mut RuleFiles) -> io::Result<T>,
    ) -> io::Result<T> {
        let done = self.connected(false, |session, rules| {
            session.run(":")?;
            Ok(work(session, rules))
        })?;
        if done.as_ref().is_err_and(|it| Problem::of(it).is_some()) {
            self.connected.store(false, Ordering::Relaxed);
        }
        done
    }

    /// Creates an empty Document or a folder at `path`, with the folders on the way that are missing.
    pub fn create(&self, path: &str, folder: bool) -> Result<String, CreateError> {
        let file = operand_file(path);
        let kind = if folder { "folder" } else { "document" };
        let (status, listed) = self.once(|session, rules| {
            let (status, made) = session.run(&format!("enter && create {file} {kind}"))?;
            if status != 0 {
                return Ok((status, None));
            }
            // Only now, since the rules of git tell files from folders.
            let listed = listed_among(&self.look(session, rules)?.entries, path);
            if listed.is_none() {
                let made = count(&made);
                session.run(&format!("enter && uncreate {file} {made}"))?;
                self.look(session, rules)?;
            }
            Ok((status, listed))
        })?;
        self.check_created(status, path)?;
        listed.ok_or(CreateError::Ignored)
    }

    /// Whether the item at `from` can be at `to`, whose names are fine.
    pub fn check_rename(&self, from: &str, to: &str) -> Result<(), CreateError> {
        let request = format!("enter && may_rename {}", operands_to_rename(from, to));
        let (status, _) = self.connected(false, |session, _| session.run(&request))?;
        self.check_created(status, to)
    }

    /// Moves the item at `from` to `to`, whose names are fine.
    pub fn rename(&self, from: &str, to: &str) -> Result<String, CreateError> {
        let (status, listed) = self.once(|session, rules| {
            let (status, made) = self.rename_only(session, from, to)?;
            if status != 0 {
                return Ok((status, None));
            }
            let listed = match self.look(session, rules) {
                Ok(state) => listed_among(&state.entries, to),
                // It is moved all the same, and what is known already says so.
                Err(error) => {
                    eprintln!("{to}: {error}");
                    Some(to.into())
                }
            };
            if listed.is_none() {
                let (status, _) = self.rename_only(session, to, from)?;
                let (file, made) = (operand_file(to), count(&made));
                session.run(&format!("enter && leave {file} {made}"))?;
                self.look(session, rules)?;
                return Ok((status, None));
            }
            Ok((status, listed))
        })?;
        let named = if status == GONE { from } else { to };
        self.check_created(status, named)?;
        listed.ok_or(CreateError::Ignored)
    }

    /// Without a look at the Vault afterwards. Returns the status, and what the request printed.
    fn rename_only(&self, session: &mut Session, from: &str, to: &str) -> io::Result<(u8, String)> {
        let name = temporary_name();
        let paths = (from.to_owned(), to.to_owned());
        self.kept(|kept| kept.cut_off_renames.insert(name.clone(), paths));
        // Without it, the item may keep the name that it has on the way, if the other Machine and
        // this app both stop now.
        self.save()?;
        let operands = operands_to_rename(from, to);
        let answer = session.run(&format!("enter && rename {operands} {name}"))?;
        self.kept(|kept| kept.cut_off_renames.remove(&name));
        if answer.0 == 0 {
            self.follow_rename(from, to);
        }
        self.save_if_possible();
        Ok(answer)
    }

    /// Moves what is known of the item at `from`, so that no copy has to be fetched again.
    fn follow_rename(&self, from: &str, to: &str) {
        let moved = |path: &str| Some(format!("{to}{}", path.strip_prefix(from)?));
        self.kept(|kept| {
            let within = |path: &String| is_within(path, from);
            if let Some(listing) = &mut kept.listing {
                for folder in listing.folders.iter_mut().filter(|path| within(path)) {
                    *folder = moved(folder).unwrap_or_default();
                }
                for files in [&mut listing.files, &mut listing.unlisted] {
                    let old: Vec<_> = files.extract_if(.., |path, _| within(path)).collect();
                    let new = old.into_iter();
                    files.extend(new.filter_map(|(path, stamp)| Some((moved(&path)?, stamp))));
                }
            }
            let copies: Vec<_> = kept.copies.extract_if(.., |path, _| within(path)).collect();
            for (path, stamp) in copies {
                let Some(new) = moved(&path) else {
                    continue;
                };
                // One that cannot move is fetched again.
                if self.move_copy(&path, &new).is_ok() {
                    kept.copies.insert(new, stamp);
                }
            }
        });
    }

    fn move_copy(&self, from: &str, to: &str) -> io::Result<()> {
        let (old, new) = (self.copy(from), self.copy(to));
        if let Some(folder) = new.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::rename(&old, new)?;
        if let Some(folder) = old.parent() {
            // It takes space at most.
            let _ = fs::remove_dir_all(folder);
        }
        Ok(())
    }

    /// Deletes the item at `path` for good. The `path` leads to something within the Vault. The error
    /// is as for `Vault::delete`.
    pub fn delete(&self, path: &str) -> io::Result<()> {
        let (folder, name) = match path.rsplit_once('/') {
            Some((folder, name)) => (format!("./{folder}"), name),
            None => (".".into(), path),
        };
        let request = format!("enter && delete {} {}", quote(&folder), quote(name));
        let status = self.once(|session, rules| {
            let (status, _) = session.run_long(&request)?;
            if status == 0 {
                self.kept(|kept| {
                    if let Some(listing) = &mut kept.listing {
                        listing.folders.retain(|folder| !is_within(folder, path));
                        listing.files.retain(|file, _| !is_within(file, path));
                        listing.unlisted.retain(|file, _| !is_within(file, path));
                    }
                });
            }
            match self.look(session, rules) {
                Err(error) if status != 0 && Problem::of(&error).is_some() => Err(error),
                _ => Ok(status),
            }
        })?;
        match status {
            0 => Ok(()),
            GONE => Err(refusal(MISSING, path)),
            REFUSED => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                tr(
                    format!(
                        "{} did not delete all of “{path}”. You may lack the permission.",
                        self.place.host
                    ),
                    format!(
                        "{}에서 “{path}”를 다 지우지 못했습니다. 권한이 없을 수 있습니다.",
                        self.place.host
                    ),
                ),
            )),
            OUTSIDE => Err(io::Error::other(tr(
                format!("“{path}” leads out of the vault, so it was left as it is."),
                format!("“{path}”는 Vault 밖으로 이어져 그대로 두었습니다."),
            ))),
            status => Err(io::Error::other(folder_refusal(status, &self.place))),
        }
    }

    /// Why nothing got the name `path`, if so.
    fn check_created(&self, status: u8, path: &str) -> Result<(), CreateError> {
        let host = &self.place.host;
        Err(match status {
            0 => return Ok(()),
            TAKEN => CreateError::Exists,
            INSIDE => CreateError::Inside,
            GONE => refusal(MISSING, path).into(),
            REFUSED => CreateError::Failed(io::Error::new(
                io::ErrorKind::PermissionDenied,
                tr(
                    format!("{host} does not let you change the folder of “{path}”."),
                    format!("{host}에서 “{path}”의 폴더를 바꿀 권한이 없습니다."),
                ),
            )),
            OTHER_DISK => CreateError::Failed(io::Error::new(
                io::ErrorKind::CrossesDevices,
                tr(
                    format!("“{path}” is on another disk of {host}."),
                    format!("“{path}”는 {host}의 다른 디스크에 있습니다."),
                ),
            )),
            NOT_WRITTEN => CreateError::Failed(self.not_written(path)),
            _ => folder_refusal(status, &self.place).into(),
        })
    }

    fn not_written(&self, path: &str) -> io::Error {
        let host = &self.place.host;
        io::Error::other(tr(
            format!("{host} did not write “{path}”. It may lack the permission or the space."),
            format!("{host}에서 “{path}”를 쓰지 못했습니다. 권한이나 공간이 없을 수 있습니다."),
        ))
    }

    /// Replaces the file at `path` by `text`, but only while it holds `base`. The texts go first, to
    /// the memory of the shell. The file changes in one request, which the shell runs only once it has
    /// all of it, so that a part of one does nothing. When the connection is lost, the `Problem`
    /// leaves open whether that was before or after.
    pub fn replace(&self, path: &str, base: &str, text: &str) -> Result<(), SaveError> {
        self.write(path, text, &[text, base], |name, prints| {
            format!(
                "begin {file} {name} && {} >\"$new\" && {} >\"$old\" && set -- && commit {} {}",
                prints[0],
                prints[1],
                text.len(),
                base.len(),
                file = operand_file(path),
            )
        })
    }

    /// Like `replace`, for a file that is not there, whose folders are created too.
    pub fn restore(&self, path: &str, text: &str) -> Result<(), SaveError> {
        self.write(path, text, &[text], |name, prints| {
            format!(
                "begin_new {} {name} && {} >\"$new\" && set -- && commit_new {}",
                operand_file(path),
                prints[0],
                text.len(),
            )
        })
    }

    /// Has the other Machine do what `request` gives for a new name and the commands that print the
    /// `sent` texts. Then the copy is what the file at `path` holds, which is the `text` when that
    /// worked.
    fn write(
        &self,
        path: &str,
        text: &str,
        sent: &[&str],
        request: impl Fn(&str, &[String]) -> String,
    ) -> Result<(), SaveError> {
        let status = self.connected(false, |session, _| {
            let prints = session.send(sent)?;
            let name = temporary_name();
            self.kept(|kept| kept.cut_off.insert(name.clone(), path.into()));
            // Without it, what is left stays there if the connection and this app both end now.
            let _ = self.save();
            session.ask(&format!(
                "enter && {{ {}; end $?\n}}",
                request(&name, &prints)
            ));
            let mut stamp = Vec::new();
            let status = session.answer(&mut stamp)?;
            self.kept(|kept| kept.cut_off.remove(&name));
            match status {
                0 => {
                    let stamp = stamp_in(&stamp);
                    self.put(path, |copy| copy.write_all(text.as_bytes()).map(|()| 0))
                        .map_err(|error| self.no_copy(path, &error))?;
                    self.kept(|kept| kept.copies.insert(path.into(), stamp.unwrap_or_default()));
                    self.save_if_possible();
                }
                CHANGED => self.look_at(session, path)?,
                _ => {}
            }
            Ok(status)
        });
        match status? {
            0 => Ok(()),
            CHANGED => Err(SaveError::Changed),
            NOT_WRITTEN => Err(self.not_written(path).into()),
            status => Err(folder_refusal(status, &self.place).into()),
        }
    }

    /// The file at `path` was saved, but the `error` kept its copy as it was.
    fn no_copy(&self, path: &str, error: &io::Error) -> io::Error {
        let host = &self.place.host;
        io::Error::other(tr(
            format!(
                "“{path}” was saved on {host}, but its copy on this computer was not updated: \
                 {error}"
            ),
            format!(
                "“{path}”를 {host}에는 저장했지만 이 컴퓨터의 복사본을 갱신하지 못했습니다: {error}"
            ),
        ))
    }

    /// Finds out what became of the one file at `path`.
    fn look_at(&self, session: &mut Session, path: &str) -> io::Result<()> {
        let file = operand_file(path);
        session.ask(&stamp_of(path));
        session.ask(&format!("enter && get {file}"));
        let mut stamp = Vec::new();
        session.answer(&mut stamp)?;
        let stamp = stamp_in(&stamp);
        let status = self.receive(session, path)?;
        self.kept(|kept| {
            let stamp = stamp.filter(|_| status != MISSING);
            if let Some(listing) = &mut kept.listing {
                let files = if listing.files.contains_key(path) {
                    &mut listing.files
                } else {
                    // The next look tells whether it belongs to the others.
                    &mut listing.unlisted
                };
                match &stamp {
                    Some(stamp) => files.insert(path.into(), stamp.clone()),
                    None => files.remove(path),
                };
            }
            if status == 0 {
                kept.copies.insert(path.into(), stamp.unwrap_or_default());
                kept.refused.remove(path);
            } else {
                kept.copies.remove(path);
                kept.refused.insert(path.into(), status);
            }
        });
        self.save()
    }

    /// Puts the answer to a `get` in place of the copy of the file at `path`, at once.
    fn receive(&self, session: &mut Session, path: &str) -> io::Result<u8> {
        self.put(path, |copy| session.answer(copy))
    }

    /// Puts what `write` writes in place of the copy of the file at `path`, at once, if that returns
    /// the status 0.
    fn put(
        &self,
        path: &str,
        write: impl FnOnce(&mut fs::File) -> io::Result<u8>,
    ) -> io::Result<u8> {
        let copy = self.copy(path);
        if let Some(folder) = copy.parent()
            // Not with those above it: they are gone once the Vault was taken off the list.
            && let Err(error) = fs::create_dir(folder)
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error);
        }
        let new = temporary_beside(&copy);
        let mut file = fs::OpenOptions::new();
        file.write(true).create_new(true);
        // Nobody else's to read, and no program should save to it, since that would be lost.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut file, 0o400);
        let received = file
            .open(&new)
            .and_then(|mut file| write(&mut file))
            .and_then(|status| {
                if status == 0 {
                    fs::rename(&new, &copy)?;
                }
                Ok(status)
            });
        if !matches!(received, Ok(0)) {
            // It may not even be there.
            let _ = fs::remove_file(&new);
        }
        received
    }

    /// Where the copy of the Document at `path` is. `None` when it is too long to show. Never waits
    /// for the other Machine once the Vault was seen.
    pub fn document(&self, path: &str) -> io::Result<Option<PathBuf>> {
        enum Known {
            Copied,
            TooLong,
            Refused(u8),
            Nothing,
        }
        let known = self.kept(|kept| {
            let length = kept.stamp(path).and_then(Stamp::length);
            if length.is_some_and(|length| length > MAX_BYTES) {
                Known::TooLong
            } else if kept.copies.contains_key(path) {
                Known::Copied
            } else if kept.listing.is_some() {
                Known::Refused(kept.refused.get(path).copied().unwrap_or(MISSING))
            } else {
                Known::Nothing
            }
        });
        match known {
            Known::Copied => Ok(Some(self.copy(path))),
            Known::TooLong => Ok(None),
            Known::Refused(status) => Err(refusal(status, path)),
            Known::Nothing => self.fetch(path).map(Some),
        }
    }

    /// Where the copy of the file at `path` is, if there is one. It may be too long to show.
    pub fn last_copy(&self, path: &str) -> Option<PathBuf> {
        self.kept(|kept| kept.copies.contains_key(path))
            .then(|| self.copy(path))
    }

    /// Where the copy of the file at `path` is, which is fetched unless it is up to date. While the
    /// other Machine cannot be reached, an older copy will do.
    pub fn fetch(&self, path: &str) -> io::Result<PathBuf> {
        let copy = self.copy(path);
        let current = |kept: &Kept| {
            let stamp = kept.stamp(path);
            stamp.is_some() && kept.copies.get(path) == stamp
        };
        if self.kept(|kept| current(kept)) {
            return Ok(copy);
        }
        let status = self.connected(false, |session, _| {
            if self.kept(|kept| current(kept)) {
                // While this waited for its turn.
                return Ok(0);
            }
            let stamp = self.kept(|kept| kept.stamp(path).cloned());
            session.ask(&format!("enter && get {}", operand_file(path)));
            let status = self.receive(session, path)?;
            self.kept(|kept| {
                if status == 0 {
                    kept.copies.insert(path.into(), stamp.unwrap_or_default());
                } else {
                    kept.copies.remove(path);
                }
            });
            self.save()?;
            Ok(status)
        });
        match status {
            Ok(0) => Ok(copy),
            Ok(status) => Err(refusal(status, path)),
            Err(error)
                if Problem::of(&error).is_some()
                    && self.kept(|kept| kept.copies.contains_key(path)) =>
            {
                Ok(copy)
            }
            Err(error) => Err(error),
        }
    }

    /// Has `work` use the connection, and opens one when there is none. Unless `anew`, not right
    /// after that failed: many images would each wait for it.
    fn connected<T>(
        &self,
        anew: bool,
        work: impl Fn(&mut Session, &mut RuleFiles) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut connection = lock(&self.connection);
        let done = self.work_on(&mut connection, anew, work);
        let reached = !done.as_ref().is_err_and(|it| Problem::of(it).is_some());
        if !self.connected.swap(reached, Ordering::Relaxed) && reached {
            self.reconnected.store(true, Ordering::Relaxed);
        }
        done
    }

    fn work_on<T>(
        &self,
        connection: &mut Connection,
        anew: bool,
        work: impl Fn(&mut Session, &mut RuleFiles) -> io::Result<T>,
    ) -> io::Result<T> {
        let Connection {
            session,
            rules,
            failed,
        } = connection;
        if let Some((when, problem)) = failed
            && !anew
            && when.elapsed() < Duration::from_secs(10)
        {
            return Err(io::Error::other(problem.clone()));
        }
        // One that is open may be dead, as after the computer slept.
        let mut may_be_dead = session.is_some();
        loop {
            let open = match session {
                Some(open) => open,
                None => {
                    let opened = Session::open(&self.place);
                    *failed = opened
                        .as_ref()
                        .err()
                        .and_then(Problem::of)
                        .map(|problem| (Instant::now(), problem.clone()));
                    session.insert(opened?)
                }
            };
            let done = work(open, rules);
            let problem = done.as_ref().err().and_then(Problem::of);
            if problem.is_some() || open.asked > 0 {
                *session = None;
            }
            if problem.is_none() || !may_be_dead {
                return done;
            }
            may_be_dead = false;
        }
    }

    /// Lists what a Vault shows, by the rules of a local one. It asks for the `known` folders at
    /// once, so that one request does when no folder is new.
    fn list(
        &self,
        session: &mut Session,
        rules: &mut RuleFiles,
        known: Vec<String>,
    ) -> io::Result<Listing> {
        let mut seen = Seen::default();
        let mut need = Need::default();
        need.folders.extend(known);
        need.folders.insert(String::new());
        need.files.extend(session.rule_files.iter().cloned());
        need.repositories
            .extend(session.repositories.iter().cloned());
        loop {
            session.ask(&need.request());
            let mut answer = Vec::new();
            let status = session.answer(&mut answer)?;
            if status != 0 {
                return Err(folder_refusal(status, &self.place));
            }
            seen.take(need, &answer);
            need = Need::default();
            let listing = seen.walk(session, rules, &mut need);
            if !need.rules.is_empty() || !need.indexes.is_empty() {
                let rule_files = need.rules.iter().map(|(file, ..)| file);
                for file in rule_files.chain(need.indexes.iter().map(|(file, _)| file)) {
                    session.ask(&format!("get {}", quote(file)));
                }
                for (file, folder, stamp) in std::mem::take(&mut need.rules) {
                    let mut text = Vec::new();
                    // One that cannot be read has no rules, as on this computer.
                    session.answer(&mut text)?;
                    let matcher = Arc::new(matcher(&folder, &text));
                    rules.rules.insert((file, folder), (stamp, matcher));
                }
                for (file, stamp) in std::mem::take(&mut need.indexes) {
                    let mut index = Vec::new();
                    session.answer(&mut index)?;
                    rules.tracked.insert(file, (stamp, tracked(&index)));
                }
            } else if need.is_empty() {
                session.rule_files = seen.files.into_keys().collect();
                session.repositories = seen.repositories.into_keys().collect();
                return Ok(listing);
            }
        }
    }
}

/// Deletes the copies in the folder `copies` of all Vaults but the `listed` ones, given by host and
/// path.
pub fn forget_others<'a>(
    copies: &Path,
    listed: impl Iterator<Item = (&'a str, &'a str)>,
) -> io::Result<()> {
    let listed: BTreeSet<String> = listed
        .map(|(host, path)| hash(&[&id(host, path)]))
        .collect();
    let folders = match fs::read_dir(copies) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        folders => folders?,
    };
    for folder in folders {
        let folder = folder?;
        if !listed.contains(&*folder.file_name().to_string_lossy()) {
            fs::remove_dir_all(folder.path())?;
        }
    }
    Ok(())
}

/// Unlike every path of this computer.
fn id(host: &str, path: &str) -> String {
    format!("ssh://{host}/{path}")
}

impl Kept {
    fn stamp(&self, path: &str) -> Option<&Stamp> {
        let listing = self.listing.as_ref()?;
        listing.files.get(path).or(listing.unlisted.get(path))
    }

    /// Forgets the copies of files that are gone, and returns their paths.
    fn drop_gone(&mut self) -> Vec<String> {
        let Some(Listing {
            files, unlisted, ..
        }) = &self.listing
        else {
            return Vec::new();
        };
        let gone = self
            .copies
            .extract_if(.., |path, stamp| {
                *stamp != Stamp::default()
                    && !files.contains_key(path)
                    && !unlisted.contains_key(path)
            })
            .map(|(path, _)| path);
        gone.collect()
    }
}

impl Listing {
    fn state(&self) -> State {
        let folders = self.folders.iter().map(|path| (path, true));
        let documents = self
            .files
            .keys()
            .filter(|path| is_document(Path::new(path)));
        let entries = folders.chain(documents.map(|path| (path, false)));
        let entries = entries.map(|(path, folder)| Entry {
            path: path.clone(),
            folder,
        });
        let mut state = State {
            entries: entries.collect(),
            files: self.files.clone(),
            unlisted: self.unlisted.clone(),
        };
        // Sorts them.
        add_documents(&mut state.entries, Vec::new());
        state
    }
}

/// What to ask of the other Machine.
#[derive(Default)]
struct Need {
    /// Paths in the Vault. That itself is empty.
    folders: BTreeSet<String>,
    /// Files with rules outside the Vault, by their full paths, and `.git` beside them. Also those in it
    /// that git tracks and that a look at the folders did not find.
    files: BTreeSet<String>,
    /// Folders with a `.git`, by their full paths.
    repositories: BTreeSet<String>,
    /// The files with rules to read, the folders they are for, and their stamps.
    rules: Vec<(String, String, Stamp)>,
    /// The indexes to read, and their stamps.
    indexes: Vec<(String, Stamp)>,
}

/// What the other Machine told of the Vault in one look.
#[derive(Default)]
struct Seen {
    /// The full path of the Vault.
    top: String,
    folders: HashMap<String, Folder>,
    files: BTreeMap<String, Option<Stamp>>,
    repositories: BTreeMap<String, Repository>,
}

/// The files of a repository that no look at a folder finds, by their full paths.
#[derive(Default)]
struct Repository {
    /// With the rules that are not in the repository.
    excluded: Option<(String, Stamp)>,
    index: Option<(String, Stamp)>,
}

#[derive(Default)]
struct Folder {
    git: bool,
    ignore: Option<Stamp>,
    folders: Vec<String>,
    files: Vec<(String, Stamp)>,
}

impl Need {
    fn is_empty(&self) -> bool {
        self.folders.is_empty() && self.files.is_empty() && self.repositories.is_empty()
    }

    fn request(&self) -> String {
        /// So that no command gets more than every system takes.
        const AT_ONCE: usize = 50;
        let folders: Vec<_> = self.folders.iter().map(|path| operand(path)).collect();
        let files = Vec::from_iter(self.files.iter().cloned());
        let repositories = Vec::from_iter(self.repositories.iter().cloned());
        let mut request = String::from("enter && { pwd -P\n");
        for (command, paths) in [
            ("look", folders),
            ("each", files),
            ("outside", repositories),
        ] {
            for paths in paths.chunks(AT_ONCE) {
                let paths: Vec<_> = paths.iter().map(|path| quote(path)).collect();
                request += &format!("{command} {}\n", paths.join(" "));
            }
        }
        request + ":\n}"
    }
}

/// A folder of the Vault for `find`, which then does not list the folder itself.
fn operand(folder: &str) -> String {
    if folder.is_empty() {
        "./.".into()
    } else {
        format!("./{folder}/.")
    }
}

impl Seen {
    /// Adds the `answer` to the request for what was in `need`: the full path of the Vault, then
    /// records that each start with `//`, which no path holds.
    fn take(&mut self, need: Need, answer: &[u8]) {
        let asked: HashMap<String, String> = need
            .folders
            .into_iter()
            .map(|folder| (operand(&folder), folder))
            .collect();
        // Also those of which nothing is told: they are empty or cannot be read.
        for folder in asked.values() {
            self.folders.entry(folder.clone()).or_default();
        }
        self.files
            .extend(need.files.into_iter().map(|file| (file, None)));
        self.repositories.extend(
            need.repositories
                .into_iter()
                .map(|path| (path, Repository::default())),
        );
        let mut repository = None;
        for (ix, record) in split(answer, b"//").enumerate() {
            // A name that is no Unicode is left out, as on this computer.
            let Ok(record) = str::from_utf8(record) else {
                continue;
            };
            if ix == 0 {
                self.top = record.strip_suffix('\n').unwrap_or(record).into();
                continue;
            }
            let record = record.strip_suffix("|\n");
            let Some((kind, path)) = record.and_then(|record| record.split_once('/')) else {
                continue;
            };
            let Some((tag, stamp)) = kind.split_at_checked(1) else {
                continue;
            };
            let regular = stamp.contains("egular");
            let stamp = Stamp::from(stamp.to_owned());
            match tag {
                "a" => {
                    let path = &format!("/{path}");
                    if let Some((of, repository)) = repository.take() {
                        let repository: &mut Repository =
                            self.repositories.entry(repository).or_default();
                        let file = Some((path.clone(), stamp));
                        if of == "i" {
                            repository.index = file;
                        } else {
                            repository.excluded = file;
                        }
                    } else if let Some(file) = self.files.get_mut(path) {
                        *file = Some(stamp);
                    }
                }
                "i" | "x" => repository = Some((tag, format!("/{path}"))),
                _ => {
                    let Some((parent, name)) = path.rsplit_once('/') else {
                        continue;
                    };
                    let parent = asked.get(parent);
                    let Some(folder) = parent.and_then(|it| self.folders.get_mut(it)) else {
                        continue;
                    };
                    match name {
                        ".git" => folder.git = true,
                        ".gitignore" => folder.ignore = regular.then_some(stamp),
                        _ if tag == "d" => folder.folders.push(name.into()),
                        // Not the folder that a symlink leads to.
                        _ if regular => folder.files.push((name.into(), stamp)),
                        _ => {}
                    }
                }
            }
        }
    }

    /// The Vault as far as it was seen. What it takes to go on is in `need`.
    fn walk(&self, session: &Session, known: &RuleFiles, need: &mut Need) -> Listing {
        let mut listing = Listing::default();
        let mut above: Vec<&str> = Vec::new();
        let mut at = &*self.top;
        while let Some((parent, _)) = at.rsplit_once('/').filter(|_| at != "/") {
            at = if parent.is_empty() { "/" } else { parent };
            above.push(at);
        }
        need.files.insert(session.global.clone());
        for folder in &above {
            let files = [".git", ".gitignore"].map(|name| join(folder, name));
            need.files.extend(files);
        }
        need.files.retain(|file| !self.files.contains_key(file));
        if !need.files.is_empty() {
            return listing;
        }

        let mut reader = RuleReader {
            seen: self,
            known,
            global: &session.global,
            need,
        };
        let mut rules = None;
        for folder in above.iter().rev() {
            let stamp = |name| self.files.get(&join(folder, name)).and_then(Option::as_ref);
            let git = stamp(".git").is_some();
            match reader.rules(&rules, folder, stamp(".gitignore"), git) {
                Some(found) => rules = found,
                None => return listing,
            }
        }
        let mut left = vec![(String::new(), rules)];
        while let Some((path, above)) = left.pop() {
            let Some(folder) = self.folders.get(&path) else {
                reader.need.folders.insert(path);
                continue;
            };
            let full = if path.is_empty() {
                self.top.clone()
            } else {
                join(&self.top, &path)
            };
            let Some(rules) = reader.rules(&above, &full, folder.ignore.as_ref(), folder.git)
            else {
                continue;
            };
            let shown = |name: &str, folder: bool| {
                let rules = rules.as_ref();
                !rules.is_some_and(|rules| rules.ignore(&join(&full, name), folder))
            };
            let within = |name: &str| {
                if path.is_empty() {
                    name.to_owned()
                } else {
                    format!("{path}/{name}")
                }
            };
            for (name, stamp) in &folder.files {
                if shown(name, false) {
                    listing.files.insert(within(name), stamp.clone());
                }
            }
            for name in &folder.folders {
                if shown(name, true) {
                    listing.folders.push(within(name));
                    left.push((within(name), rules.clone()));
                }
            }
        }
        if need.is_empty() && need.rules.is_empty() {
            let above = above.into_iter();
            let above = above.filter(|folder| {
                let git = self.files.get(&join(folder, ".git"));
                git.is_some_and(Option::is_some)
            });
            self.add_tracked(&mut listing, above.take(1), known, need);
        }
        listing.folders.sort();
        listing
    }

    /// Adds the files that git tracks and so does not ignore, whatever the rules say. The repository
    /// `above` is the one that the Vault is in, unless it is one itself.
    fn add_tracked<'a>(
        &self,
        listing: &mut Listing,
        above: impl Iterator<Item = &'a str>,
        known: &RuleFiles,
        need: &mut Need,
    ) {
        /// In bytes. One of a repository so large would take long at each commit.
        const LONGEST: u64 = 8 * 1024 * 1024;
        let is_repository = |path: &&str| self.folders.get(*path).is_some_and(|it| it.git);
        let own = Some("").filter(is_repository);
        let below = listing.folders.iter().map(String::as_str);
        let within = own.into_iter().chain(below.filter(is_repository));
        let within = within.map(|path| join(&self.top, path).trim_end_matches('/').to_owned());
        let above = above.filter(|_| own.is_none()).map(str::to_owned);
        let mut found = Vec::new();
        for repository in above.chain(within) {
            let index = self.repositories.get(&repository);
            let Some((file, stamp)) = index.and_then(|it| it.index.as_ref()) else {
                continue;
            };
            if stamp.length().is_none_or(|length| length > LONGEST) {
                continue;
            }
            let Some((_, tracked)) = known.tracked.get(file).filter(|(read, _)| read == stamp)
            else {
                need.indexes.push((file.clone(), stamp.clone()));
                continue;
            };
            let top = join(&self.top, "");
            for path in tracked {
                let full = join(&repository, path);
                let Some(path) = full.strip_prefix(&top) else {
                    continue;
                };
                if listing.files.contains_key(path) {
                    continue;
                }
                match self.files.get(&full) {
                    None => {
                        need.files.insert(full);
                    }
                    Some(Some(stamp)) if stamp.is_of_file() => {
                        found.push(path.to_owned());
                    }
                    Some(_) => {}
                }
            }
        }
        for path in without_known(found, listing.files.keys()) {
            let Some(Some(stamp)) = self.files.get(&join(&self.top, &path)) else {
                continue;
            };
            for (slash, _) in path.match_indices('/') {
                let folder = &path[..slash];
                if !listing.folders.iter().any(|known| known == folder) {
                    listing.folders.push(folder.into());
                }
            }
            listing.files.insert(path, stamp.clone());
        }
    }
}

/// Puts together the rules for each folder.
struct RuleReader<'a> {
    seen: &'a Seen,
    known: &'a RuleFiles,
    /// The file with the rules for all repositories of the user.
    global: &'a str,
    need: &'a mut Need,
}

/// `None` where there are none.
type FolderRules = Option<Rc<Rules>>;

impl RuleReader<'_> {
    /// The rules in the `folder`, given those `above`, the stamp of its `.gitignore`, and whether
    /// it is a repository. `None` when something has to be read before.
    fn rules(
        &mut self,
        above: &FolderRules,
        folder: &str,
        ignore: Option<&Stamp>,
        repository: bool,
    ) -> Option<FolderRules> {
        if ignore.is_none() && !repository {
            return Some(above.clone());
        }
        let own = ignore.map(|stamp| self.read(&join(folder, ".gitignore"), folder, stamp));
        let repository = repository.then(|| {
            let seen = self.seen;
            let Some(excluded) = seen.repositories.get(folder) else {
                self.need.repositories.insert(folder.into());
                return None;
            };
            let excluded = excluded.excluded.as_ref();
            let excluded = excluded.map(|(file, stamp)| (&**file, stamp));
            let global = seen.files.get(self.global).and_then(Option::as_ref);
            let global = global.map(|stamp| (self.global, stamp));
            let files = excluded.into_iter().chain(global);
            let read: Vec<_> = files
                .map(|(file, stamp)| self.read(file, folder, stamp))
                .collect();
            read.into_iter().collect::<Option<Vec<_>>>()
        });
        let rules = Rules {
            parent: above.clone(),
            own: match own {
                Some(own) => Some(own?),
                None => None,
            },
            repository: match repository {
                Some(repository) => Some(repository?),
                None => None,
            },
        };
        Some(Some(Rc::new(rules)))
    }

    fn read(&mut self, file: &str, folder: &str, stamp: &Stamp) -> Option<Arc<Gitignore>> {
        let key = (file.to_owned(), folder.to_owned());
        match self.known.rules.get(&key) {
            Some((read, rules)) if read == stamp => Some(rules.clone()),
            _ => {
                self.need.rules.push((key.0, key.1, stamp.clone()));
                None
            }
        }
    }
}

/// The rules of git that hold in a folder, besides those of the folders above.
struct Rules {
    parent: Option<Rc<Rules>>,
    /// Those of its `.gitignore`.
    own: Option<Arc<Gitignore>>,
    /// Where it is a repository, those for all of it, the more important first.
    repository: Option<Vec<Arc<Gitignore>>>,
}

impl Rules {
    fn ignore(&self, path: &str, folder: bool) -> bool {
        let verdict = |rules: &Arc<Gitignore>| match rules.matched(path, folder) {
            Match::None => None,
            Match::Ignore(_) => Some(true),
            Match::Whitelist(_) => Some(false),
        };
        let mut found = None;
        let mut at = Some(self);
        while let Some(rules) = at {
            found = found.or_else(|| rules.own.as_ref().and_then(verdict));
            if let Some(others) = &rules.repository {
                return found
                    .or_else(|| others.iter().find_map(verdict))
                    .unwrap_or(false);
            }
            at = rules.parent.as_deref();
        }
        // In no repository.
        false
    }
}

/// The rules for the `folder` in the `text`.
fn matcher(folder: &str, text: &[u8]) -> Gitignore {
    let mut rules = GitignoreBuilder::new(folder);
    let text = String::from_utf8_lossy(text);
    for line in text.trim_start_matches('\u{feff}').lines() {
        // A line that means nothing is skipped, as git does.
        let _ = rules.add_line(None, line);
    }
    rules.build().unwrap_or_else(|_| Gitignore::empty())
}

fn join(folder: &str, name: &str) -> String {
    format!("{}/{name}", folder.trim_end_matches('/'))
}

fn split<'a>(text: &'a [u8], by: &'a [u8]) -> impl Iterator<Item = &'a [u8]> {
    let mut left = Some(text);
    std::iter::from_fn(move || {
        let text = left?;
        let Some(at) = find(text, by) else {
            left = None;
            return Some(text);
        };
        left = Some(&text[at + by.len()..]);
        Some(&text[..at])
    })
}

fn find(text: &[u8], part: &[u8]) -> Option<usize> {
    text.windows(part.len()).position(|window| window == part)
}

/// One word of a POSIX shell command, taken literally.
fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

/// Asks for the stamp of the file at `path` in the Vault.
fn stamp_of(path: &str) -> String {
    format!("enter && each \"$PWD\"/{}", operand_file(path))
}

/// The stamp in what `each` printed of one file.
fn stamp_in(record: &[u8]) -> Option<Stamp> {
    let record = String::from_utf8_lossy(record);
    let (stamp, _) = record.strip_prefix("//a")?.split_once('/')?;
    Some(stamp.to_owned().into())
}

/// The file at `path` in the Vault, for a function in `remote.sh`.
fn operand_file(path: &str) -> String {
    quote(&format!("./{path}"))
}

/// What the functions in `remote.sh` take of a rename.
fn operands_to_rename(from: &str, to: &str) -> String {
    let alike = if comparable(from) == comparable(to) {
        "alike"
    } else {
        "different"
    };
    format!("{} {} {alike}", operand_file(from), operand_file(to))
}

/// How many folders a request said that it created.
fn count(printed: &str) -> usize {
    printed.parse().unwrap_or(0)
}

/// A hidden name on the other Machine, without its end.
fn temporary_name() -> String {
    format!(".markcenter-{:016x}", random())
}

/// The `text` in parts. Where `printf` is a program of its own, no system takes much more at once.
fn parts(text: &str) -> impl Iterator<Item = &str> {
    const LONGEST: usize = 64 * 1024;
    let mut left = text;
    iter::from_fn(move || {
        let (part, rest) = left.split_at(left.floor_char_boundary(LONGEST));
        left = rest;
        (!part.is_empty()).then_some(part)
    })
}

/// Why the file at `path` was not copied.
fn refusal(status: u8, path: &str) -> io::Error {
    match status {
        MISSING => io::Error::new(
            io::ErrorKind::NotFound,
            tr(
                format!("“{path}” is not there."),
                format!("“{path}”가 없습니다."),
            ),
        ),
        NOT_A_FILE => io::Error::other(tr(
            format!("“{path}” is no file. Of another machine, only files can be opened."),
            format!("“{path}”는 파일이 아닙니다. 다른 컴퓨터에서는 파일만 열 수 있습니다."),
        )),
        _ => io::Error::new(
            io::ErrorKind::PermissionDenied,
            tr(
                format!("The other machine does not let you read “{path}”."),
                format!("다른 컴퓨터에서 “{path}”를 읽을 권한이 없습니다."),
            ),
        ),
    }
}

/// Why the folder of the Vault was not listed.
fn folder_refusal(status: u8, place: &Place) -> io::Error {
    let Place { host, path, .. } = place;
    match status {
        MISSING => io::Error::new(
            io::ErrorKind::NotFound,
            tr(
                format!("{host} has no folder {path}."),
                format!("{host}에 {path} 폴더가 없습니다."),
            ),
        ),
        NOT_A_FILE => io::Error::new(
            io::ErrorKind::NotADirectory,
            tr(
                format!("{path} on {host} is no folder."),
                format!("{host}의 {path}는 폴더가 아닙니다."),
            ),
        ),
        DENIED => io::Error::new(
            io::ErrorKind::PermissionDenied,
            tr(
                format!("{host} does not let you read {path}."),
                format!("{host}의 {path}를 읽을 권한이 없습니다."),
            ),
        ),
        _ => io::Error::other(format!("{host}: {path}: {status}")),
    }
}

/// Why the other Machine could not be used.
#[derive(Clone, Debug)]
pub struct Problem {
    pub kind: ProblemKind,
    host: String,
    /// What `ssh` or the system said.
    said: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProblemKind {
    NoSsh,
    HostKey,
    Authentication,
    Unreachable,
    /// It lets the user in, but has no shell or lacks a command.
    Unusable,
    Lost,
    Silent,
}

impl Problem {
    /// That behind an `error`, if there is one.
    pub fn of(error: &io::Error) -> Option<&Self> {
        error.get_ref()?.downcast_ref()
    }

    /// Whether only the user can mend it. Asking again and again could get the user locked out.
    pub fn lasts(&self) -> bool {
        matches!(
            self.kind,
            ProblemKind::HostKey | ProblemKind::Authentication
        )
    }
}

impl std::error::Error for Problem {}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let host = &self.host;
        let why = match self.kind {
            ProblemKind::NoSsh => tr(
                "The program ssh was not found on this computer. Install OpenSSH.",
                "이 컴퓨터에서 ssh 프로그램을 찾을 수 없습니다. OpenSSH를 설치하세요.",
            )
            .to_owned(),
            ProblemKind::HostKey => tr(
                format!(
                    "The host key of {host} is unknown or has changed. Run ssh {host} in a \
                     terminal once and check the key."
                ),
                format!(
                    "{host}의 호스트 키를 모르거나 키가 바뀌었습니다. 터미널에서 ssh {host}를 한 번 \
                     실행해 키를 확인하세요."
                ),
            ),
            ProblemKind::Authentication => tr(
                format!(
                    "{host} did not let you in. The app never asks for a password: set up a key, \
                     and add one with a passphrase to the SSH agent."
                ),
                format!(
                    "{host}에 로그인하지 못했습니다. 앱은 비밀번호를 묻지 않습니다. SSH 키를 \
                     설정하고, 암호가 있는 키는 SSH agent에 추가하세요."
                ),
            ),
            ProblemKind::Unreachable => tr(
                format!("{host} cannot be reached. Check the network and the host name."),
                format!("{host}에 연결할 수 없습니다. 네트워크와 호스트 이름을 확인하세요."),
            ),
            ProblemKind::Unusable => tr(
                format!("{host} has no POSIX shell, or lacks a command that the app needs."),
                format!("{host}에 POSIX shell이나 앱에 필요한 명령이 없습니다."),
            ),
            ProblemKind::Lost => tr(
                format!("The connection to {host} was lost."),
                format!("{host}와의 연결이 끊겼습니다."),
            ),
            ProblemKind::Silent => tr(
                format!("{host} does not answer."),
                format!("{host}가 응답하지 않습니다."),
            ),
        };
        f.write_str(&why)?;
        if !self.said.is_empty() {
            write!(f, " ({})", self.said)?;
        }
        Ok(())
    }
}

fn random() -> u64 {
    RandomState::new().build_hasher().finish()
}

/// A shell on the other Machine.
struct Session {
    host: String,
    ssh: Child,
    /// Written on a thread of its own: the other Machine may stop reading.
    input: Sender<Vec<u8>>,
    output: Receiver<Vec<u8>>,
    errors: Arc<Mutex<Vec<u8>>>,
    timeout: Duration,
    /// What was received and belongs to no answer yet.
    received: Vec<u8>,
    /// Ends each answer. Random, so that no file holds it.
    end: String,
    /// How many requests have no answer yet.
    asked: usize,
    /// Whether it ever answered.
    works: bool,
    /// The file with the ignore rules for all repositories of the user.
    global: String,
    /// What the last look took besides the folders of the Vault.
    rule_files: Vec<String>,
    repositories: Vec<String>,
}

impl Session {
    fn open(place: &Place) -> io::Result<Self> {
        let mut command = Command::new(&place.ssh);
        // No terminal, and nothing to ask the user.
        command.args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10"]);
        // Notices that the other Machine is gone, also between requests.
        command.args(["-o", "ServerAliveInterval=5", "-o", "ServerAliveCountMax=3"]);
        // What the user configured for sessions in a terminal.
        command.args(["-o", "ClearAllForwardings=yes", "-o", "RemoteCommand=none"]);
        // Every login shell understands this one line.
        command.args(["--", &place.host, "exec sh"]);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(
            &mut command,
            crate::CREATE_NO_WINDOW,
        );
        let mut ssh = command.spawn().map_err(|error| {
            let kind = match error.kind() {
                io::ErrorKind::NotFound => ProblemKind::NoSsh,
                _ => return error,
            };
            io::Error::other(Problem {
                kind,
                host: place.host.clone(),
                said: String::new(),
            })
        })?;
        let (input, requests) = channel::<Vec<u8>>();
        if let Some(mut stdin) = ssh.stdin.take() {
            thread::spawn(move || {
                for request in requests {
                    // The end of the output tells of it.
                    if stdin.write_all(&request).is_err() {
                        break;
                    }
                }
            });
        }
        let (send, output) = sync_channel(64);
        if let Some(stdout) = ssh.stdout.take() {
            thread::spawn(move || drain(stdout, |part| send.send(part.to_vec()).is_ok()));
        }
        let errors = Arc::new(Mutex::new(Vec::new()));
        if let Some(stderr) = ssh.stderr.take() {
            let errors = errors.clone();
            thread::spawn(move || {
                drain(stderr, |part| {
                    let mut errors = lock(&errors);
                    errors.extend_from_slice(part);
                    // The end is what tells.
                    let extra = errors.len().saturating_sub(16 * 1024);
                    errors.drain(..extra);
                    true
                });
            });
        }
        let mut session = Self {
            host: place.host.clone(),
            ssh,
            input,
            output,
            errors,
            timeout: place.timeout,
            received: Vec::new(),
            end: format!("\nmarkcenter-{:016x}{:016x} ", random(), random()),
            asked: 0,
            works: false,
            global: String::new(),
            rule_files: Vec::new(),
            repositories: Vec::new(),
        };
        // Whatever the login shell prints comes before this answer.
        session.ask(":");
        session.answer(&mut io::sink())?;
        let folder = match place.path.strip_prefix('~') {
            // Left for the shell to replace.
            Some(rest) if rest.is_empty() || rest.starts_with('/') => {
                let rest = rest.trim_start_matches('/');
                if rest.is_empty() {
                    "~".into()
                } else {
                    format!("~/{}", quote(rest))
                }
            }
            _ => quote(&place.path),
        };
        session.ask(&format!("vault={folder}\n{SETUP}"));
        let mut global = Vec::new();
        let status = session.answer(&mut global)?;
        if status != 0 {
            let missing = (status == CANNOT_LIST).then_some("find, stat, ls");
            return Err(session.problem(ProblemKind::Unusable, missing.unwrap_or_default()));
        }
        let global = String::from_utf8_lossy(&global);
        session.global = global.strip_suffix('\n').unwrap_or(&global).into();
        Ok(session)
    }

    fn problem(&self, kind: ProblemKind, said: &str) -> io::Error {
        io::Error::other(Problem {
            kind,
            host: self.host.clone(),
            said: said.into(),
        })
    }

    /// Has the shell run the `request`, without waiting. Its `answer` comes after those before.
    fn ask(&mut self, request: &str) {
        let end = self.end.trim();
        let request =
            format!("{{ {request}\n}} </dev/null 2>/dev/null; printf '\\n%s %s\\n' {end} $?\n");
        self.asked += 1;
        // The end of the output tells when it fails.
        let _ = self.input.send(request.into_bytes());
    }

    /// Has the shell run the `request`. Returns its status and what it printed.
    fn run(&mut self, request: &str) -> io::Result<(u8, String)> {
        self.ask(request);
        let mut printed = Vec::new();
        let status = self.answer(&mut printed)?;
        Ok((status, String::from_utf8_lossy(&printed).into_owned()))
    }

    /// Like `run`, for what can take long without a word. `ssh` notices a lost connection long before.
    fn run_long(&mut self, request: &str) -> io::Result<(u8, String)> {
        let usual = self.timeout;
        self.timeout = usual * 20;
        let answer = self.run(request);
        self.timeout = usual;
        answer
    }

    /// Gives the shell the `texts` as its parameters, and returns for each a command that prints it.
    /// Each part has an answer of its own, so that a shell that hangs is told from a slow connection.
    fn send(&mut self, texts: &[&str]) -> io::Result<Vec<String>> {
        self.ask("set --");
        let mut sent = 0;
        let mut prints = Vec::new();
        for text in texts {
            let mut print = String::from("{ :");
            for part in parts(text) {
                self.ask(&format!("set -- \"$@\" {}", quote(part)));
                sent += 1;
                print += &format!(" && printf %s \"${{{sent}}}\"");
            }
            prints.push(print + "; }");
        }
        for _ in 0..=sent {
            self.answer(&mut io::sink())?;
        }
        Ok(prints)
    }

    /// Writes what the oldest open request printed `into` something. Returns its status.
    fn answer(&mut self, into: &mut dyn Write) -> io::Result<u8> {
        loop {
            let end = self.end.as_bytes();
            if let Some(at) = find(&self.received, end) {
                let status = &self.received[at + end.len()..];
                if let Some(length) = status.iter().position(|byte| *byte == b'\n') {
                    let status = str::from_utf8(&status[..length]).ok();
                    let Some(status) = status.and_then(|status| status.parse().ok()) else {
                        // The shell got only a part of what prints it.
                        return Err(self.problem(ProblemKind::Lost, ""));
                    };
                    into.write_all(&self.received[..at])?;
                    self.received.drain(..at + end.len() + length + 1);
                    self.asked -= 1;
                    self.works = true;
                    return Ok(status);
                }
                into.write_all(&self.received[..at])?;
                self.received.drain(..at);
            } else {
                // All but what may be the start of the end.
                let sure = self.received.len().saturating_sub(end.len());
                into.write_all(&self.received[..sure])?;
                self.received.drain(..sure);
            }
            match self.output.recv_timeout(self.timeout) {
                Ok(part) => self.received.extend(part),
                Err(RecvTimeoutError::Timeout) => {
                    return Err(self.problem(ProblemKind::Silent, ""));
                }
                Err(RecvTimeoutError::Disconnected) => return Err(self.ended()),
            }
        }
    }

    /// Why there is no more output.
    fn ended(&mut self) -> io::Error {
        let until = Instant::now() + Duration::from_secs(2);
        let status = loop {
            match self.ssh.try_wait() {
                Ok(None) if Instant::now() < until => thread::sleep(Duration::from_millis(10)),
                Ok(status) => break status.and_then(|status| status.code()),
                Err(_) => break None,
            }
        };
        // For the thread that reads them.
        thread::sleep(Duration::from_millis(50));
        let errors = lock(&self.errors).clone();
        let errors = String::from_utf8_lossy(&errors);
        let lines: Vec<String> = errors
            .lines()
            .map(|line| line.chars().filter(|c| !c.is_control()).collect())
            .filter(|line: &String| !line.trim().is_empty())
            .collect();
        let said = lines[lines.len().saturating_sub(3)..].join(" ");
        let kind = if self.works {
            ProblemKind::Lost
        } else if status != Some(255) {
            ProblemKind::Unusable
        } else if errors.contains("Host key verification failed") {
            ProblemKind::HostKey
        } else if errors.contains("Permission denied (")
            || errors.contains("Too many authentication failures")
        {
            ProblemKind::Authentication
        } else {
            ProblemKind::Unreachable
        };
        self.problem(kind, &said)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // It may have ended by itself.
        let _ = self.ssh.kill();
        let _ = self.ssh.wait();
    }
}

/// Gives all that is read from the `pipe` to `take`, until that has enough.
fn drain(mut pipe: impl Read, mut take: impl FnMut(&[u8]) -> bool) {
    let mut part = vec![0; 64 * 1024];
    loop {
        match pipe.read(&mut part) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Ok(length) if length > 0 && take(&part[..length]) => {}
            _ => return,
        }
    }
}

/// Creates a folder that only the user can look into, with those above it.
fn create_private(folder: &Path) -> io::Result<()> {
    let mut create = fs::DirBuilder::new();
    create.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut create, 0o700);
    create.create(folder)
}
