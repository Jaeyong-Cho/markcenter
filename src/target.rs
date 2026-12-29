//! Where the links and images of a Document lead. Independent of GPUI.

use std::path::{Component, Path};

use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};

/// What a web address cannot hold, besides what is not ASCII.
const NOT_IN_URL: &AsciiSet = &CONTROLS.add(b' ');

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// For the browser, or for the mail app.
    Web(String),
    /// A path in the Vault, as `Entry::path` is. Nothing may be there.
    InVault(String),
    /// Outside the Vault, or an address that only some other app understands.
    OutOfReach,
}

impl Target {
    /// Where `url` leads, as written in the `document` of a Vault.
    pub fn of(document: &str, url: &str) -> Self {
        if let Some(scheme) = scheme(url) {
            let web = ["http", "https", "mailto"];
            return if web.iter().any(|web| web.eq_ignore_ascii_case(scheme)) {
                Self::Web(utf8_percent_encode(url, NOT_IN_URL).to_string())
            } else {
                Self::OutOfReach
            };
        }
        match path_to(document, url) {
            Some(path) if !path.starts_with("../") => Self::InVault(path),
            _ => Self::OutOfReach,
        }
    }
}

fn scheme(url: &str) -> Option<&str> {
    let (scheme, _) = url.split_once(':')?;
    let letters = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
    let scheme = Some(scheme).filter(|scheme| scheme.chars().all(letters));
    scheme.filter(|scheme| scheme.starts_with(|c: char| c.is_ascii_alphabetic()))
}

/// The path that `url` leads to, as written in the `document` of a Vault. Outside of the Vault it
/// starts with `../`. `None` when that depends on more than the place of the `document`.
pub(crate) fn path_to(document: &str, url: &str) -> Option<String> {
    if scheme(url).is_some() {
        return None;
    }
    let path = url.split(['?', '#']).next().unwrap_or(url);
    if path.is_empty() {
        return Some(document.into());
    }
    let path = percent_decode_str(path).decode_utf8_lossy();
    if path.starts_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = document.split('/').collect();
    parts.pop();
    let mut up = 0;
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    up += 1;
                }
            }
            _ if is_name(part) => parts.push(part),
            _ => return None,
        }
    }
    Some("../".repeat(up) + &parts.join("/"))
}

/// Whether `part` names an item of a folder. On Windows `C:` and `..\a` do not.
fn is_name(part: &str) -> bool {
    let mut components = Path::new(part).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}
