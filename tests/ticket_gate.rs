//! Runs `scripts/ticket-gate.sh` with the real `task` on a temporary database and repository.
#![cfg(unix)]

use std::fs;
use std::io::Write as _;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};
use tempfile::TempDir;

struct Repo(TempDir);

impl Repo {
    /// A repository without commits, and one ticket. Returns the ticket's uuid too.
    fn new() -> (Self, String) {
        let repo = Self(tempfile::tempdir().unwrap());
        fs::create_dir(repo.0.path().join("data")).unwrap();
        fs::write(repo.0.path().join("taskrc"), "").unwrap();
        repo.run("git", &["init", "-q"], "");
        let id = repo.add("markcenter.a");
        (repo, id)
    }

    fn run(&self, program: &str, args: &[&str], input: &str) -> Output {
        let root = self.0.path();
        let mut child = Command::new(program)
            .args(args)
            .current_dir(root)
            .env("TASKRC", root.join("taskrc"))
            .env("TASKDATA", root.join("data"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // The program may exit without reading its input.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        child.wait_with_output().unwrap()
    }

    fn gate(&self, args: &[&str]) -> Output {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/ticket-gate.sh");
        self.run(script, args, "")
    }

    /// Whether the hook lets an agent run `command`.
    fn allows(&self, command: &str) -> bool {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/ticket-gate.sh");
        let input = json!({"tool_input": {"command": command}}).to_string();
        let output = self.run(script, &["bash"], &input);
        match output.status.code() {
            Some(0) => true,
            Some(2) => false,
            _ => panic!("{output:?}"),
        }
    }

    fn add(&self, project: &str) -> String {
        let project = format!("project:{project}");
        self.run("task", &["add", &project, "a ticket"], "");
        let tasks = self.export(&[&project]);
        tasks[0]["uuid"].as_str().unwrap().to_owned()
    }

    fn export(&self, filter: &[&str]) -> Value {
        let args = [&["rc.verbose=nothing"], filter, &["export"]].concat();
        serde_json::from_slice(&self.run("task", &args, "").stdout).unwrap()
    }

    fn commit(&self, file: &str, id: &str) {
        let path = self.0.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
        self.run("git", &["add", file], "");
        let output = self.git_commit(".", &format!("Change\n\nTicket: {id}"), &[]);
        assert!(output.status.success(), "{output:?}");
    }

    /// Commits in the checkout `dir` of the repository, with `config` added to git's.
    fn git_commit(&self, dir: &str, message: &str, config: &[&str]) -> Output {
        let identity = ["-c", "user.name=a", "-c", "user.email=a@example.com"];
        let commit = ["-C", dir, "commit", "--allow-empty", "-qm", message];
        self.run("git", &[&identity, config, &commit].concat(), "")
    }

    /// Commits through the hooks of this repo, as every checkout of it does.
    fn hooked_commit(&self, dir: &str, message: &str) -> Output {
        // Git runs the hook in the temporary checkout, which has no scripts of its own.
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts");
        let link = self.0.path().join(dir).join("scripts");
        if !link.exists() {
            std::os::unix::fs::symlink(script, link).unwrap();
        }
        let hooks = concat!("core.hooksPath=", env!("CARGO_MANIFEST_DIR"), "/.githooks");
        self.git_commit(dir, message, &["-c", hooks])
    }
}

#[test]
fn finish_keeps_a_copy_of_the_files_and_completes_the_ticket() {
    let (repo, id) = Repo::new();
    repo.commit("src/a.rs", &id);
    for name in ["the screen.PNG", "tests.log"] {
        fs::write(repo.0.path().join(name), name).unwrap();
    }

    let output = repo.gate(&[
        "finish",
        &id[..8],
        "Done: it works",
        "the screen.PNG",
        "tests.log",
    ]);

    assert!(output.status.success(), "{output:?}");
    let ticket = &repo.export(&[&id])[0];
    assert_eq!(ticket["status"], "completed");
    let text = ticket["annotations"][0]["description"].as_str().unwrap();
    let [note, image, log] = text.lines().collect::<Vec<_>>()[..] else {
        panic!("{text}");
    };
    assert_eq!(note, "Done: it works");
    assert_eq!(fs::read_to_string(image).unwrap(), "the screen.PNG");
    let log = log.strip_prefix("[tests.log](<").unwrap();
    let log = log.strip_suffix(">)").unwrap();
    assert_eq!(fs::read_to_string(log).unwrap(), "tests.log");
}

#[test]
fn finish_refuses_a_change_of_the_app_without_a_file() {
    let (repo, id) = Repo::new();
    repo.commit("src/a.rs", &id);

    let output = repo.gate(&["finish", &id, "Merged into develop"]);

    assert!(!output.status.success());
    let ticket = &repo.export(&[&id])[0];
    assert_eq!(ticket["status"], "pending");
    assert!(ticket["annotations"].is_null());

    // A file attached earlier counts.
    fs::write(repo.0.path().join("a.log"), "ok").unwrap();
    assert!(
        repo.gate(&["attach", &id, "Tests", "a.log"])
            .status
            .success()
    );
    assert!(repo.gate(&["finish", &id, "Done"]).status.success());
    assert_eq!(repo.export(&[&id])[0]["status"], "completed");
}

#[test]
fn finish_takes_other_work_without_a_file_but_not_without_an_outcome() {
    let (repo, id) = Repo::new();
    repo.commit("docs/a.md", &id);

    assert!(!repo.gate(&["finish", &id]).status.success());
    assert!(
        !repo
            .gate(&["finish", &id, "Done", "missing.png"])
            .status
            .success()
    );
    assert_eq!(repo.export(&[&id])[0]["status"], "pending");
    assert!(repo.gate(&["finish", &id, "Done"]).status.success());
    assert_eq!(repo.export(&[&id])[0]["status"], "completed");
}

#[test]
fn the_hook_refuses_the_target_directory_of_another_checkout() {
    let (repo, _) = Repo::new();
    let root = repo.0.path().canonicalize().unwrap();
    let root = root.display();

    for command in [
        format!("CARGO_TARGET_DIR={root}/target cargo test --release"),
        format!("export CARGO_TARGET_DIR=\"{root}/target\"; cargo build"),
        format!("cargo build --target-dir {root}/.claude/worktrees/a/target"),
        "CARGO_TARGET_DIR=../../../target cargo test".to_owned(),
    ] {
        assert!(!repo.allows(&command), "{command}");
    }
    for command in [
        "CARGO_TARGET_DIR=/tmp/a/target cargo test".to_owned(),
        format!("ls {root}/target"),
    ] {
        assert!(repo.allows(&command), "{command}");
    }
}

/// The hook clones files, which only APFS can.
#[cfg(target_os = "macos")]
#[test]
fn a_new_worktree_has_the_compiled_dependencies_but_not_the_app() {
    let (repo, id) = Repo::new();
    repo.commit("a", &id);
    for name in ["gpui", "markcenter"] {
        let built = repo.0.path().join("target/release/build").join(name);
        fs::create_dir_all(&built).unwrap();
        fs::write(built.join("lib"), name).unwrap();
    }
    let hooks = concat!("core.hooksPath=", env!("CARGO_MANIFEST_DIR"), "/.githooks");

    let output = repo.run("git", &["-c", hooks, "worktree", "add", "w"], "");

    assert!(output.status.success(), "{output:?}");
    let built = repo.0.path().join("w/target/release/build");
    assert_eq!(fs::read_to_string(built.join("gpui/lib")).unwrap(), "gpui");
    assert!(!built.join("markcenter").exists());
}

#[test]
fn a_merge_removes_only_worktrees_whose_work_is_merged() {
    let (repo, id) = Repo::new();
    repo.commit("a", &id);
    let git = |args: &[&str]| {
        let output = repo.run("git", args, "");
        assert!(output.status.success(), "{output:?}");
    };
    git(&["branch", "-M", "develop"]);
    git(&["config", "user.name", "a"]);
    git(&["config", "user.email", "a@example.com"]);
    let merged = ["done", "forwarded"];
    let kept = ["new", "open", "dirty", "restarted"];
    let folder = |name: &str| format!(".claude/worktrees/{name}");
    for name in merged.into_iter().chain(kept) {
        let branch = format!("feat/{name}");
        git(&["worktree", "add", "-qb", &branch, &folder(name), "develop"]);
    }
    let commit = |name: &str| {
        let output = repo.git_commit(&folder(name), name, &[]);
        assert!(output.status.success(), "{output:?}");
    };
    // The first one moves develop on by itself.
    commit("forwarded");
    git(&["merge", "-q", "feat/forwarded"]);
    for name in ["done", "dirty", "open"] {
        commit(name);
    }
    fs::write(repo.0.path().join(folder("dirty")).join("b"), "").unwrap();
    git(&["merge", "-q", "feat/done", "-m", "Merge"]);
    git(&["merge", "-q", "feat/dirty", "-m", "Merge"]);
    git(&[
        "-C",
        &folder("restarted"),
        "reset",
        "-q",
        "--hard",
        "develop",
    ]);

    // As git runs a hook: in the folder as the system calls it.
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/ticket-gate.sh");
    let hook = ["-c", "cd -P . && exec \"$0\" post-merge", script];
    let output = repo.run("sh", &hook, "");

    assert!(output.status.success(), "{output:?}");
    let left = |name: &str| {
        let branch = repo.run(
            "git",
            &["rev-parse", "-q", "--verify", &format!("feat/{name}")],
            "",
        );
        let folder = repo.0.path().join(folder(name)).exists();
        assert_eq!(folder, branch.status.success(), "{name}");
        folder
    };
    assert_eq!(merged.map(left), [false; 2]);
    assert_eq!(kept.map(left), [true; 4]);
}

#[test]
fn the_hook_refuses_only_task_done_on_a_ticket_of_this_repo() {
    let (repo, id) = Repo::new();
    let other = repo.add("advisor.b");

    for command in [
        format!("task rc.confirmation=off {id} done"),
        format!("git merge x && task {} done", &id[..8]),
        "for i in a b; do task $i done; done".to_owned(),
        "cd x\ntask 1 done".to_owned(),
    ] {
        assert!(!repo.allows(&command), "{command}");
    }
    for command in [
        format!("task rc.confirmation=off {other} done"),
        format!("task {id} annotate -- \"it is done now\""),
        format!("scripts/ticket-gate.sh finish {id} \"task is done\""),
        "for i in a b; do task $i start; done".to_owned(),
        "for i in a b; do task $i start\ndone".to_owned(),
        format!("git commit -m 'Refuse task {id} done'"),
        "cargo test".to_owned(),
    ] {
        assert!(repo.allows(&command), "{command}");
    }
}

#[test]
fn a_commit_needs_a_worktree_and_the_trailer_of_a_started_ticket() {
    let (repo, id) = Repo::new();
    repo.commit("a", &id);
    repo.run("git", &["worktree", "add", "-qb", "feat/w", "w"], "");
    let named = format!("Change\n\nTicket: {id}");
    let refused = |dir, message: &str, reason: &str| {
        let output = repo.hooked_commit(dir, message);
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(!output.status.success() && said.contains(reason), "{said}");
    };

    refused("w", "Change", "needs a trailer");
    refused("w", &named, "not a started markcenter ticket");
    repo.run("task", &["rc.confirmation=off", &id, "start"], "");
    let output = repo.hooked_commit("w", &named);
    assert!(output.status.success(), "{output:?}");

    refused(".", &named, "Commit on a work branch");
    repo.run("git", &["switch", "-qc", "feat/main"], "");
    refused(".", &named, "Commit in a worktree");
}

#[test]
fn the_history_needs_a_trailer_on_every_commit() {
    let (repo, id) = Repo::new();
    repo.commit("a", &id);
    assert!(repo.gate(&["history"]).status.success());

    assert!(repo.git_commit(".", "No ticket", &[]).status.success());

    let output = repo.gate(&["history"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("No ticket"));
}
