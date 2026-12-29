//! The Drafts, kept on this computer until they are saved. Independent of GPUI.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::vault::{is_within, normal, replace_file};

/// The folder that holds them, each in a file of its own.
#[derive(Clone, Debug)]
pub struct Drafts {
    folder: PathBuf,
}

/// The user's changes to a Document that are not yet saved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// The `Vault::id` of its Vault.
    pub vault: String,
    /// The path of its Document in the Vault.
    pub document: String,
    /// The text of the Document that it was made from.
    pub base: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Pending::is_nothing")]
    pub pending: Pending,
}

/// What is not settled between a Draft and its file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    /// The text that the user asked to save, which waits for a connection. The Draft may have
    /// changed since.
    pub asked: Option<String>,
    /// What saves sent whose connection was lost. The file may hold one of them.
    pub sent: Vec<String>,
    /// Whether the user keeps the Draft although the file was deleted.
    pub deleted: bool,
}

impl Pending {
    fn is_nothing(&self) -> bool {
        *self == Self::default()
    }
}

impl Drafts {
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
        }
    }

    pub fn load(&self, vault: &str, document: &str) -> io::Result<Option<Draft>> {
        match fs::read(self.file(vault, document)) {
            Ok(draft) => Ok(Some(serde_json::from_slice(&draft)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The paths of the Documents in the `vault` that have one.
    pub fn documents(&self, vault: &str) -> io::Result<Vec<String>> {
        self.documents_where(vault, |_| true)
    }

    /// The paths of the Documents in the `vault` with a save that waits for a connection.
    pub fn waiting(&self, vault: &str) -> io::Result<Vec<String>> {
        self.documents_where(vault, |draft| draft.pending.asked.is_some())
    }

    fn documents_where(
        &self,
        vault: &str,
        is_sought: impl Fn(&Draft) -> bool,
    ) -> io::Result<Vec<String>> {
        let drafts = self.all()?.into_iter();
        let drafts = drafts.filter(|draft| draft.vault == vault && is_sought(draft));
        let mut documents: Vec<_> = drafts.map(|draft| draft.document).collect();
        documents.sort();
        Ok(documents)
    }

    /// Those of every Vault.
    fn all(&self) -> io::Result<Vec<Draft>> {
        let files = match fs::read_dir(&self.folder) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            files => files?,
        };
        let mut drafts = Vec::new();
        for file in files {
            let file = file?.path();
            // One that is being kept, or was when the app stopped, has another name.
            if file.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            // One that cannot be read stays where it is.
            let draft = fs::read(file).ok();
            drafts.extend(draft.and_then(|draft| serde_json::from_slice::<Draft>(&draft).ok()));
        }
        Ok(drafts)
    }

    /// Gives the `vault` on this computer the Drafts from when its folder was written in another way,
    /// as with a `/` at its end. One whose Document has a Draft already stays as it is.
    pub fn adopt(&self, vault: &str) -> io::Result<()> {
        for draft in self.all()? {
            if draft.vault == vault
                || normal(Path::new(&draft.vault)).to_str() != Some(vault)
                || self.load(vault, &draft.document)?.is_some()
            {
                continue;
            }
            self.keep(&Draft {
                vault: vault.into(),
                ..draft.clone()
            })?;
            self.discard(&draft.vault, &draft.document)?;
        }
        Ok(())
    }

    /// Those of the `documents` in the item at `path` of the `vault`: that Document itself, or those
    /// below that folder.
    pub fn within(&self, vault: &str, path: &str) -> io::Result<Vec<String>> {
        let mut documents = self.documents(vault)?;
        documents.retain(|document| is_within(document, path));
        Ok(documents)
    }

    /// Keeps the `draft` in place of an earlier one of its Document.
    pub fn keep(&self, draft: &Draft) -> io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        let file = self.file(&draft.vault, &draft.document);
        replace_file(&file, &serde_json::to_string(draft)?)
    }

    pub fn discard(&self, vault: &str, document: &str) -> io::Result<()> {
        match fs::remove_file(self.file(vault, document)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            removed => removed,
        }
    }

    /// Named by a hash, since a path can be too long for a name.
    fn file(&self, vault: &str, document: &str) -> PathBuf {
        self.folder
            .join(format!("{}.json", hash(&[vault, document])))
    }
}

/// A name for a file about the `parts`. FNV-1a, since that of the standard library may change with
/// its version, and a newer app must still find the file.
pub(crate) fn hash(parts: &[&str]) -> String {
    let bytes = parts.join("\0").into_bytes().into_iter();
    let hash = bytes.fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}
