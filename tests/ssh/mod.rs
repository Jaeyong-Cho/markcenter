//! Another Machine, played by this computer: in place of `ssh`, a program that has a local shell
//! run the command. Never connects to anything.
#![allow(dead_code, reason = "each test file uses a part of it")]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::Duration;

use markcenter::remote::Place;
use markcenter::vault::Vault;
use tempfile::TempDir;

/// Joins the words of the command and lets a shell read them, as `ssh` does.
pub const RUN: &str = "while [ \"$1\" != -- ]; do shift; done\nshift 2\nexec sh -c \"$*\"\n";

/// What the tests share. Gone with the temporary files of the system.
static SHARED: LazyLock<PathBuf> = LazyLock::new(|| {
    let dir = tempfile::tempdir().unwrap().keep();
    script(&dir.join("ssh"), RUN);
    dir
});

/// The Vault in a `folder` of the other Machine, without copies.
pub fn open(folder: &Path) -> Vault {
    let copies = tempfile::tempdir_in(&*SHARED).unwrap().keep();
    Vault::remote(place(folder, &SHARED.join("ssh"), &copies))
}

pub fn place(folder: &Path, ssh: &Path, copies: &Path) -> Place {
    Place {
        host: "server".into(),
        path: folder.to_str().unwrap().into(),
        ssh: ssh.into(),
        timeout: Duration::from_secs(20),
        copies: copies.into(),
    }
}

/// Has another process write a program: Linux does not run a file that this one may still have
/// open for writing in another thread.
pub fn script(path: &Path, body: &str) {
    let written = Command::new("sh")
        .args([
            "-c",
            "printf '#!/bin/sh\\n%s' \"$2\" >\"$1\" && chmod +x \"$1\"",
            "sh",
        ])
        .arg(path)
        .arg(body)
        .status();
    assert!(written.unwrap().success());
}

/// Another Machine of its own for one test, with a home folder.
pub struct Server {
    pub dir: TempDir,
}

impl Server {
    /// `ssh` goes on with `RUN` after the shell commands in `before`.
    pub fn new(before: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("home")).unwrap();
        let server = Self { dir };
        server.set(before);
        server
    }

    /// Has the next connections run the shell commands in `before`.
    pub fn set(&self, before: &str) {
        let dir = self.dir.path().display();
        let start = format!("echo >>'{dir}/connections'\nexport HOME='{dir}/home'\n");
        // Replaced, since a shell reads its script bit by bit.
        script(&self.path("ssh.new"), &format!("{start}{before}\n{RUN}"));
        fs::rename(self.path("ssh.new"), self.path("ssh")).unwrap();
    }

    pub fn path(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    /// Writes a file below the home folder.
    pub fn write(&self, file: &str, text: impl AsRef<[u8]>) {
        let file = self.path("home").join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    /// How often `ssh` was run.
    pub fn connections(&self) -> usize {
        let log = fs::read_to_string(self.path("connections"));
        log.unwrap_or_default().lines().count()
    }

    /// Where the Vault at `path` is.
    pub fn place(&self, path: &str) -> Place {
        place(Path::new(path), &self.path("ssh"), &self.path("copies"))
    }

    pub fn vault(&self, path: &str) -> Vault {
        Vault::remote(self.place(path))
    }
}

/// Every kind of Machine that this computer can play: what to run before `ssh` goes on. Each has
/// a folder of its own for programs, `bin`.
pub fn machines(server: &Server) -> Vec<(&'static str, String)> {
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
        for program in [
            "sh", "find", "cat", "ls", "stat", "git", "cmp", "cp", "df", "ln", "mkdir", "mv", "rm",
            "rmdir", "wc",
        ] {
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
