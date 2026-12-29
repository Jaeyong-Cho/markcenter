//! What the app remembers of its window, and of what was open in it, from one run to the next.
//! Independent of GPUI.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::language::Language;

/// The size the window had when the app quit. Its position is not remembered.
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowSize {
    #[default]
    Maximized,
    Fullscreen,
    Windowed {
        width: f32,
        height: f32,
    },
}

/// A panel beside the document. Its `width` is `None` until the user has set one.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Panel {
    pub open: bool,
    pub width: Option<f32>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            open: true,
            width: None,
        }
    }
}

/// How the open Document is shown.
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Rendered.
    #[default]
    Read,
    /// Its source.
    Edit,
    /// Its source and, beside it, rendered.
    Both,
}

/// What the user has open.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Opened {
    /// The Machine that the Vault is on. `None` for this computer.
    pub host: Option<String>,
    /// The folder of the Vault.
    pub vault: PathBuf,
    /// The path of the Document within the Vault.
    pub document: Option<String>,
}

/// The `language` is `None` until the user has switched it.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub language: Option<Language>,
    pub window: WindowSize,
    pub left: Panel,
    pub right: Panel,
    pub mode: Mode,
    pub opened: Option<Opened>,
}

impl Layout {
    /// The default when `file` is missing, unreadable or malformed: losing a size is harmless.
    pub fn load(file: &Path) -> Layout {
        fs::read_to_string(file)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Creates the directory of `file` when it is not there.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(directory) = file.parent() {
            fs::create_dir_all(directory)?;
        }
        fs::write(file, toml::to_string(self).map_err(io::Error::other)?)
    }
}
