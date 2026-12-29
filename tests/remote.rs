//! What is particular to a Vault on another Machine, which a stand-in for `ssh` plays.
#![cfg(unix)]

mod ssh;

use std::fs;
use std::io::{self, ErrorKind};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use markcenter::backlink::Index;
use markcenter::link::Documents;
use markcenter::remote::{Problem, ProblemKind, forget_others};
use markcenter::vault::{CreateError, SaveError, Vault};
use markcenter::watch::{Changes, watch};
use ssh::{Server, script};

/// Longer than anything takes, also on a busy computer.
const PATIENCE: Duration = Duration::from_secs(20);

/// Every kind of Machine that this computer can play: what to run before `ssh` goes on. Each has
/// a folder of its own for programs, `bin`.
fn machines(server: &Server) -> Vec<(&'static str, String)> {
    let bin = server.path("bin");
    fs::create_dir_all(&bin).unwrap();
    let mut machines = vec![("as it is", String::new())];
    if Path::new("/bin/dash").exists() {
        symlink("/bin/dash", bin.join("sh")).unwrap();
        let path = format!("PATH='{}':\"$PATH\"", bin.display());
        machines.push(("dash", path));
        // On a Mac this has the commands of BSD, whatever else is installed.
        let path = format!("PATH='{}':/usr/bin:/bin", bin.display());
        machines.push(("dash with the commands of the system", path));
    }
    for (name, missing) in [("no git", "git"), ("no stat and no git", "stat git")] {
        let bin = server.path(&name.replace(' ', "-"));
        fs::create_dir_all(&bin).unwrap();
        for program in ["sh", "find", "cat", "ls", "stat", "git"] {
            let found = ["/usr/bin", "/bin"].map(|folder| Path::new(folder).join(program));
            let found = found.iter().find(|program| program.exists());
            if let Some(found) = found.filter(|_| !missing.contains(program)) {
                symlink(found, bin.join(program)).unwrap();
            }
        }
        machines.push((name, format!("PATH='{}'", bin.display())));
    }
    machines
}

/// The paths of the entries. Those of folders end in `/`.
fn listed(vault: &Vault) -> Vec<String> {
    let entries = vault.entries().unwrap().into_iter();
    entries
        .map(|entry| entry.path + if entry.folder { "/" } else { "" })
        .collect()
}

/// Follows the `vault`. Its first report has to come.
fn reports(vault: Vault) -> (markcenter::watch::Watch, Receiver<io::Result<Changes>>) {
    let (send, reports) = channel();
    let watch = watch(vault, move |report| {
        // Fails only once the test is over.
        let _ = send.send(report);
    });
    (watch, reports)
}

fn kind(error: &io::Error) -> ProblemKind {
    Problem::of(error).unwrap_or_else(|| panic!("{error}")).kind
}

fn git(folder: &Path, args: &[&str]) {
    let git = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(folder)
        .output()
        .unwrap();
    assert!(git.status.success(), "{git:?}");
}

/// All files below the `folder`.
fn all_files(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut left = vec![folder.to_owned()];
    while let Some(folder) = left.pop() {
        for item in fs::read_dir(folder).unwrap() {
            let item = item.unwrap().path();
            if item.is_dir() {
                left.push(item);
            } else {
                files.push(item);
            }
        }
    }
    files
}

#[test]
fn any_name_is_taken_literally_on_every_machine() {
    let names = [
        "with space.md",
        "it's \"quoted\".md",
        "$(touch oops) `touch oops` $HOME.md",
        "; touch oops; #.md",
        "-rf.md",
        "back\\slash\\n.md",
        "* ? [a].md",
        "~.md",
        "%s %n %d.md",
        "line\nbreak.md",
        "하위 폴더/첫 글.md",
        "-dash/'a' b/--.md",
        "end\n/new\n\nline.md",
        "a.b/regular.md",
    ];
    let server = Server::new("");
    for (machine, before) in machines(&server) {
        let folder = format!("{machine}: it's \"$HOME\" 내 문서\n-x");
        for name in names {
            server.write(&format!("{folder}/{name}"), name);
        }
        server.set(&before);
        // Both ways to write it.
        let full = server.path("home").join(&folder);
        for path in [format!("~/{folder}"), full.to_str().unwrap().to_owned()] {
            fs::remove_dir_all(server.path("copies")).ok();
            let vault = server.vault(&path);

            let mut documents = vault.documents().unwrap();
            documents.sort();
            let mut expected = names.to_vec();
            expected.sort();
            assert_eq!(documents, expected, "{machine}");
            for name in names {
                let text = vault.read(name).unwrap();
                assert_eq!(text.as_deref(), Some(name), "{machine}");
            }
        }
    }
    let oops = |file: &PathBuf| file.ends_with("oops");
    assert!(!all_files(server.dir.path()).iter().any(oops));
}

#[test]
fn a_change_is_noticed_on_every_machine() {
    let server = Server::new("");
    for (machine, before) in machines(&server) {
        server.set(&before);
        server.write("notes/a.md", "one");
        server.write("notes/b.md", "b");
        let (watch, reports) = reports(server.vault("~/notes"));
        reports.recv_timeout(PATIENCE).unwrap().unwrap();

        // As long as before, and as most programs save.
        server.write("notes/new", "two");
        let home = server.path("home/notes");
        fs::rename(home.join("new"), home.join("a.md")).unwrap();
        watch.check();
        let changes = reports.recv_timeout(PATIENCE).unwrap().unwrap();
        assert_eq!(changes.files, ["a.md"], "{machine}");
        assert_eq!(changes.entries, None, "{machine}");
        drop(watch);
        fs::remove_dir_all(server.path("copies")).unwrap();
    }
}

#[test]
fn the_rules_of_git_hold_on_every_machine() {
    let server = Server::new("");
    let home = server.path("home");
    for file in [
        "repo/notes/a.md",
        "repo/notes/draft.md",
        "repo/notes/build/x.md",
        "repo/notes/deep/draft.md",
        "repo/notes/deep/only-top.md",
        "repo/notes/excluded.md",
        "repo/notes/mine.md",
        "repo/notes/out/kept.md",
        "repo/notes/inner/draft.md",
        "repo/notes/inner/mine.md",
        "repo/notes/inner/theirs.md",
    ] {
        server.write(file, "");
    }
    git(&home.join("repo"), &["init", "-q"]);
    git(&home.join("repo/notes/inner"), &["init", "-q"]);
    // Holds for no repository below it.
    server.write(".gitignore", "a.md\n");
    server.write("repo/.gitignore", "draft.md\nbuild/\n/only-top.md\n");
    server.write("repo/notes/deep/.gitignore", "!draft.md\n");
    server.write("repo/notes/inner/.gitignore", "theirs.md\n");
    server.write("repo/.git/info/exclude", "/notes/excluded.md\n");
    server.write(".config/git/ignore", "mine.md\n");
    let expected = [
        "deep/",
        "deep/draft.md",
        "deep/only-top.md",
        "inner/",
        "inner/draft.md",
        "out/",
        "out/kept.md",
        "a.md",
    ];
    for (machine, before) in machines(&server) {
        server.set(&format!("unset XDG_CONFIG_HOME\n{before}"));
        fs::remove_dir_all(server.path("copies")).ok();
        assert_eq!(listed(&server.vault("~/repo/notes")), expected, "{machine}");
    }

    // The user can name another file for the rules of all repositories.
    server.write(".gitconfig", "[core]\n\texcludesFile = ~/my rules\n");
    server.write("my rules", "out/\n");
    server.set("unset XDG_CONFIG_HOME");
    fs::remove_dir_all(server.path("copies")).unwrap();
    let vault = server.vault("~/repo/notes");
    assert!(!listed(&vault).contains(&"out/".into()));
    assert!(listed(&vault).contains(&"mine.md".into()));
}

#[test]
fn the_rules_of_git_hold_in_a_worktree() {
    let server = Server::new("");
    server.write("repo/a.md", "");
    let repo = server.path("home/repo");
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "one"]);
    git(&repo, &["worktree", "add", "-q", "../tree"]);
    server.write("repo/.git/info/exclude", "excluded.md\n");
    server.write("tree/excluded.md", "");

    assert_eq!(listed(&server.vault("~/tree")), ["a.md"]);
}

/// Has `cat` tell what it is asked for.
fn log_cat(server: &Server) -> String {
    let bin = server.path("log");
    fs::create_dir_all(&bin).unwrap();
    let log = server.path("fetched");
    let body = format!("echo \"$1\" >>'{}'\nexec /bin/cat \"$@\"\n", log.display());
    script(&bin.join("cat"), &body);
    format!("PATH='{}':\"$PATH\"", bin.display())
}

fn fetched(server: &Server) -> Vec<String> {
    let log = fs::read_to_string(server.path("fetched")).unwrap_or_default();
    // For the next time.
    fs::write(server.path("fetched"), "").unwrap();
    let mut files: Vec<_> = log.lines().map(str::to_owned).collect();
    files.sort();
    files
}

#[test]
fn only_what_changed_is_fetched_and_over_one_connection() {
    let server = Server::new("");
    server.set(&log_cat(&server));
    server.write("notes/a.md", "a");
    server.write("notes/deep/b.md", "b");
    server.write("notes/picture.png", "p");
    server.write("notes/long.md", "a".repeat(1024 * 1024 + 1));
    let (watch, reports) = reports(server.vault("~/notes"));
    reports.recv_timeout(PATIENCE).unwrap().unwrap();
    assert_eq!(fetched(&server), ["./a.md", "./deep/b.md"]);

    server.write("notes/deep/b.md", "changed");
    server.write("notes/picture.png", "changed");
    server.write("notes/deeper/still/c.md", "c");
    watch.check();
    let changes = reports.recv_timeout(PATIENCE).unwrap().unwrap();
    assert_eq!(
        changes.files,
        ["deep/b.md", "deeper/still/c.md", "picture.png"]
    );
    assert_eq!(fetched(&server), ["./deep/b.md", "./deeper/still/c.md"]);
    assert_eq!(server.connections(), 1);

    // The copies outlast the app.
    drop(watch);
    let (_watch, reports) = self::reports(server.vault("~/notes"));
    let first = reports.recv_timeout(PATIENCE).unwrap().unwrap();
    assert_eq!(first.files.len(), 5);
    server.write("notes/a.md", "changed");
    let changes = reports.recv_timeout(PATIENCE).unwrap().unwrap();
    assert_eq!(changes.files, ["a.md"]);
    assert_eq!(fetched(&server), ["./a.md"]);
}

#[test]
fn a_change_is_noticed_without_asking() {
    let server = Server::new("");
    server.write("notes/a.md", "a");
    let (_watch, reports) = reports(server.vault("~/notes"));
    reports.recv_timeout(PATIENCE).unwrap().unwrap();

    server.write("notes/a.md", "changed");
    let since = Instant::now();
    let changes = reports.recv_timeout(PATIENCE).unwrap().unwrap();

    assert_eq!(changes.files, ["a.md"]);
    assert!(since.elapsed() < Duration::from_secs(8));
}

#[test]
fn other_files_are_fetched_when_they_are_opened() {
    let server = Server::new("");
    server.set(&log_cat(&server));
    let bytes: Vec<u8> = (0..3_000_000_u32).map(|n| (n % 251) as u8).collect();
    server.write("notes/내 그림.png", &bytes);
    server.write("notes/.hidden/b.pdf", "hidden");
    server.write("notes/folder/a.md", "a");
    let vault = server.vault("~/notes");
    let (watch, reports) = reports(vault.clone());
    reports.recv_timeout(PATIENCE).unwrap().unwrap();
    fetched(&server);

    let copy = vault.fetch("내 그림.png").unwrap();
    assert_eq!(fs::read(&copy).unwrap(), bytes);
    // Its app may show the name.
    assert_eq!(copy.file_name().unwrap(), "내 그림.png");
    assert_eq!(copy, vault.file("내 그림.png"));
    assert_eq!(
        fs::metadata(&copy).unwrap().permissions().mode() & 0o777,
        0o400
    );
    vault.fetch("내 그림.png").unwrap();
    assert_eq!(fetched(&server), ["./내 그림.png"]);

    server.write("notes/내 그림.png", "changed");
    watch.check();
    reports.recv_timeout(PATIENCE).unwrap().unwrap();
    assert_eq!(
        fs::read(vault.fetch("내 그림.png").unwrap()).unwrap(),
        b"changed"
    );

    // What the Vault does not list can still be linked.
    assert_eq!(
        fs::read(vault.fetch(".hidden/b.pdf").unwrap()).unwrap(),
        b"hidden"
    );
    assert_eq!(
        vault.fetch("gone.png").unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert!(vault.fetch("folder").is_err());

    // While there is no connection, the last copies do.
    server.set("exit 255");
    drop((watch, vault));
    let vault = server.vault("~/notes");
    assert_eq!(
        fs::read(vault.fetch("내 그림.png").unwrap()).unwrap(),
        b"changed"
    );
    assert_eq!(
        fs::read(vault.fetch(".hidden/b.pdf").unwrap()).unwrap(),
        b"hidden"
    );
    assert_eq!(
        kind(&vault.fetch("gone.png").unwrap_err()),
        ProblemKind::Unreachable
    );
}

#[test]
fn a_document_that_grows_too_long_has_no_text_any_more() {
    let server = Server::new("");
    server.write("notes/a.md", "a");
    let vault = server.vault("~/notes");
    let (watch, reports) = reports(vault.clone());
    reports.recv_timeout(PATIENCE).unwrap().unwrap();
    assert!(vault.read("a.md").unwrap().is_some());

    server.write("notes/a.md", "a".repeat(1024 * 1024 + 1));
    watch.check();
    reports.recv_timeout(PATIENCE).unwrap().unwrap();

    assert_eq!(vault.read("a.md").unwrap(), None);
    let copy = vault.fetch("a.md").unwrap();
    assert_eq!(fs::metadata(copy).unwrap().len(), 1024 * 1024 + 1);
    assert_eq!(vault.read("a.md").unwrap(), None);
}

#[test]
fn a_document_that_may_not_be_read_is_listed_and_says_so() {
    let server = Server::new("");
    server.write("notes/a.md", "a");
    server.write("notes/secret.md", "s");
    let secret = server.path("home/notes/secret.md");
    fs::set_permissions(secret, fs::Permissions::from_mode(0o000)).unwrap();
    let vault = server.vault("~/notes");

    assert_eq!(listed(&vault), ["a.md", "secret.md"]);
    assert_eq!(vault.read("a.md").unwrap().as_deref(), Some("a"));
    let denied = vault.read("secret.md").unwrap_err();
    assert_eq!(denied.kind(), ErrorKind::PermissionDenied);

    // Nor does it take a connection to say so, or that one is gone.
    let connections = server.connections();
    drop(vault);
    let vault = server.vault("~/notes");
    let denied = vault.read("secret.md").unwrap_err();
    assert_eq!(denied.kind(), ErrorKind::PermissionDenied);
    assert_eq!(
        vault.read("gone.md").unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(vault.read("a.md").unwrap().as_deref(), Some("a"));
    assert_eq!(server.connections(), connections);
}

#[test]
fn without_a_connection_the_copies_are_shown_until_it_is_back() {
    let server = Server::new("");
    server.write("notes/a.md", "a");
    server.write("notes/deep/b.md", "b");
    let (watch, reports) = reports(server.vault("~/notes"));
    reports.recv_timeout(PATIENCE).unwrap().unwrap();
    drop(watch);

    server.set("echo 'ssh: connect to host server port 22: Operation timed out' >&2; exit 255");
    let vault = server.vault("~/notes");
    let (watch, reports) = self::reports(vault.clone());
    let first = reports.recv_timeout(PATIENCE).unwrap().unwrap();
    assert_eq!(first.entries.unwrap().len(), 3);
    let error = reports.recv_timeout(PATIENCE).unwrap().unwrap_err();
    assert_eq!(kind(&error), ProblemKind::Unreachable);
    assert!(error.to_string().contains("Operation timed out"), "{error}");
    assert_eq!(vault.read("deep/b.md").unwrap().as_deref(), Some("b"));
    // Said once.
    watch.check();
    assert!(reports.recv_timeout(Duration::from_secs(1)).is_err());

    // It goes on by itself, and tells what changed meanwhile, or that nothing did.
    server.write("notes/a.md", "changed");
    server.set("");
    let back = reports.recv_timeout(PATIENCE).unwrap().unwrap();
    assert_eq!(back.files, ["a.md"]);
    assert_eq!(vault.read("a.md").unwrap().as_deref(), Some("changed"));
}

#[test]
fn backlinks_are_found_in_the_copies() {
    let server = Server::new("");
    server.write("notes/a.md", "[[b]]");
    server.write("notes/b.md", "");
    server.write("notes/gone.md", "[[b]]");
    drop(server.vault("~/notes").entries().unwrap());
    server.set("exit 255");
    let connections = server.connections();
    let vault = server.vault("~/notes");

    let documents = vault.documents().unwrap();
    let mut index = Index::default();
    index.read(&vault, &documents);
    index.read(&vault, &["never/there.md".into()]);

    let found = index.backlinks(&Documents::new(documents), "b.md");
    let found: Vec<_> = found.iter().map(|link| &*link.document).collect();
    assert_eq!(found, ["a.md", "gone.md"]);
    assert_eq!(server.connections(), connections);
}

#[test]
fn a_connection_that_died_is_opened_again() {
    let server = Server::new("");
    // The shell of the first connection ends itself when it is told to.
    let end = server.path("end");
    let bin = server.path("bin");
    fs::create_dir(&bin).unwrap();
    let body = format!(
        "[ -e '{0}' ] && rm '{0}' && kill -9 $PPID\nexec /usr/bin/find \"$@\"\n",
        end.display()
    );
    script(&bin.join("find"), &body);
    server.set(&format!("PATH='{}':\"$PATH\"", bin.display()));
    server.write("notes/a.md", "a");
    let (watch, reports) = reports(server.vault("~/notes"));
    reports.recv_timeout(PATIENCE).unwrap().unwrap();

    fs::write(&end, "").unwrap();
    server.write("notes/a.md", "changed");
    watch.check();

    // Without an error.
    let changes = reports.recv_timeout(PATIENCE).unwrap().unwrap();
    assert_eq!(changes.files, ["a.md"]);
    assert_eq!(server.connections(), 2);
}

#[test]
fn a_copy_is_replaced_at_once_or_not_at_all() {
    let server = Server::new("");
    let bin = server.path("bin");
    fs::create_dir(&bin).unwrap();
    server.write("notes/a.md", "old text");
    let vault = server.vault("~/notes");
    let (watch, reports) = reports(vault.clone());
    reports.recv_timeout(PATIENCE).unwrap().unwrap();
    drop((watch, vault));

    // The connection is cut in the middle of the file.
    let half = "printf 'new te'\nkill -9 $PPID\n";
    script(&bin.join("cat"), half);
    server.set(&format!("PATH='{}':\"$PATH\"", bin.display()));
    server.write("notes/a.md", "new text");
    let vault = server.vault("~/notes");
    let (_watch, reports) = self::reports(vault.clone());
    reports.recv_timeout(PATIENCE).unwrap().unwrap();
    let error = reports.recv_timeout(PATIENCE).unwrap().unwrap_err();

    assert_eq!(kind(&error), ProblemKind::Lost);
    assert_eq!(vault.read("a.md").unwrap().as_deref(), Some("old text"));
    let parts = all_files(&server.path("copies")).into_iter();
    let parts = parts.filter(|file| file.extension().is_some_and(|it| it == "tmp"));
    assert_eq!(parts.count(), 0);

    server.set("");
    let changes = reports.recv_timeout(PATIENCE).unwrap().unwrap();
    assert_eq!(changes.files, ["a.md"]);
    assert_eq!(vault.read("a.md").unwrap().as_deref(), Some("new text"));
}

#[test]
fn a_failed_connection_says_why() {
    let server = Server::new("");
    server.write("notes/a.md", "a");
    for (before, expected) in [
        (
            "echo 'Host key verification failed.' >&2; exit 255",
            ProblemKind::HostKey,
        ),
        (
            "echo 'me@server: Permission denied (publickey,password).' >&2; exit 255",
            ProblemKind::Authentication,
        ),
        (
            "echo 'ssh: Could not resolve hostname server: nodename' >&2; exit 255",
            ProblemKind::Unreachable,
        ),
        // As Windows answers.
        (
            "echo \"'exec' is not recognized\" >&2; exit 1",
            ProblemKind::Unusable,
        ),
        ("PATH=/nowhere; exec /bin/sh", ProblemKind::Unusable),
    ] {
        server.set(before);
        let error = server.vault("~/notes").entries().unwrap_err();
        assert_eq!(kind(&error), expected, "{error}");
        assert!(error.to_string().contains("server"), "{error}");
    }

    let mut place = server.place("~/notes");
    place.ssh = server.path("missing");
    let error = Vault::remote(place).entries().unwrap_err();
    assert_eq!(kind(&error), ProblemKind::NoSsh);

    server.set("");
    let gone = server.vault("~/gone").entries().unwrap_err();
    assert_eq!(gone.kind(), ErrorKind::NotFound);
    let file = server.vault("~/notes/a.md").entries().unwrap_err();
    assert_eq!(file.kind(), ErrorKind::NotADirectory);
}

#[test]
fn nothing_waits_for_an_answer_forever_or_asks_the_user() {
    let server = Server::new("");
    let arguments = server.path("arguments");
    server.set(&format!(
        "printf '%s\\n' \"$@\" >'{}'\nexec sleep 60",
        arguments.display()
    ));
    let mut place = server.place("~/notes");
    place.timeout = Duration::from_millis(500);
    let since = Instant::now();

    let error = Vault::remote(place).entries().unwrap_err();

    assert_eq!(kind(&error), ProblemKind::Silent);
    assert!(since.elapsed() < Duration::from_secs(10));
    let arguments = fs::read_to_string(arguments).unwrap();
    assert!(arguments.contains("BatchMode=yes"), "{arguments}");
    assert!(arguments.contains("\n--\nserver\n"), "{arguments}");
}

#[test]
fn what_the_login_shell_prints_does_no_harm() {
    let server = Server::new("echo 'Welcome!'; printf '//f1 2 3 regular/././x.md|\\n'");
    server.write("notes/a.md", "a");
    let vault = server.vault("~/notes");
    assert_eq!(listed(&vault), ["a.md"]);
    assert_eq!(vault.read("a.md").unwrap().as_deref(), Some("a"));
}

#[test]
fn copies_stay_in_their_folder_whatever_the_machine_reports() {
    let server = Server::new("");
    let bin = server.path("bin");
    fs::create_dir(&bin).unwrap();
    // Tells of files that it cannot have, and has a text for each.
    let mut records = String::new();
    for path in [
        "././../../../../../evil.md",
        "./../evil.md",
        "././..",
        "/evil.md",
        "././.",
        "././CON.md",
        "././a:b.md",
        "././good.md",
    ] {
        records += &format!("//f4 1 2 regular file/{path}|\n");
    }
    script(&bin.join("find"), &format!("printf '%s' '{records}'\n"));
    script(&bin.join("cat"), "printf evil\n");
    server.set(&format!("PATH='{}':\"$PATH\"", bin.display()));
    server.write("notes/good.md", "good");
    server.write("notes/CON.md", "good");
    server.write("notes/a:b.md", "good");
    let before = all_files(server.dir.path());
    let vault = server.vault("~/notes");

    let mut documents = vault.documents().unwrap();
    documents.sort();
    assert_eq!(documents, ["CON.md", "a:b.md", "good.md"]);
    for path in ["../evil.md", "/evil.md", "a/../../evil.md", "..", ".", ""] {
        let copy = vault.file(path);
        let inside = copy.strip_prefix(server.path("copies")).unwrap();
        assert!(!inside.to_str().unwrap().contains(".."), "{copy:?}");
        assert_eq!(inside.components().count(), 3, "{copy:?}");
        // Whether it can be fetched or not.
        let _ = vault.fetch(path);
    }

    let new = all_files(server.dir.path()).into_iter();
    let new = new.filter(|file| !before.contains(file) && !file.ends_with("connections"));
    for file in new {
        assert!(file.starts_with(server.path("copies")), "{file:?}");
    }
    // This computer may not tell them apart.
    assert_ne!(vault.file("A.md").parent(), vault.file("a.md").parent());
}

#[test]
fn copies_of_what_is_gone_are_deleted() {
    let server = Server::new("");
    server.write("notes/a.md", "a");
    server.write("notes/b.md", "b");
    server.write("other/c.md", "c");
    let vault = server.vault("~/notes");
    let (watch, reports) = reports(vault.clone());
    reports.recv_timeout(PATIENCE).unwrap().unwrap();
    fs::remove_file(server.path("home/notes/b.md")).unwrap();
    watch.check();
    reports.recv_timeout(PATIENCE).unwrap().unwrap();
    assert!(vault.file("a.md").exists());
    assert!(!vault.file("b.md").exists());
    assert_eq!(vault.read("b.md").unwrap_err().kind(), ErrorKind::NotFound);

    // With the Vault they all go, and do not come back with what is still under way.
    let other = server.vault("~/other");
    other.entries().unwrap();
    forget_others(&server.path("copies"), [("server", "~/other")].into_iter()).unwrap();
    server.write("notes/a.md", "changed");
    watch.check();
    assert!(reports.recv_timeout(PATIENCE).unwrap().is_err());
    assert!(!vault.file("a.md").exists());
    assert!(other.file("c.md").exists());
    forget_others(&server.path("copies"), std::iter::empty()).unwrap();
    assert_eq!(all_files(&server.path("copies")), [] as [PathBuf; 0]);
}

#[test]
fn a_vault_on_another_machine_refuses_changes() {
    let server = Server::new("");
    server.write("notes/a.md", "a");
    let vault = server.vault("~/notes");

    let refused = |error: io::Error| assert_eq!(error.kind(), ErrorKind::Unsupported);
    let Err(SaveError::Failed(error)) = vault.save("a.md", "a", "b") else {
        panic!()
    };
    refused(error);
    let Err(CreateError::Failed(error)) = vault.create_document("b.md") else {
        panic!()
    };
    refused(error);
    refused(vault.delete("a.md").unwrap_err());
    assert_eq!(vault.read("a.md").unwrap().as_deref(), Some("a"));
}
