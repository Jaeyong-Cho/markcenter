//! Creating, moving and deleting on another Machine, which a stand-in for `ssh` plays, also when
//! another program comes in between or the connection is cut.
#![cfg(unix)]

mod ssh;

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{PermissionsExt as _, symlink};

use markcenter::backlink::Index;
use markcenter::document::{self, Document};
use markcenter::draft::{Draft, Drafts, Pending};
use markcenter::link::Documents;
use markcenter::remote::{Problem, ProblemKind};
use markcenter::rename::{Journal, Plan, Why};
use markcenter::search::{self, Query};
use markcenter::vault::{CreateError, Vault};
use ssh::{Server, machines, script};

/// The names of all that is in the `folder` below the home folder, hidden or not.
fn names(server: &Server, folder: &str) -> Vec<String> {
    let files = fs::read_dir(server.path("home").join(folder)).unwrap();
    let mut names: Vec<_> = files
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn read(server: &Server, file: &str) -> String {
    fs::read_to_string(server.path("home").join(file)).unwrap()
}

fn listed(vault: &Vault) -> Vec<String> {
    let entries = vault.entries().unwrap().into_iter();
    entries.map(|entry| entry.path).collect()
}

/// Has the `program` of the next connections run the shell commands in `before` first, and those in
/// `after` last, but only when it is about the item that a test moves.
fn wrap(server: &Server, program: &str, before: &str, after: &str) {
    let bin = server.path("bin");
    fs::create_dir_all(&bin).unwrap();
    let step = |step: &str| match step {
        "" => String::new(),
        step => format!("case \"$*\" in *old*|*.markcenter-*) {step};; esac\n"),
    };
    let body = format!(
        "real() {{ (PATH=/usr/bin:/bin; {program} \"$@\"); }}\n{}real \"$@\"\nstatus=$?\n{}exit $status\n",
        step(before),
        step(after),
    );
    script(&bin.join(program), &body);
    server.set(&format!("PATH='{}':\"$PATH\"", bin.display()));
}

fn unwrap(server: &Server) {
    fs::remove_dir_all(server.path("bin")).unwrap();
    server.set("");
}

fn is_problem(error: &CreateError) -> bool {
    matches!(error, CreateError::Failed(error) if Problem::of(error).is_some())
}

#[test]
fn any_name_is_taken_literally_on_every_machine() {
    let names = [
        "it's \"quoted\".md",
        "$(touch oops) `touch oops` $HOME.md",
        "; touch oops; #.md",
        "-rf.md",
        "* ? [a].md",
        "line\nbreak\n/end\n.md",
        "하위 폴더/첫 글.md",
        "-dash/'a' b/--.md",
    ];
    let server = Server::new("");
    for (machine, before) in machines(&server) {
        server.set(&before);
        server.write("it's $HOME/-x/kept.md", "kept");
        let vault = server.vault("~/it's $HOME/-x");
        for name in names {
            server.write(&format!("it's $HOME/-x/{name}"), name);
            // What had such a name before may keep it.
            let moved = format!("plain/{name}");
            assert_eq!(vault.rename(name, &moved).unwrap(), moved, "{machine}");
            let text = vault.read(&moved).unwrap();
            assert_eq!(text.as_deref(), Some(name), "{machine}");
            vault.delete(&moved).unwrap();
            assert!(vault.read(&moved).is_err(), "{machine}: {name}");
            assert!(vault.read(name).is_err(), "{machine}: {name}");
        }
        for name in ["it's $HOME.md", "-n/$(touch oops) & b.md"] {
            assert_eq!(vault.create_document(name).unwrap(), name, "{machine}");
            assert_eq!(
                vault.create_folder(&format!("-x/{name}")).unwrap(),
                format!("-x/{name}")
            );
        }
        // As the disk has it, and as it is known without another look.
        assert_eq!(listed(&vault), listed(&server.vault("~/it's $HOME/-x")));
        assert_eq!(read(&server, "it's $HOME/-x/kept.md"), "kept");
        fs::remove_dir_all(server.path("home/it's $HOME")).unwrap();
        fs::remove_dir_all(server.path("copies")).unwrap();
    }
    assert!(!server.path("home/oops").exists());
}

#[test]
fn a_folder_moves_and_a_name_changes_only_in_case_on_every_machine() {
    let server = Server::new("");
    for (machine, before) in machines(&server) {
        server.set(&before);
        // Holds a folder of its own name.
        server.write("notes/guide/guide/a.md", "a");
        server.write("notes/note.md", "note");
        let vault = server.vault("~/notes");

        vault.rename("guide", "new/guide").unwrap();
        vault.rename("new/guide", "Guide").unwrap();
        vault.rename("Guide", "guide").unwrap();
        vault.rename("note.md", "NOTE.md").unwrap();

        assert_eq!(
            names(&server, "notes"),
            ["NOTE.md", "guide", "new"],
            "{machine}"
        );
        assert_eq!(read(&server, "notes/guide/guide/a.md"), "a", "{machine}");
        let inside = vault.rename("guide", "guide/guide/x");
        assert!(matches!(inside, Err(CreateError::Inside)), "{inside:?}");
        fs::remove_dir_all(server.path("home/notes")).unwrap();
        fs::remove_dir_all(server.path("copies")).unwrap();
    }
}

#[test]
fn a_symlink_moves_and_is_deleted_as_one() {
    let server = Server::new("");
    for (machine, before) in machines(&server) {
        server.set(&before);
        server.write("real.md", "real");
        fs::create_dir_all(server.path("home/notes")).unwrap();
        let notes = server.path("home/notes");
        symlink(server.path("home/real.md"), notes.join("a -> b.md")).unwrap();
        let vault = server.vault("~/notes");

        vault.rename("a -> b.md", "new/c.md").unwrap();
        assert!(notes.join("new/c.md").is_symlink(), "{machine}");
        assert_eq!(read(&server, "notes/new/c.md"), "real", "{machine}");
        assert_eq!(names(&server, "notes"), ["new"], "{machine}");

        vault.delete("new/c.md").unwrap();
        assert!(names(&server, "notes/new").is_empty(), "{machine}");
        assert_eq!(read(&server, "real.md"), "real", "{machine}");
        fs::remove_dir_all(server.path("home")).unwrap();
        fs::remove_dir_all(server.path("copies")).unwrap();
    }
}

#[test]
fn what_appears_right_before_the_move_is_not_replaced() {
    // The name to take, and what another program puts there.
    let file = "printf theirs >\"$HOME/notes/new.md\"";
    let folder = "mkdir \"$HOME/notes/new.md\"";
    for (item, theirs) in [
        ("old.md", file),
        ("old.md", folder),
        ("old", folder),
        ("old", file),
    ] {
        for alike in [false, true] {
            let server = Server::new("");
            server.write("notes/old.md", "mine");
            server.write("notes/old/a.md", "mine");
            let vault = server.vault("~/notes");
            vault.entries().unwrap();
            let program = if item == "old" { "mv" } else { "ln" };
            let to = if alike {
                item.to_uppercase()
            } else {
                "new.md".into()
            };
            let theirs = theirs.replace("new.md", &to);
            // Once the move is about to take the name.
            let when = format!("case \"$*\" in *' ./{to}') {theirs};; esac");
            wrap(&server, program, &when, "");
            let vault = server.vault("~/notes");

            let moved = vault.rename(item, &to);

            let what = format!("{item} {to} {theirs}: {moved:?}");
            assert!(matches!(moved, Err(CreateError::Exists)), "{what}");
            // The other program may have taken the old name too, where the disk says so.
            let found = names(&server, "notes");
            assert!(
                found.iter().all(|name| !name.starts_with('.')),
                "{what} {found:?}"
            );
            let mine = found.iter().filter(|name| {
                let inner = if item == "old" { "/a.md" } else { "" };
                let file = server.path(&format!("home/notes/{name}{inner}"));
                name.starts_with(item) && fs::read_to_string(file).is_ok_and(|text| text == "mine")
            });
            assert!(mine.count() == 1, "{what} {found:?}");
            if theirs.starts_with("printf") && !alike {
                assert_eq!(read(&server, "notes/new.md"), "theirs", "{what}");
            } else if !alike {
                assert!(names(&server, "notes/new.md").is_empty(), "{what}");
            }
        }
    }
}

#[test]
fn a_save_by_another_program_during_the_move_is_not_lost() {
    let server = Server::new("");
    server.write("notes/old.md", "mine");
    let save = "printf theirs >\"$HOME/x\" && /bin/mv \"$HOME/x\" \"$HOME/notes/old.md\"";
    wrap(&server, "ln", "", save);
    let vault = server.vault("~/notes");

    vault.rename("old.md", "new.md").unwrap();

    assert_eq!(names(&server, "notes"), ["new.md"]);
    assert_eq!(read(&server, "notes/new.md"), "theirs");
    assert_eq!(vault.read("new.md").unwrap().as_deref(), Some("theirs"));
}

#[test]
fn a_move_that_is_cut_off_anywhere_loses_nothing() {
    // Nothing goes on after that.
    let die = "{ kill -9 $PPID; exit 1; }";
    for (from, to) in [
        ("old.md", "x/new.md"),
        ("old", "x/new"),
        ("old.md", "OLD.md"),
        ("old", "OLD"),
    ] {
        for program in ["mkdir", "ln", "mv", "rm"] {
            for early in [true, false] {
                let server = Server::new("");
                server.write("notes/old.md", "text");
                server.write("notes/old/a.md", "text");
                let (before, after) = if early { (die, "") } else { ("", die) };
                wrap(&server, program, before, after);
                let vault = server.vault("~/notes");
                let moved = vault.rename(from, to);
                let what = format!("{from} {to} {program} {early}: {moved:?}");
                assert!(
                    moved.is_ok() || is_problem(moved.as_ref().unwrap_err()),
                    "{what}"
                );

                unwrap(&server);
                // The app was started again.
                let entries = listed(&server.vault("~/notes"));

                let inner = if from == "old" { "/a.md" } else { "" };
                let there: Vec<_> = [from, to]
                    .into_iter()
                    .filter(|path| entries.iter().any(|entry| entry == path))
                    .collect();
                assert!(!there.is_empty(), "{what} {entries:?}");
                for path in there {
                    assert_eq!(
                        read(&server, &format!("notes/{path}{inner}")),
                        "text",
                        "{what}"
                    );
                }
                let hidden = |name: &String| name.starts_with('.');
                assert!(!names(&server, "notes").iter().any(hidden), "{what}");
            }
        }
    }
}

#[test]
fn a_move_is_never_done_twice() {
    // The answer is lost, and by the next connection the item is gone from its place.
    let server = Server::new("");
    server.write("notes/old.md", "text");
    let vault = server.vault("~/notes");
    vault.entries().unwrap();
    wrap(&server, "rm", "", "kill -9 $PPID");
    // The connection that is open does not know of it yet.
    let vault = server.vault("~/notes");

    let moved = vault.rename("old.md", "new.md");

    assert!(is_problem(&moved.unwrap_err()));
    assert!(!vault.is_connected());
    unwrap(&server);
    assert_eq!(names(&server, "notes"), ["new.md"]);
}

#[test]
fn a_connection_that_died_before_is_opened_again() {
    let server = Server::new("");
    server.set(&format!("echo $$ >'{}'", server.path("shell").display()));
    server.write("notes/a.md", "a");
    let vault = server.vault("~/notes");
    vault.entries().unwrap();
    let shell = fs::read_to_string(server.path("shell")).unwrap();
    let kill = |pid: &str| std::process::Command::new("kill").arg(pid.trim()).status();
    assert!(kill(&shell).unwrap().success());

    assert_eq!(vault.rename("a.md", "b.md").unwrap(), "b.md");
    assert_eq!(server.connections(), 2);
}

#[test]
fn only_what_is_in_the_vault_is_deleted() {
    let server = Server::new("");
    server.write("outside/a.md", "a");
    server.write("outside/deep/b.md", "b");
    server.write("notes/kept.md", "kept");
    server.write("notes/guide/c.md", "c");
    let notes = server.path("home/notes");
    symlink(server.path("home/outside"), notes.join("link")).unwrap();
    symlink("../../outside", notes.join("guide/link")).unwrap();
    // The Vault itself may be reached through one.
    symlink("notes", server.path("home/alias")).unwrap();
    for (machine, before) in machines(&server) {
        server.set(&before);
        for vault in [server.vault("~/notes"), server.vault("~/alias")] {
            for path in [
                "",
                ".",
                "..",
                "/",
                "./",
                "guide/..",
                "guide/../..",
                "../outside",
                "guide//c.md",
                "../notes",
                "guide/",
                "guide/.",
                "guide\0",
                "link/a.md",
                "link/deep",
                "guide/link/a.md",
                "link/../kept.md",
                "gone.md",
                "gone/a.md",
            ] {
                assert!(vault.delete(path).is_err(), "{machine}: {path}");
            }
        }
    }
    assert_eq!(names(&server, "outside"), ["a.md", "deep"]);
    assert_eq!(names(&server, "notes"), ["guide", "kept.md", "link"]);
    assert_eq!(names(&server, "notes/guide"), ["c.md", "link"]);

    // A symlink in what is deleted goes, and not what it leads to.
    let vault = server.vault("~/alias");
    vault.delete("guide").unwrap();
    assert_eq!(names(&server, "notes"), ["kept.md", "link"]);
    assert_eq!(names(&server, "outside/deep"), ["b.md"]);
    assert_eq!(names(&server, "outside"), ["a.md", "deep"]);
    // Known at once.
    assert_eq!(listed(&vault), ["kept.md"]);
}

/// Its folder becomes a symlink to another place right before the deletion.
#[test]
fn a_folder_that_is_replaced_by_a_symlink_protects_what_is_outside() {
    let server = Server::new("");
    server.write("outside/a.md", "theirs");
    server.write("notes/guide/a.md", "mine");
    let vault = server.vault("~/notes");
    vault.entries().unwrap();
    fs::rename(server.path("home/notes/guide"), server.path("home/moved")).unwrap();
    symlink("../outside", server.path("home/notes/guide")).unwrap();

    assert!(vault.delete("guide/a.md").is_err());

    assert_eq!(read(&server, "outside/a.md"), "theirs");
}

#[test]
fn what_cannot_be_deleted_whole_says_so() {
    let server = Server::new("");
    server.write("notes/guide/a.md", "a");
    server.write("notes/guide/locked/b.md", "b");
    let locked = server.path("home/notes/guide/locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let vault = server.vault("~/notes");

    let error = vault.delete("guide").unwrap_err();

    assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    // What is left is known.
    assert!(listed(&vault).contains(&"guide/locked/b.md".into()));
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_moved_folder_is_known_at_once_and_not_fetched_again() {
    let server = Server::new("");
    for (file, text) in [("a", "one"), ("deep/b", "two")] {
        server.write(&format!("notes/guide/{file}.md"), text);
    }
    let bin = server.path("bin");
    fs::create_dir(&bin).unwrap();
    let log = server.path("read");
    script(
        &bin.join("cat"),
        &format!("echo x >>'{}'\nexec /bin/cat \"$@\"\n", log.display()),
    );
    server.set(&format!("PATH='{}':\"$PATH\"", bin.display()));
    let vault = server.vault("~/notes");
    vault.entries().unwrap();
    let fetched = fs::read_to_string(&log).unwrap();

    vault.rename("guide", "manual").unwrap();

    assert_eq!(
        listed(&vault),
        ["manual", "manual/deep", "manual/deep/b.md", "manual/a.md"]
    );
    assert_eq!(
        vault.read("manual/deep/b.md").unwrap().as_deref(),
        Some("two")
    );
    assert_eq!(
        vault.read("guide/a.md").unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(fs::read_to_string(&log).unwrap(), fetched);
    assert_eq!(server.connections(), 1);
}

const DOWN: &str = "echo 'ssh: connect to host server port 22: Operation timed out' >&2; exit 255";

#[test]
fn without_a_connection_nothing_changes_and_the_copies_are_searched() {
    let server = Server::new("");
    server.write("notes/guide/Setup.md", "one\nfind this line\n");
    server.write("notes/a.md", "[s](guide/Setup.md)");
    server.vault("~/notes").entries().unwrap();
    server.set(DOWN);
    let vault = server.vault("~/notes");

    let drafts = Drafts::new(server.path("drafts"));
    let refused = [
        vault.create_document("b.md").unwrap_err(),
        vault.create_folder("b").unwrap_err(),
        vault.check_rename("a.md", "b.md").unwrap_err(),
        vault.rename("a.md", "b.md").unwrap_err(),
        CreateError::Failed(vault.delete("a.md").unwrap_err()),
        Plan::new(&vault, &drafts, "a.md", "b.md").unwrap_err(),
    ];
    for error in refused {
        let CreateError::Failed(error) = error else {
            panic!("{error:?}");
        };
        assert_eq!(Problem::of(&error).unwrap().kind, ProblemKind::Unreachable);
        assert!(error.to_string().contains("Operation timed out"), "{error}");
    }
    assert_eq!(names(&server, "notes"), ["a.md", "guide"]);

    let documents = vault.documents().unwrap();
    assert_eq!(
        search::by_name(&documents, &Query::new("set")),
        ["guide/Setup.md"]
    );
    let query = Query::new("this line");
    let lines: Vec<_> = search::by_text(&vault, &documents, &query)
        .flatten()
        .collect();
    assert_eq!(lines.len(), 1);
    assert_eq!(
        (&*lines[0].document, &*lines[0].text),
        ("guide/Setup.md", "find this line")
    );
    let mut index = Index::default();
    index.read(&vault, &documents);
    let found = index.backlinks(&Documents::new(documents), "guide/Setup.md");
    assert_eq!(found[0].document, "a.md");
}

/// Has the next connection end when it is about to save the Document at `path` for the first time.
fn cut_at_save(server: &Server, path: &str) {
    let bin = server.path("bin");
    fs::create_dir_all(&bin).unwrap();
    let die = format!("case \"$*\" in *{path}*) kill -9 $PPID; exit 1;; esac");
    script(&bin.join("cp"), &format!("{die}\nexec /bin/cp \"$@\"\n"));
    let once = format!(
        "[ -e '{0}' ] && {{ {DOWN}; }}\ntouch '{0}'",
        server.path("used").display()
    );
    server.set(&format!("{once}\nPATH='{}':\"$PATH\"", bin.display()));
}

#[test]
fn a_move_whose_connection_is_lost_is_finished_once_it_is_back() {
    let server = Server::new("");
    for name in ["a", "b", "c", "d"] {
        server.write(&format!("notes/{name}.md"), "[[note]]");
    }
    server.write("notes/note.md", "");
    server.vault("~/notes").entries().unwrap();
    let drafts = Drafts::new(server.path("drafts"));
    let journal = Journal::new(server.path("moves"));
    cut_at_save(&server, "c.md");
    let vault = server.vault("~/notes");
    // Of a file that is repaired only later.
    let draft = |document: &str| Draft {
        vault: vault.id(),
        document: document.into(),
        base: "[[note]]".into(),
        text: "[[note]] typed".into(),
        pending: Pending::default(),
    };
    drafts.keep(&draft("d.md")).unwrap();
    let mut plan = Plan::new(&vault, &drafts, "note.md", "memo.md").unwrap();

    let not_repaired = plan.carry_out(&vault, &drafts, &journal).unwrap();

    let waiting: Vec<_> = not_repaired.iter().map(|it| &*it.document).collect();
    assert_eq!(waiting, ["c.md", "d.md"]);
    assert!(not_repaired.iter().all(|it| matches!(it.why, Why::Waiting)));
    assert_eq!(read(&server, "notes/b.md"), "[[memo]]");
    assert_eq!(read(&server, "notes/c.md"), "[[note]]");
    // The Vault is shown as it is by now.
    assert!(listed(&vault).contains(&"memo.md".into()));
    let later = drafts.load(&vault.id(), "d.md").unwrap().unwrap();
    assert_eq!(later.text, "[[memo]] typed");

    // Nothing else moves until that is finished, and it waits as long as it takes.
    assert!(journal.has(&vault));
    let error = journal.resume(&vault, &drafts).unwrap_err();
    assert!(Problem::of(&error).is_some());
    assert!(journal.has(&vault));

    server.set("");
    // Changed by another program meanwhile.
    server.write("notes/c.md", "[[note]] theirs");
    // The user typed on.
    let mut typed = later;
    typed.text = "[[memo]] typed on".into();
    drafts.keep(&typed).unwrap();
    let vault = server.vault("~/notes");
    let again = plan.carry_out(&vault, &drafts, &journal);
    assert!(matches!(again, Err(CreateError::Failed(_))), "{again:?}");

    let (mut plan, not_repaired) = journal.resume(&vault, &drafts).unwrap().unwrap();
    assert!(not_repaired.is_empty());
    let not_repaired = plan.repair(&vault, &journal);

    let named: Vec<_> = not_repaired.iter().map(|it| &*it.document).collect();
    assert_eq!(named, ["c.md"]);
    assert!(matches!(not_repaired[0].why, Why::Changed));
    assert_eq!(read(&server, "notes/d.md"), "[[memo]]");
    assert!(!journal.has(&vault));
    let document = Document::open(vault, "d.md".into(), drafts);
    let document = document.unwrap().unwrap();
    assert_eq!(document.text(), "[[memo]] typed on");
    assert_eq!(document.find_conflict().unwrap(), None);
}

#[test]
fn a_move_without_an_answer_is_found_out_once_connected() {
    for arrives in [true, false] {
        let server = Server::new("");
        server.write("notes/a.md", "[[old]]");
        server.write("notes/old.md", "");
        server.vault("~/notes").entries().unwrap();
        let drafts = Drafts::new(server.path("drafts"));
        let journal = Journal::new(server.path("moves"));
        let vault = server.vault("~/notes");
        let mut plan = Plan::new(&vault, &drafts, "old.md", "new.md").unwrap();
        let (before, after) = if arrives {
            ("", "kill -9 $PPID")
        } else {
            ("{ kill -9 $PPID; exit 1; }", "")
        };
        wrap(&server, if arrives { "rm" } else { "ln" }, before, after);
        let vault = server.vault("~/notes");

        let error = plan.carry_out(&vault, &drafts, &journal).unwrap_err();

        assert!(is_problem(&error), "{error:?}");
        assert_eq!(read(&server, "notes/a.md"), "[[old]]");
        unwrap(&server);
        let vault = server.vault("~/notes");
        let resumed = journal.resume(&vault, &drafts).unwrap();
        assert_eq!(resumed.is_some(), arrives);
        if let Some((mut plan, _)) = resumed {
            assert_eq!(plan.path("old.md"), "new.md");
            assert!(plan.repair(&vault, &journal).is_empty());
            assert_eq!(read(&server, "notes/a.md"), "[[new]]");
        }
        assert!(!journal.has(&vault));
    }
}

/// As when the disk of this computer is full.
#[test]
fn a_move_whose_copies_cannot_follow_is_done_all_the_same() {
    let server = Server::new("");
    server.write("notes/a.md", "a");
    server.write("notes/b.md", "[[a]]");
    let copies = server.path("copies");
    let drafts = Drafts::new(server.path("drafts"));
    let journal = Journal::new(server.path("moves"));
    server.vault("~/notes").entries().unwrap();
    // The other Machine is done with the rename when it removes what that took.
    let lock = format!("chmod a-w '{0}' '{0}'/*", copies.display());
    wrap(&server, "rm", "", &lock);
    let vault = server.vault("~/notes");
    let document = Document::open(vault.clone(), "a.md".into(), drafts.clone());
    let document = document.unwrap().unwrap();
    document.set_source("mine");
    document.keep().unwrap();
    let mut plan = Plan::new(&vault, &drafts, "a.md", "old.md").unwrap();

    let moved = plan.carry_out(&vault, &drafts, &journal);

    let unlock = |path: &std::path::Path| {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    };
    unlock(&copies);
    for folder in fs::read_dir(&copies).unwrap() {
        unlock(&folder.unwrap().path());
    }
    moved.unwrap();
    assert_eq!(names(&server, "notes"), ["b.md", "old.md"]);
    assert_eq!(read(&server, "notes/b.md"), "[[old]]");
    assert_eq!(drafts.documents(&vault.id()).unwrap(), ["old.md"]);
    assert!(!journal.has(&vault));
}

/// The plan is made of what the other Machine has now, not of older copies.
#[test]
fn a_link_that_was_just_written_there_is_repaired_too() {
    let server = Server::new("");
    server.write("notes/a.md", "nothing");
    server.write("notes/old.md", "");
    let vault = server.vault("~/notes");
    vault.entries().unwrap();
    server.write("notes/a.md", "[[old]]");
    let drafts = Drafts::new(server.path("drafts"));

    let mut plan = Plan::new(&vault, &drafts, "old.md", "new.md").unwrap();
    let journal = Journal::new(server.path("moves"));
    assert!(
        plan.carry_out(&vault, &drafts, &journal)
            .unwrap()
            .is_empty()
    );

    assert_eq!(read(&server, "notes/a.md"), "[[new]]");
}

#[test]
fn deleting_drops_the_drafts_and_waiting_saves_only_once_it_is_done() {
    let server = Server::new("");
    server.write("notes/a.md", "a");
    let drafts = Drafts::new(server.path("drafts"));
    let vault = server.vault("~/notes");
    vault.entries().unwrap();
    let open = |vault: &Vault| {
        let document = Document::open(vault.clone(), "a.md".into(), drafts.clone());
        document.unwrap().unwrap()
    };
    let document = open(&vault);
    document.set_source("mine");
    document.ask_to_save();
    document.keep().unwrap();
    server.set(DOWN);
    let offline = server.vault("~/notes");
    document::delete(&offline, "a.md", &drafts).unwrap_err();
    assert_eq!(drafts.waiting(&vault.id()).unwrap(), ["a.md"]);

    server.set("");
    document::delete(&vault, "a.md", &drafts).unwrap();
    document.discard_draft().unwrap();

    assert!(drafts.documents(&vault.id()).unwrap().is_empty());
    document.save_asked().unwrap();
    assert!(!server.path("home/notes/a.md").exists());
}
