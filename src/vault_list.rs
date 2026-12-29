//! The Vaults that the user has registered, in a file that the user also edits. Independent of
//! GPUI.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use toml_edit::{ArrayOfTables, DocumentMut, Item, RawString, Table, value};

use crate::vault::Address;

/// The TOML file that lists the Vaults. It is read anew each time, since the user may have edited
/// it meanwhile.
pub struct VaultList {
    pub file: PathBuf,
    /// What a leading `~` stands for.
    pub home: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(default)]
    vaults: Vec<VaultSettings>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VaultSettings {
    host: Option<String>,
    path: String,
}

impl VaultList {
    /// Where the Vaults are, in the order of the file. None when the file is missing.
    pub fn load(&self) -> io::Result<Vec<Address>> {
        Ok(self.read()?.1)
    }

    /// Adds the `vault` at the end, unless it is listed. Returns its address as the list has it.
    pub fn add(&self, vault: &Address) -> io::Result<Address> {
        let (mut document, vaults) = self.read()?;
        let path = vault.path.to_str().ok_or_else(|| {
            io::Error::other(format!("{}: the path is not Unicode", vault.path.display()))
        })?;
        let vault = match &vault.host {
            None => vault.clone(),
            Some(host) => remote(host, path)?,
        };
        if vaults.contains(&vault) {
            return Ok(vault);
        }
        let mut table = Table::new();
        if let Some(host) = &vault.host {
            table.insert("host", value(host));
        }
        table.insert("path", value(path));
        if vaults.is_empty() {
            // What the file holds is all comments, which would end up below the Vault.
            let comments = text(Some(document.trailing()));
            if !comments.is_empty() {
                table.decor_mut().set_prefix(format!("{comments}\n"));
                document.set_trailing("");
            }
        }
        tables(&mut document).push(table);
        self.write(&document)?;
        Ok(vault)
    }

    /// Takes the `vault` off the list. Its files stay, and so do the comments around it.
    pub fn remove(&self, vault: &Address) -> io::Result<()> {
        let (mut document, vaults) = self.read()?;
        // From the end, so that the places before it stay valid.
        for ix in (0..vaults.len()).rev().filter(|ix| vaults[*ix] == *vault) {
            let tables = tables(&mut document);
            let removed = tables.remove(ix);
            let above_keys = removed.iter().filter_map(|(key, _)| removed.key(key));
            let above_keys: String = above_keys
                .map(|key| text(key.leaf_decor().prefix()))
                .collect();
            let comments = text(removed.decor().prefix()) + &above_keys;
            match tables.get_mut(ix) {
                Some(next) => {
                    let comments = comments + &text(next.decor().prefix());
                    next.decor_mut().set_prefix(comments);
                }
                None => {
                    let comments = comments + &text(Some(document.trailing()));
                    document.set_trailing(comments);
                }
            }
        }
        self.write(&document)
    }

    /// The file, and the Vaults that it lists.
    fn read(&self) -> io::Result<(DocumentMut, Vec<Address>)> {
        let text = match fs::read_to_string(&self.file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            read => read?,
        };
        // Its messages name the line and show it.
        let document: DocumentMut = text.parse().map_err(io::Error::other)?;
        let settings: Settings = toml::from_str(&text).map_err(io::Error::other)?;
        // The same to TOML, but `add` and `remove` know only one of the two.
        if document.get("vaults").is_some_and(Item::is_value) {
            return Err(io::Error::other("write each vault below a line [[vaults]]"));
        }
        let vaults = settings.vaults.iter().map(|vault| match &vault.host {
            None => self.folder(&vault.path).map(Address::from),
            Some(host) => remote(host, &vault.path),
        });
        Ok((document, vaults.collect::<io::Result<_>>()?))
    }

    fn folder(&self, path: &str) -> io::Result<PathBuf> {
        let folder = match (Path::new(path).strip_prefix("~"), &self.home) {
            // Joining nothing would add a `/` at the end.
            (Ok(rest), Some(home)) => home.iter().chain(rest).collect(),
            _ => PathBuf::from(path),
        };
        if folder.is_absolute() {
            Ok(folder)
        } else {
            Err(io::Error::other(format!(
                "path = {path:?}: write an absolute path or one that starts with ~/"
            )))
        }
    }

    /// Creates the directory of the file when it is not there.
    fn write(&self, document: &DocumentMut) -> io::Result<()> {
        if let Some(directory) = self.file.parent() {
            fs::create_dir_all(directory)?;
        }
        // In place, since the file may be a symlink into the user's dotfiles.
        fs::write(&self.file, document.to_string())
    }
}

/// The Vault in the folder `path` of the Machine `host`. Whatever this computer runs, paths there
/// are those of a POSIX system.
fn remote(host: &str, path: &str) -> io::Result<Address> {
    let absolute = path.starts_with('/') || path == "~" || path.starts_with("~/");
    let said = if host.trim().is_empty() || host.contains(char::is_control) {
        format!("host = {host:?}: write a host of your SSH configuration")
    } else if !absolute || path.contains('\0') {
        format!("path = {path:?}: write an absolute path or one that starts with ~/")
    } else {
        // So that a folder is the same Vault with one or without.
        let path = match path.trim_end_matches('/') {
            "" => "/",
            path => path,
        };
        return Ok(Address {
            host: Some(host.into()),
            path: path.into(),
        });
    };
    Err(io::Error::other(said))
}

fn tables(document: &mut DocumentMut) -> &mut ArrayOfTables {
    document
        .entry("vaults")
        .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .expect("`read` refuses any other")
}

/// The comments and blank lines before something in the file.
fn text(before: Option<&RawString>) -> String {
    before
        .and_then(RawString::as_str)
        .unwrap_or_default()
        .to_owned()
}
