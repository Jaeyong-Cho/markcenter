use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::thread;

use markcenter::update::{Repository, Version, newer};

fn version(text: &str) -> Version {
    text.parse().unwrap()
}

fn release(tag: &str) -> String {
    format!("https://github.com/Jaeyong-Cho/markcenter/releases/tag/{tag}")
}

/// A repository whose server gives `answer` to one request.
fn repository(answer: String) -> Repository {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let pages = format!("http://{}", server.local_addr().unwrap());
    thread::spawn(move || {
        let (mut client, _) = server.accept().unwrap();
        let mut request = [0; 4096];
        let read = client.read(&mut request).unwrap();
        assert!(request[..read].starts_with(b"GET /releases/latest "));
        client.write_all(answer.as_bytes()).unwrap();
    });
    Repository {
        pages,
        files: String::new(),
    }
}

fn redirect(tag: &str) -> String {
    format!(
        "HTTP/1.1 302 Found\r\nLocation: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        release(tag)
    )
}

#[test]
fn a_newer_release_is_an_update() {
    for (current, latest) in [("0.3.0", "0.3.1"), ("0.9.0", "0.10.0"), ("0.9.9", "1.0.0")] {
        let found = newer(version(current), &release(&format!("v{latest}")));
        assert_eq!(
            found.map(|found| found.to_string()).as_deref(),
            Some(latest)
        );
    }
}

#[test]
fn an_equal_or_older_release_is_no_update() {
    for tag in ["v0.3.0", "v0.2.9"] {
        assert_eq!(newer(version("0.3.0"), &release(tag)), None, "{tag}");
    }
}

#[test]
fn an_unreadable_address_is_no_update() {
    for url in [
        "",
        // Where GitHub leads while there is no release.
        "https://github.com/Jaeyong-Cho/markcenter/releases",
        &release("v1.0"),
        &release("v1.0.0.0"),
        &release("vnext"),
    ] {
        assert_eq!(newer(version("0.3.0"), url), None, "{url}");
    }
}

#[test]
fn a_check_finds_the_release_that_the_server_calls_latest() {
    let found = repository(redirect("v999.0.0")).check().unwrap();
    assert_eq!(found, Some(version("999.0.0")));

    let found = repository(redirect("v0.0.1")).check().unwrap();
    assert_eq!(found, None);
}

#[test]
fn a_check_that_the_server_refuses_says_why() {
    let refusal = "HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let error = repository(refusal.into()).check().unwrap_err();
    assert!(error.to_string().contains("503"), "{error}");
}

/// A script stands in for the one of the release, so nothing is installed.
#[cfg(unix)]
mod install {
    use std::fs;
    use std::path::Path;

    use super::*;

    fn publish(directory: &Path, script: &str) -> Repository {
        let tag = directory.join("v1.2.3");
        fs::create_dir(&tag).unwrap();
        fs::write(tag.join("install.sh"), script).unwrap();
        Repository {
            pages: String::new(),
            files: format!("file://{}", directory.display()),
        }
    }

    #[test]
    fn runs_the_script_of_the_release() {
        let directory = tempfile::tempdir().unwrap();
        let ran = directory.path().join("ran");
        let script = format!("touch '{}'", ran.display());
        let repository = publish(directory.path(), &script);

        let app = repository.install(version("1.2.3")).unwrap();

        assert!(ran.exists());
        let ending = if cfg!(target_os = "macos") {
            "/Applications/markcenter.app"
        } else {
            ".local/bin/markcenter"
        };
        assert!(app.ends_with(ending), "{app:?}");
    }

    #[test]
    fn a_failure_gives_the_last_thing_the_script_said() {
        let directory = tempfile::tempdir().unwrap();
        let script = "printf '10%%\\r50%%\\r\\ndisk full\\n' >&2; exit 1";
        let repository = publish(directory.path(), script);

        let error = repository.install(version("1.2.3")).unwrap_err();

        assert_eq!(error.to_string(), "disk full");
    }

    #[test]
    fn a_release_without_a_script_is_a_failure() {
        let directory = tempfile::tempdir().unwrap();
        let repository = publish(directory.path(), "");

        assert!(repository.install(version("9.9.9")).is_err());
    }
}
