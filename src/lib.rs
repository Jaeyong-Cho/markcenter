pub mod alignment;
pub mod assist;
pub mod backlink;
pub mod compare;
pub mod document;
pub mod draft;
mod git_index;
pub mod heading;
pub mod highlight;
pub mod history;
pub mod language;
pub mod layout;
pub mod link;
mod parse;
pub mod relink;
pub mod remote;
pub mod rename;
pub mod search;
pub mod ssh_config;
pub mod suggest;
pub mod target;
pub mod update;
pub mod vault;
pub mod vault_list;
pub mod view_text;
pub mod watch;

/// For a program that is run on Windows: no console flashes up.
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
