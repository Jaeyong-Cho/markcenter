//! Tells what other programs change in a Vault. Independent of GPUI.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use notify::{Config, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

use crate::remote::Problem;
use crate::vault::{Entry, Stamp, State, Vault};

/// How long nothing happens before the Vault is looked at: programs save in several steps.
const PAUSE: Duration = Duration::from_millis(100);
/// How long a program that never pauses can put that off.
const LONGEST_WAIT: Duration = Duration::from_secs(1);
/// How often to look where the system does not tell of changes, as on another Machine and on some
/// network drives.
const POLL: Duration = Duration::from_secs(5);
/// The same after another Machine refused the user, which may lock out who tries too often.
const LONG_POLL: Duration = Duration::from_secs(60);

/// What changed since the last report. The first one holds everything.
///
/// The saves of the app are in it too. Whether something is new to a Document that is open shows
/// only its text.
#[derive(Debug, PartialEq, Eq)]
pub struct Changes {
    /// As `Vault::entries` gives them, when any came or went.
    pub entries: Option<Vec<Entry>>,
    /// The files that came, went or were written, Documents or not. Their paths are as
    /// `Entry::path` is, in order.
    pub files: Vec<String>,
    /// The same of the Documents that the app opened although the Vault does not list them.
    pub unlisted: Vec<String>,
}

/// Keeps the reports coming as long as it is there.
pub struct Watch(Sender<Message>);

enum Message {
    /// Something happened at these paths, seen from the folder of the Vault.
    Touched(Vec<PathBuf>),
    /// Look at the Vault now.
    Check,
    Stop,
}

impl Watch {
    /// Looks for changes at once, for those that the system does not tell of.
    pub fn check(&self) {
        // Fails only when `report` panicked.
        let _ = self.0.send(Message::Check);
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.0.send(Message::Stop);
    }
}

/// Gives every change in the `vault` to `report`, on a thread of its own. An error says that the
/// Vault cannot be read. After one, the next report holds everything again.
///
/// One on another Machine is first reported as it was last seen. Once it is reached, for the first
/// time or again, a report holds what changed meanwhile, or nothing.
pub fn watch(vault: Vault, report: impl FnMut(io::Result<Changes>) + Send + 'static) -> Watch {
    let (send, messages) = channel();
    let watch = Watch(send.clone());
    thread::spawn(move || run(&vault, &send, &messages, report));
    watch
}

fn run(
    vault: &Vault,
    send: &Sender<Message>,
    messages: &Receiver<Message>,
    mut report: impl FnMut(io::Result<Changes>),
) {
    let mut system = None;
    // `None` as long as nothing was reported, or only an error.
    let mut last = vault.last_state();
    if let Some(last) = &last {
        report(Ok(changes(None, last)));
    }
    let mut failed = None;
    let mut cleaned = false;
    loop {
        // Before the look, so that nothing falls in between.
        if system.is_none()
            && let Some(folder) = vault.watchable()
        {
            system = notify_of(folder, send.clone()).ok();
        }
        let mut pause = POLL;
        match vault.state() {
            Ok(state) => {
                let mended = failed.take().is_some() | vault.take_reconnected();
                let changes = changes(last.as_ref(), &state);
                let news = mended
                    || last.is_none()
                    || changes.entries.is_some()
                    || !changes.files.is_empty()
                    || !changes.unlisted.is_empty();
                if !cleaned {
                    vault.clean(&state);
                    cleaned = true;
                }
                last = Some(state);
                if news {
                    report(Ok(changes));
                }
            }
            Err(error) => {
                // It may stay with a folder that is gone when there is a new one.
                system = None;
                if vault.watchable().is_some() {
                    last = None;
                }
                if Problem::of(&error).is_some_and(Problem::lasts) {
                    pause = LONG_POLL;
                }
                let why = error.to_string();
                if failed.as_ref() != Some(&why) {
                    report(Err(error));
                }
                failed = Some(why);
            }
        }
        let poll = system.is_none().then_some(pause);
        if !wait(messages, vault, last.as_ref(), poll) {
            return;
        }
    }
}

/// Waits until it is time to look at the `vault`, which was in the state `last`, at most for `poll`.
/// `false` when it is time to stop.
fn wait(
    messages: &Receiver<Message>,
    vault: &Vault,
    last: Option<&State>,
    poll: Option<Duration>,
) -> bool {
    let poll_at = poll.map(|poll| Instant::now() + poll);
    loop {
        let message = if let Some(poll_at) = poll_at {
            messages.recv_timeout(poll_at.saturating_duration_since(Instant::now()))
        } else {
            messages.recv().map_err(RecvTimeoutError::from)
        };
        match message {
            Ok(Message::Check) | Err(RecvTimeoutError::Timeout) => return true,
            Ok(Message::Touched(paths)) => {
                if paths.iter().any(|path| concerns(vault, last, path)) {
                    break;
                }
            }
            Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => return false,
        }
    }
    let until = Instant::now() + LONGEST_WAIT;
    while Instant::now() < until {
        match messages.recv_timeout(PAUSE) {
            Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => return false,
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => break,
        }
    }
    true
}

/// Whether what happens at `path` can change what the Vault holds. Spares it a look for each file
/// that a program writes to a folder that git ignores.
fn concerns(vault: &Vault, last: Option<&State>, path: &Path) -> bool {
    let (Some(last), Some(name)) = (last, path.file_name()) else {
        // The Vault itself, or not known yet.
        return true;
    };
    let hidden = name.to_string_lossy().starts_with('.') && name != ".gitignore";
    let folder = path.parent().unwrap_or(Path::new(""));
    let known = || {
        let mut folders = last.entries.iter().filter(|entry| entry.folder);
        folders.any(|entry| Path::new(&entry.path) == folder)
    };
    let opened = || {
        let parts: Vec<_> = path.iter().map(OsStr::to_string_lossy).collect();
        vault.follows(&parts.join("/"))
    };
    !hidden && (folder.as_os_str() == OsStr::new("") || known()) || opened()
}

fn changes(last: Option<&State>, now: &State) -> Changes {
    let Some(last) = last else {
        return Changes {
            entries: Some(now.entries.clone()),
            files: now.files.keys().cloned().collect(),
            unlisted: now.unlisted.keys().cloned().collect(),
        };
    };
    Changes {
        entries: (last.entries != now.entries).then(|| now.entries.clone()),
        files: changed(&last.files, &now.files),
        unlisted: changed(&last.unlisted, &now.unlisted),
    }
}

fn changed(last: &BTreeMap<String, Stamp>, now: &BTreeMap<String, Stamp>) -> Vec<String> {
    let files: BTreeSet<&String> = last.keys().chain(now.keys()).collect();
    let files = files
        .into_iter()
        .filter(|file| last.get(*file) != now.get(*file));
    files.cloned().collect()
}

/// Has the system tell of what happens in the `folder`, until the result is dropped.
fn notify_of(folder: &Path, send: Sender<Message>) -> notify::Result<RecommendedWatcher> {
    // As the system calls it.
    let folder = folder.canonicalize()?;
    let root = folder.clone();
    let tell = move |event: notify::Result<notify::Event>| {
        let message = match event {
            // The app reads files itself.
            Ok(event) if matches!(event.kind, EventKind::Access(_)) => return,
            Ok(event) if !event.need_rescan() => {
                let within = |path: &PathBuf| Some(path.strip_prefix(&root).ok()?.to_owned());
                Message::Touched(event.paths.iter().filter_map(within).collect())
            }
            // Some were lost.
            _ => Message::Check,
        };
        // Fails only once nobody watches any more.
        let _ = send.send(message);
    };
    // The Vault does not follow them either.
    let config = Config::default().with_follow_symlinks(false);
    let mut watcher = RecommendedWatcher::new(tell, config)?;
    watcher.watch(&folder, RecursiveMode::Recursive)?;
    Ok(watcher)
}
