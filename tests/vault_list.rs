//! The file that lists the Vaults, which both the app and the user edit.

use std::fs;
use std::path::PathBuf;

use markcenter::vault_list::VaultList;
use tempfile::TempDir;

/// A list kept in a new directory, whose file holds `text`, or is missing.
fn list(text: Option<&str>) -> (TempDir, VaultList) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("markcenter").join("config.toml");
    if let Some(text) = text {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, text).unwrap();
    }
    let home = Some(root("home"));
    (dir, VaultList { file, home })
}

/// An absolute path on this system.
fn root(path: &str) -> PathBuf {
    let root = if cfg!(windows) { "C:/" } else { "/" };
    PathBuf::from(root).join(path)
}

#[test]
fn added_vaults_are_listed_in_order_once() {
    let (_dir, list) = list(None);
    assert_eq!(list.load().unwrap(), [] as [PathBuf; 0]);

    for name in ["work \"docs\"", "문서", "work \"docs\""] {
        list.add(&root(name)).unwrap();
    }

    assert_eq!(list.load().unwrap(), [root("work \"docs\""), root("문서")]);
}

#[test]
fn a_file_written_by_hand_can_name_the_home_folder() {
    let (_dir, list) = list(Some(
        "[[vaults]]\npath = '~/notes'\n\n[[vaults]]\npath = '~'\n",
    ));

    let home = root("home");
    assert_eq!(list.load().unwrap(), [home.join("notes"), home.clone()]);

    // It is the same Vault by its full path.
    let text = fs::read_to_string(&list.file).unwrap();
    list.add(&home.join("notes")).unwrap();
    assert_eq!(fs::read_to_string(&list.file).unwrap(), text);
    list.remove(&home.join("notes")).unwrap();
    assert_eq!(list.load().unwrap(), [home]);
}

#[test]
fn adding_keeps_what_the_user_wrote() {
    let text = "# My vaults\n\n# At home\n[[vaults]]\npath = '~/notes' # daily\n";
    let (_dir, list) = list(Some(text));

    list.add(&root("work")).unwrap();

    let added = format!("\n[[vaults]]\npath = {:?}\n", root("work"));
    assert_eq!(
        fs::read_to_string(&list.file).unwrap(),
        format!("{text}{added}")
    );
}

#[test]
fn removing_keeps_every_comment_on_a_line_of_its_own() {
    let (_dir, list) = list(Some(
        "# My vaults\n\n# At home\n[[vaults]]\n# Synced\npath = '~/notes'\n\n\
         # At work\n[[vaults]]\npath = '~/work'\n\n# The end\n",
    ));
    let home = root("home");

    list.remove(&home.join("notes")).unwrap();
    assert_eq!(
        fs::read_to_string(&list.file).unwrap(),
        "# My vaults\n\n# At home\n# Synced\n\n# At work\n[[vaults]]\npath = '~/work'\n\n# The end\n"
    );

    list.remove(&home.join("work")).unwrap();
    assert_eq!(
        fs::read_to_string(&list.file).unwrap(),
        "# My vaults\n\n# At home\n# Synced\n\n# At work\n\n# The end\n"
    );

    // The next Vault goes below them.
    list.add(&home.join("new")).unwrap();
    assert!(fs::read_to_string(&list.file).unwrap().starts_with(
        "# My vaults\n\n# At home\n# Synced\n\n# At work\n\n# The end\n\n[[vaults]]\n"
    ));
}

#[test]
fn a_file_the_app_cannot_read_is_explained_and_left_alone() {
    for (text, said) in [
        ("[[vaults]\npath = '~/a'\n", "line 1"),
        ("[[vaults]]\nfolder = '~/a'\n", "folder"),
        ("[[vaults]]\npath = 'a'\n", "absolute"),
        ("vaults = [{ path = '~/a' }]\n", "[[vaults]]"),
    ] {
        let (_dir, list) = list(Some(text));

        for error in [
            list.load().unwrap_err(),
            list.add(&root("b")).unwrap_err(),
            list.remove(&root("home/a")).unwrap_err(),
        ] {
            assert!(error.to_string().contains(said), "{error}");
        }
        assert_eq!(fs::read_to_string(&list.file).unwrap(), text);
    }
}
