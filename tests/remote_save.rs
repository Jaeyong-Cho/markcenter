//! Saving on another Machine, which a stand-in for `ssh` plays, also when the connection is cut.
#![cfg(unix)]

mod ssh;

use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use markcenter::document::{Document, Theirs, Why};
use markcenter::draft::Drafts;
use markcenter::remote::Problem;
use markcenter::vault::{SaveError, Vault};
use ssh::{Server, machines, script};

/// The names of all that is in the folder of the Vault, hidden or not.
fn files(server: &Server) -> Vec<String> {
    let files = fs::read_dir(server.path("home/notes")).unwrap();
    let mut files: Vec<_> = files
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    files
}

fn read(server: &Server, file: &str) -> String {
    fs::read_to_string(server.path("home/notes").join(file)).unwrap()
}

fn is_problem(error: &SaveError) -> bool {
    matches!(error, SaveError::Failed(error) if Problem::of(error).is_some())
}

#[test]
fn any_text_arrives_byte_for_byte_on_every_machine() {
    let every_character: String = ('\u{1}'..'\u{3000}').collect();
    let long = "가나다 'quoted' $(x) `y` \\n %s\r\n".repeat(1024 * 1024 / 40);
    let texts = [
        "",
        "no line break at the end",
        "\n",
        "\n\n\n",
        "a\r\nb\rc\r\n",
        "EOF\nEND\n'\n\"\n}\n{ :\n",
        "-n\n--\n\\c \\0 %d",
        "첫 글\u{1}\u{7f}\u{81}\u{88}🙂",
        &every_character,
        &long,
        &"\n".repeat(200_000),
        "back to a short one\n",
    ];
    let server = Server::new("");
    for (machine, before) in machines(&server) {
        server.set(&before);
        let name = "it's $HOME/첫 글.md";
        server.write(&format!("notes/{name}"), "old");
        let vault = server.vault("~/notes");
        let mut base = "old";
        for text in texts {
            vault.save(name, base, text).unwrap();
            assert!(read(&server, name) == *text, "{machine}: {text:.40}");
            assert!(vault.read(name).unwrap().as_deref() == Some(text));
            base = text;
        }
        vault.restore("new/\n/문서.md", &long).unwrap();
        assert!(read(&server, "new/\n/문서.md") == long, "{machine}");
        fs::remove_dir_all(server.path("home/notes")).unwrap();
        fs::remove_dir_all(server.path("copies")).unwrap();
    }
}

#[test]
fn a_text_that_no_shell_takes_is_refused() {
    let server = Server::new("");
    server.write("notes/a.md", "a");
    let Err(SaveError::Failed(error)) = server.vault("~/notes").save("a.md", "a", "b\0c") else {
        panic!()
    };
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert_eq!(read(&server, "a.md"), "a");
}

#[test]
fn symlinks_and_permissions_stay_on_every_machine() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    let server = Server::new("");
    for (machine, before) in machines(&server) {
        server.set(&before);
        server.write("else where -> /real\n", "old");
        let real = server.path("home/else where -> /real\n");
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        fs::create_dir_all(server.path("home/notes")).unwrap();
        let notes = server.path("home/notes");
        symlink("../else where -> /real\n", notes.join("one -> two")).unwrap();
        symlink(notes.join("one -> two"), notes.join("a -> b.md")).unwrap();

        server
            .vault("~/notes")
            .save("a -> b.md", "old", "new")
            .unwrap_or_else(|error| panic!("{machine}: {error:?}"));

        assert_eq!(fs::read_to_string(&real).unwrap(), "new", "{machine}");
        let mode = fs::metadata(&real).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{machine}");
        assert!(notes.join("a -> b.md").is_symlink() && notes.join("one -> two").is_symlink());
        assert_eq!(files(&server), ["a -> b.md", "one -> two"]);
        fs::remove_dir_all(server.path("home")).unwrap();
        fs::remove_dir_all(server.path("copies")).unwrap();
    }
}

/// Has the next connection end once the other Machine got so many bytes.
fn cut_after(server: &Server, bytes: u64) {
    // Unlike `head`, it passes on each byte at once.
    server.set(&format!("dd bs=1 count={bytes} | sh; exit 255"));
}

/// Checks that the file holds one of the two, and that nothing else is left once the Vault was seen
/// again. Returns whether it was saved.
fn old_or_new(server: &Server, vault: &Vault, when: &str) -> bool {
    let text = read(server, "a.md");
    assert!(["old text", "new text"].contains(&&*text), "{when}: {text}");
    server.set("");
    vault.entries().unwrap();
    assert_eq!(files(server), ["a.md"], "{when}");
    text == "new text"
}

#[test]
fn a_save_that_is_cut_off_at_any_byte_leaves_the_old_file_or_the_new_one() {
    let sent = |save: bool| {
        let server = Server::new("");
        let log = server.path("sent");
        server.set(&format!("tee '{}' | sh; exit 255", log.display()));
        server.write("notes/a.md", "old text");
        let vault = server.vault("~/notes");
        if save {
            vault.save("a.md", "old text", "new text").unwrap();
        } else {
            vault.fetch("none").unwrap_err();
        }
        fs::metadata(log).unwrap().len()
    };
    let (start, all) = (sent(false), sent(true));
    // From somewhere before the request on, and every byte of its end.
    let cuts: Vec<u64> = (start - 100..=all)
        .filter(|bytes| bytes % 7 == 0 || all - bytes < 100)
        .collect();
    let saved: usize = thread::scope(|scope| {
        let parts = cuts.chunks(cuts.len().div_ceil(8)).map(|cuts| {
            scope.spawn(|| {
                let saved = cuts.iter().filter(|bytes| {
                    let server = Server::new("");
                    server.write("notes/a.md", "old text");
                    cut_after(&server, **bytes);
                    let vault = server.vault("~/notes");
                    let answer = vault.save("a.md", "old text", "new text");
                    let saved = old_or_new(&server, &vault, &format!("{bytes} of {all}"));
                    if let Err(error) = &answer {
                        assert!(is_problem(error), "{error:?}");
                    }
                    // It is never said to be saved when it is not.
                    assert!(saved || answer.is_err());
                    saved
                });
                saved.count()
            })
        });
        let parts: Vec<_> = parts.collect();
        parts.into_iter().map(|part| part.join().unwrap()).sum()
    });
    // Both happen.
    assert!((1..cuts.len()).contains(&saved), "{saved}");
}

#[test]
fn a_shell_that_dies_in_a_save_leaves_the_old_file_or_the_new_one() {
    for program in ["cp", "dd", "wc", "stat", "cmp", "mv", "rm"] {
        for before in [true, false] {
            let server = Server::new("");
            server.write("notes/a.md", "old text");
            let bin = server.path("bin");
            fs::create_dir(&bin).unwrap();
            let found = ["/bin", "/usr/bin"].map(|folder| Path::new(folder).join(program));
            let found = found.iter().find(|program| program.exists()).unwrap();
            let run = format!("{} \"$@\"", found.display());
            // Not when the shell only looks for it.
            let die = "case \"$*\" in *a.md*|*.markcenter-*) kill -9 $PPID;; esac";
            let steps = if before { [die, &run] } else { [&*run, die] };
            script(&bin.join(program), &format!("{}\n", steps.join("\n")));
            server.set(&format!("PATH='{}':\"$PATH\"", bin.display()));
            let vault = server.vault("~/notes");

            let _ = vault.save("a.md", "old text", "new text");

            old_or_new(&server, &vault, &format!("{program} {before}"));
        }
    }
}

/// The disk of the other Machine is full: `printf` writes a part.
#[test]
fn a_text_that_does_not_fit_leaves_the_old_file() {
    let server = Server::new("ulimit -f 1");
    server.write("notes/a.md", "old text");
    let vault = server.vault("~/notes");
    let saved = vault.save("a.md", "old text", &"long".repeat(10_000));
    assert!(matches!(saved, Err(SaveError::Failed(_))), "{saved:?}");
    old_or_new(&server, &vault, "full");
}

/// A Vault whose other Machine may not be silent for longer than the `timeout`.
fn impatient(server: &Server, timeout: Duration) -> Vault {
    let mut place = server.place("~/notes");
    place.timeout = timeout;
    Vault::remote(place)
}

#[test]
fn a_shell_that_hangs_during_a_long_save_is_given_up_soon() {
    let (old, new) = ("old ".repeat(230_000), "new ".repeat(230_000));
    let server = Server::new("{ dd bs=1000 count=500; exec sleep 60; } | sh; exit 255");
    server.write("notes/a.md", &old);
    let vault = impatient(&server, Duration::from_secs(5));
    let since = Instant::now();

    let error = vault.save("a.md", &old, &new).unwrap_err();

    assert!(is_problem(&error), "{error:?}");
    assert!(since.elapsed() < Duration::from_secs(30));
    assert!(read(&server, "a.md") == old);
    server.set("");
    // With the usual patience: a busy computer may take seconds to connect and save.
    server.vault("~/notes").save("a.md", &old, &new).unwrap();
    assert!(read(&server, "a.md") == new);
    assert_eq!(files(&server), ["a.md"]);
}

#[test]
fn a_long_save_over_a_slow_connection_is_not_given_up() {
    let (old, new) = ("old ".repeat(230_000), "new ".repeat(230_000));
    let slow = "i=0; while [ $i -lt 300 ]; do dd bs=32768 count=1; sleep 0.2; i=$((i + 1)); done";
    let server = Server::new(&format!("{{ {slow}; }} 2>/dev/null | sh; exit 255"));
    server.write("notes/a.md", &old);
    let timeout = Duration::from_secs(5);
    let vault = impatient(&server, timeout);
    let since = Instant::now();

    vault.save("a.md", &old, &new).unwrap();

    assert!(since.elapsed() > timeout * 2, "It was not slow");
    assert!(read(&server, "a.md") == new);
    assert_eq!(server.connections(), 1);
}

#[test]
fn a_change_right_before_the_save_is_seen_at_once() {
    let server = Server::new("");
    server.write("notes/a.md", "a");
    let vault = server.vault("~/notes");
    vault.entries().unwrap();

    server.write("notes/a.md", "theirs");
    let saved = vault.save("a.md", "a", "mine");
    assert!(matches!(saved, Err(SaveError::Changed)), "{saved:?}");
    assert_eq!(vault.read("a.md").unwrap().as_deref(), Some("theirs"));

    fs::remove_file(server.path("home/notes/a.md")).unwrap();
    let saved = vault.save("a.md", "theirs", "mine");
    assert!(matches!(saved, Err(SaveError::Changed)), "{saved:?}");
    assert_eq!(vault.read("a.md").unwrap_err().kind(), ErrorKind::NotFound);
    assert_eq!(server.connections(), 1);
}

fn drafts(server: &Server) -> Drafts {
    Drafts::new(server.path("drafts"))
}

/// Opens the Document, as after a start of the app.
fn open(server: &Server) -> Document {
    let document = Document::open(server.vault("~/notes"), "a.md".into(), drafts(server));
    document.unwrap().unwrap()
}

/// Has the shell of the next connection die before or after it runs the `program` for a save.
fn die_at(server: &Server, program: &str, before: bool) {
    let bin = server.path("bin");
    fs::create_dir_all(&bin).unwrap();
    let run = format!("PATH=/usr/bin:/bin; {program} \"$@\"");
    let die = "case \"$*\" in *.markcenter-*) kill -9 $PPID;; esac";
    let steps = if before { [die, &run] } else { [&*run, die] };
    script(&bin.join(program), &format!("{}\n", steps.join("\n")));
    server.set(&format!("PATH='{}':\"$PATH\"", bin.display()));
}

/// The save that the `document` asks for gets no answer. Whether it `arrives` is up to the caller.
fn lose_a_save(server: &Server, document: &Document, arrives: bool) {
    let before = read(server, "a.md");
    if arrives {
        die_at(server, "rm", false);
    } else {
        die_at(server, "cp", true);
    }
    let unsaved = document.save().unwrap_err();
    assert!(matches!(unsaved.why, Why::Waiting), "{unsaved:?}");
    assert!(unsaved.not_kept.is_none());
    assert_eq!(read(server, "a.md") != before, arrives);
    fs::remove_dir_all(server.path("bin")).unwrap();
    server.set("");
}

fn lost(text: &str, arrives: bool) -> (Server, Document) {
    let server = Server::new("");
    server.write("notes/a.md", "old");
    server.vault("~/notes").entries().unwrap();
    // From the copies, so that the save opens the connection that is lost.
    let document = open(&server);
    document.set_source(text);
    lose_a_save(&server, &document, arrives);
    (server, document)
}

#[test]
fn a_save_without_an_answer_is_done_once_and_is_no_conflict() {
    for arrives in [true, false] {
        for restart in [true, false] {
            let (server, mut document) = lost("mine", arrives);
            if restart {
                document = open(&server);
            }
            document.vault().entries().unwrap();
            assert_eq!(document.find_conflict().unwrap(), None);
            document.save_asked().unwrap();
            assert_eq!(read(&server, "a.md"), "mine");
            assert!(!document.has_draft() && document.waiting().is_none());
            assert!(!open(&server).has_draft());

            document.set_source("next");
            document.save().unwrap();
            assert_eq!(read(&server, "a.md"), "next");
        }
    }
}

#[test]
fn a_later_save_replaces_one_that_arrived_without_an_answer() {
    for arrives in [true, false] {
        let (server, document) = lost("mine", arrives);
        document.set_source("mine, later");
        assert_eq!(document.waiting(), Some(false));
        document.save().unwrap();
        assert_eq!(read(&server, "a.md"), "mine, later");

        // Also one that goes back to the text before.
        let (server, document) = lost("mine", arrives);
        document.set_source("old");
        document.save().unwrap();
        assert_eq!(read(&server, "a.md"), "old");
        assert!(!document.has_draft());
    }
}

#[test]
fn a_save_without_an_answer_spares_what_came_after() {
    let (server, document) = lost("mine", true);
    server.write("notes/a.md", "theirs");
    let unsaved = document.save_asked().unwrap_err();
    let theirs = Theirs::Text("theirs".into());
    assert!(matches!(unsaved.why, Why::Conflict(it) if it == theirs));
    assert_eq!(read(&server, "a.md"), "theirs");
    // It is up to the user from then on.
    assert_eq!(document.waiting(), None);
    assert!(
        drafts(&server)
            .waiting(&document.vault().id())
            .unwrap()
            .is_empty()
    );
    assert_eq!(open(&server).source(), "mine");
}

/// Without a connection, after a start that found the copies.
fn disconnected() -> (Server, Document) {
    let server = Server::new("");
    server.write("notes/a.md", "old\r\n");
    server.vault("~/notes").entries().unwrap();
    server.set("exit 255");
    let document = open(&server);
    (server, document)
}

#[test]
fn a_save_waits_with_the_text_of_that_moment() {
    let (server, document) = disconnected();
    document.set_source("asked\n");
    document.ask_to_save();
    assert_eq!(document.waiting(), Some(true));
    document.set_source("later\n");
    assert!(document.keep().unwrap());
    let unsaved = document.save_asked().unwrap_err();
    assert!(matches!(unsaved.why, Why::Waiting), "{unsaved:?}");
    let vault = document.vault().id();
    drop(document);

    assert_eq!(drafts(&server).waiting(&vault).unwrap(), ["a.md"]);
    let document = open(&server);
    assert_eq!(document.source(), "later\n");
    assert_eq!(document.waiting(), Some(false));
    server.set("");
    document.vault().entries().unwrap();
    document.save_asked().unwrap();

    assert_eq!(read(&server, "a.md"), "asked\r\n");
    let document = open(&server);
    assert_eq!(document.source(), "later\n");
    assert!(document.has_draft() && document.waiting().is_none());
    assert_eq!(document.find_conflict().unwrap(), None);
}

#[test]
fn a_save_still_waits_after_the_draft_was_undone() {
    let (server, document) = disconnected();
    document.set_source("asked\n");
    document.ask_to_save();
    document.set_source("old\n");
    assert!(document.keep().unwrap());
    server.set("");

    let document = open(&server);
    document.save_asked().unwrap();

    assert_eq!(read(&server, "a.md"), "asked\r\n");
    assert_eq!(open(&server).source(), "old\n");
}

#[test]
fn a_draft_that_was_not_saved_stays_one_once_connected() {
    let (server, document) = disconnected();
    document.set_source("typed\n");
    document.keep().unwrap();
    server.set("");

    let document = open(&server);
    document.save_asked().unwrap();

    assert_eq!(read(&server, "a.md"), "old\r\n");
    assert!(document.has_draft());
    assert!(
        drafts(&server)
            .waiting(&document.vault().id())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_save_that_waited_spares_a_change_outside() {
    let (server, document) = disconnected();
    document.set_source("mine\n");
    document.ask_to_save();
    document.keep().unwrap();
    server.write("notes/a.md", "theirs\n");
    server.set("");

    let document = open(&server);
    let unsaved = document.save_asked().unwrap_err();

    assert!(matches!(unsaved.why, Why::Conflict(_)), "{unsaved:?}");
    assert_eq!(read(&server, "a.md"), "theirs\n");
    assert_eq!(open(&server).source(), "mine\n");
}

#[test]
fn a_discarded_draft_takes_the_save_that_waits_with_it() {
    let (server, document) = disconnected();
    document.set_source("mine\n");
    document.ask_to_save();
    document.keep().unwrap();

    document.discard_draft().unwrap();

    server.set("");
    document.save_asked().unwrap();
    assert_eq!(read(&server, "a.md"), "old\r\n");
    assert!(!open(&server).has_draft());
}

#[test]
fn typing_is_kept_while_a_save_takes_long() {
    let server = Server::new("");
    server.write("notes/a.md", "old");
    let bin = server.path("bin");
    fs::create_dir(&bin).unwrap();
    script(&bin.join("cmp"), "sleep 3\nexec /usr/bin/cmp \"$@\"\n");
    server.set(&format!("PATH='{}':\"$PATH\"", bin.display()));
    let document = open(&server);
    document.set_source("asked");
    thread::scope(|scope| {
        let saving = scope.spawn(|| document.save());
        thread::sleep(Duration::from_secs(1));
        let since = Instant::now();
        document.set_source("later");
        assert!(document.keep().unwrap());
        assert_eq!(open(&server).source(), "later");
        assert!(document.has_draft());
        assert!(since.elapsed() < Duration::from_secs(1));
        assert_eq!(read(&server, "a.md"), "old");
        saving.join().unwrap().unwrap();
    });

    assert_eq!(read(&server, "a.md"), "asked");
    assert!(document.has_draft());
    let document = open(&server);
    assert_eq!(document.source(), "later");
    document.save().unwrap();
    assert_eq!(read(&server, "a.md"), "later");
}

#[test]
fn a_draft_discarded_during_a_save_does_not_come_back() {
    let server = Server::new("");
    server.write("notes/a.md", "old");
    let bin = server.path("bin");
    fs::create_dir(&bin).unwrap();
    script(&bin.join("cmp"), "sleep 1\nexec /usr/bin/cmp \"$@\"\n");
    server.set(&format!("PATH='{}':\"$PATH\"", bin.display()));
    let document = open(&server);
    document.set_source("asked");
    thread::scope(|scope| {
        let saving = scope.spawn(|| document.save());
        thread::sleep(Duration::from_millis(600));
        document.discard_draft().unwrap();
        saving.join().unwrap().unwrap();
    });
    assert!(!document.has_draft());
    assert!(!open(&server).has_draft());
    assert_eq!(open(&server).source(), read(&server, "a.md"));
}
