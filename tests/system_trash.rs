//! What is deleted reaches the trash of Linux and Windows. Only in CI, so that the trash of a
//! developer stays as it is. macOS cannot list its trash.
#![cfg(any(target_os = "linux", windows))]

use std::env;
use std::fs;

use markcenter::vault::Vault;
use trash::TrashItemSize;
use trash::os_limited::{list, metadata, purge_all};

#[test]
fn what_is_deleted_goes_to_the_trash_of_the_system() {
    if env::var_os("CI").is_none() {
        eprintln!("skipped: runs only where CI is set");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("첫 글.md"), "text").unwrap();
    fs::create_dir(dir.path().join("guide")).unwrap();
    fs::write(dir.path().join("guide/a.md"), "a").unwrap();
    let vault = Vault::local(dir.path());

    vault.delete("첫 글.md").unwrap();
    vault.delete("guide").unwrap();

    // The name of the folder is random. Its path may be written in another way.
    let mut items = list().unwrap();
    items.retain(|item| item.original_parent.file_name() == dir.path().file_name());
    items.sort_by(|a, b| a.name.cmp(&b.name));
    let found: Vec<_> = items
        .iter()
        .map(|item| (item.name.clone(), metadata(item).map(|data| data.size)))
        .collect();
    // Before anything can fail, so that nothing is left there.
    purge_all(&items).unwrap();

    let [(folder, in_folder), (document, in_document)] = &found[..] else {
        panic!("{found:?}");
    };
    assert_eq!(folder, "guide");
    assert!(
        matches!(in_folder, Ok(TrashItemSize::Entries(1))),
        "{found:?}"
    );
    assert_eq!(document, "첫 글.md");
    assert!(
        matches!(in_document, Ok(TrashItemSize::Bytes(4))),
        "{found:?}"
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}
