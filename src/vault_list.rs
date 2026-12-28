//! The Vaults that the user has registered, in a file that the user also edits. Independent of
//! GPUI.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use toml_edit::{ArrayOfTables, DocumentMut, Item, RawString, Table, value};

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
    path: String,
}

impl VaultList {
    /// The folders of the Vaults, in the order of the file. None when the file is missing.
    pub fn load(&self) -> io::Result<Vec<PathBuf>> {
        Ok(self.read()?.1)
    }

    /// Adds the Vault in `folder` at the end, unless it is listed.
    pub fn add(&self, folder: &Path) -> io::Result<()> {
        let (mut document, folders) = self.read()?;
        if folders.iter().any(|listed| listed == folder) {
            return Ok(());
        }
        let path = folder.to_str().ok_or_else(|| {
            io::Error::other(format!("{}: the path is not Unicode", folder.display()))
        })?;
        let mut table = Table::new();
        table.insert("path", value(path));
        if folders.is_empty() {
            // What the file holds is all comments, which would end up below the Vault.
            let comments = text(Some(document.trailing()));
            if !comments.is_empty() {
                table.decor_mut().set_prefix(format!("{comments}\n"));
                document.set_trailing("");
            }
        }
        tables(&mut document).push(table);
        self.write(&document)
    }

    /// Takes the Vault in `folder` off the list. Its files stay, and so do the comments around it.
    pub fn remove(&self, folder: &Path) -> io::Result<()> {
        let (mut document, folders) = self.read()?;
        // From the end, so that the places before it stay valid.
        for ix in (0..folders.len()).rev().filter(|ix| folders[*ix] == folder) {
            let tables = tables(&mut document);
            let removed = tables.remove(ix);
            let above_path = removed
                .key("path")
                .and_then(|key| key.leaf_decor().prefix());
            let comments = text(removed.decor().prefix()) + &text(above_path);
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

    /// The file, and the folders that it lists.
    fn read(&self) -> io::Result<(DocumentMut, Vec<PathBuf>)> {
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
        let folders = settings.vaults.iter().map(|vault| self.folder(&vault.path));
        Ok((document, folders.collect::<io::Result<_>>()?))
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
