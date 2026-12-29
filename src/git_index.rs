//! The files that a repository of git tracks: git does not ignore them, whatever its rules say. Read
//! from its index, so that this takes no git. Independent of GPUI.

use std::fs;
use std::path::{Path, PathBuf};

/// The index of the repository in the folder at `repository`. In a worktree or a submodule, `.git` is a
/// file that names another folder.
pub fn index_of(repository: &Path) -> PathBuf {
    let git = repository.join(".git");
    let elsewhere = fs::read_to_string(&git).ok();
    let elsewhere = elsewhere
        .as_deref()
        .and_then(|it| it.strip_prefix("gitdir: "));
    elsewhere
        .map_or(git, |folder| repository.join(folder.trim_end()))
        .join("index")
}

/// The paths of the files in an `index`, from the top of the repository, without those that are hidden.
/// None when it is no index that this can read, as with the longer hashes that a repository can have.
pub fn tracked(index: &[u8]) -> Vec<String> {
    paths(index).unwrap_or_default()
}

/// As `gitformat-index` tells.
fn paths(index: &[u8]) -> Option<Vec<String>> {
    /// All of an entry before its path: times, numbers, a hash of 20 bytes and the flags.
    const FIXED: usize = 62;
    const LONGEST: usize = 0xfff;
    let number = |at: usize| Some(u32::from_be_bytes(index.get(at..at + 4)?.try_into().ok()?));
    let (version, count) = (number(4)?, number(8)?);
    if !index.starts_with(b"DIRC") || !(2..=4).contains(&version) {
        return None;
    }
    let mut paths = Vec::new();
    let mut path = Vec::new();
    let mut at = 12;
    for _ in 0..count {
        let start = at;
        let mode = number(at + 24)?;
        let flags = number(at + FIXED - 4)? & 0xffff;
        at += FIXED;
        if flags & 0x4000 != 0 {
            // More flags.
            at += 2;
        }
        let same = if version == 4 {
            path.len().checked_sub(varint(index, &mut at)?)?
        } else {
            0
        };
        path.truncate(same);
        let end = at + index.get(at..)?.iter().position(|byte| *byte == 0)?;
        path.extend_from_slice(&index[at..end]);
        if flags as usize & LONGEST != path.len().min(LONGEST) {
            return None;
        }
        at = if version == 4 {
            end + 1
        } else {
            // Filled up to a multiple of 8, with one zero at least.
            start + (end - start) / 8 * 8 + 8
        };
        // Neither a submodule nor a folder.
        let file = matches!(mode >> 12, 0o10 | 0o12);
        if let Ok(path) = str::from_utf8(&path)
            && file
            && !path.split('/').any(|name| name.starts_with('.'))
        {
            paths.push(path.to_owned());
        }
    }
    Some(paths)
}

/// A number of any length at `at`, which moves past it.
fn varint(index: &[u8], at: &mut usize) -> Option<usize> {
    let mut value = 0_usize;
    loop {
        let byte = *index.get(*at)?;
        *at += 1;
        value += usize::from(byte & 127);
        if byte & 128 == 0 {
            return Some(value);
        }
        value = (value + 1).checked_mul(128)?;
    }
}
