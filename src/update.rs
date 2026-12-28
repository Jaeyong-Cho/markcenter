//! Finds a newer release and installs it. Independent of GPUI.

use std::fmt;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::str::FromStr;

use crate::language::tr;

/// A release's `major.minor.patch`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u64, u64, u64);

impl Version {
    /// That of the running app.
    pub fn current() -> Self {
        env!("CARGO_PKG_VERSION")
            .parse()
            .expect("Cargo.toml holds a major.minor.patch version")
    }
}

impl FromStr for Version {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let mut parts = text.split('.').map(|part| part.parse().map_err(drop));
        let mut next = || parts.next().ok_or(())?;
        let version = Self(next()?, next()?, next()?);
        parts.next().is_none().then_some(version).ok_or(())
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// The version of the release page `url`, if it is newer than `current`.
pub fn newer(current: Version, url: &str) -> Option<Version> {
    let (_, version) = url.rsplit_once("/releases/tag/v")?;
    version.parse().ok().filter(|version| *version > current)
}

/// Where the releases are. Tests name a server of their own.
pub struct Repository {
    /// The address of its web pages.
    pub pages: String,
    /// The address under which each tag has its files.
    pub files: String,
}

impl Default for Repository {
    fn default() -> Self {
        Self {
            pages: "https://github.com/Jaeyong-Cho/markcenter".into(),
            files: "https://raw.githubusercontent.com/Jaeyong-Cho/markcenter".into(),
        }
    }
}

impl Repository {
    /// The latest release, if it is newer than the running app.
    pub fn check(&self) -> io::Result<Option<Version>> {
        let discard = if cfg!(windows) {
            // What a previous update set aside, which could not be removed while it ran.
            let _ = fs::remove_file(std::env::current_exe()?.with_extension("old"));
            "NUL"
        } else {
            "/dev/null"
        };
        // Where this redirects to names the latest release.
        let url = run(Command::new("curl")
            .args(["-fsS", "--max-time", "30", "-o", discard])
            .args(["-w", "%{redirect_url}"])
            .arg(format!("{}/releases/latest", self.pages)))?;
        Ok(newer(Version::current(), &url))
    }

    /// Installs the release and returns the path to restart the app from.
    pub fn install(&self, version: Version) -> io::Result<PathBuf> {
        let script = format!("{}/v{version}/install", self.files);
        let (path, mut command) = if cfg!(windows) {
            let data = dirs::data_local_dir().ok_or_else(|| {
                io::Error::other(tr(
                    "The local application data directory was not found.",
                    "로컬 애플리케이션 데이터 디렉터리를 찾을 수 없습니다.",
                ))
            })?;
            (
                data.join(r"Programs\markcenter\markcenter.exe"),
                powershell(&format!(
                    "Invoke-RestMethod '{script}.ps1' | Invoke-Expression"
                )),
            )
        } else {
            let path = if cfg!(target_os = "macos") {
                "/Applications/markcenter.app".into()
            } else {
                let home = dirs::home_dir().ok_or_else(|| {
                    io::Error::other(tr(
                        "The home directory was not found.",
                        "홈 디렉터리를 찾을 수 없습니다.",
                    ))
                })?;
                home.join(".local/bin/markcenter")
            };
            let mut bash = Command::new("bash");
            bash.args(["-c", r#"set -o pipefail; curl -fsSL "$0" | bash"#])
                .arg(format!("{script}.sh"));
            (path, bash)
        };
        run(&mut command)?;
        Ok(path)
    }
}

/// Runs `script` in the PowerShell that every Windows has. A failure says why on one line.
pub fn powershell(script: &str) -> Command {
    // With the TLS 1.2 that GitHub asks for, which an old PowerShell leaves off.
    let script = format!(
        r#"$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
try {{
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
{script}
}}
catch {{
    # On one line, since the app shows the last one.
    [Console]::Error.WriteLine(($_.Exception.Message -replace '\s+', ' '))
    exit 1
}}"#
    );
    let mut command = Command::new("powershell.exe");
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        // That of a PowerShell 7 which started the app would hide the modules of this one.
        .env_remove("PSModulePath");
    command
}

/// What the command printed, or the last thing it said when it failed.
fn run(command: &mut Command) -> io::Result<String> {
    // The app has no console, so Windows would open one for the child.
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(command, CREATE_NO_WINDOW);
    }
    let output = command.output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        // curl redraws its progress bar with `\r`.
        let said = stderr
            .split(['\r', '\n'])
            .map(str::trim)
            .rfind(|line| !line.is_empty());
        return Err(io::Error::other(
            said.map_or_else(|| output.status.to_string(), str::to_owned),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
