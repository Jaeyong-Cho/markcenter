//! Which hosts the user can choose from.

use std::fs;
use std::path::Path;

use markcenter::ssh_config::hosts;

/// Writes `~/.ssh/<name>` of the `home` folder.
fn write(home: &Path, name: &str, text: &str) {
    let file = home.join(".ssh").join(name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

#[test]
fn hosts_are_listed_once_without_patterns_and_repositories() {
    let home = tempfile::tempdir().unwrap();
    assert!(hosts(home.path()).is_empty());
    let text = "# Host no\n\
        Host b a # comment\r\n  HostName 10.0.0.1\n  User me\n\
        host=\"c\"\n\
        Host github.com gitlab.com\n\tUser git\n\
        Host *.lan d? !e a\n\
        Match host f\n  User git\n\
        Host *\n  User git\n";
    write(home.path(), "config", text);

    assert_eq!(hosts(home.path()), ["b", "a", "c"]);
}

#[test]
fn included_files_are_followed() {
    let home = tempfile::tempdir().unwrap();
    let text = "Include conf.d/* ~/.ssh/more missing\nHost last\n";
    write(home.path(), "config", text);
    write(home.path(), "conf.d/1", "Host one\n");
    write(home.path(), "conf.d/2", "Host two\n");
    // One that includes itself comes to an end.
    write(home.path(), "more", "Host three\nInclude more\n");

    assert_eq!(hosts(home.path()), ["one", "two", "three", "last"]);
}
