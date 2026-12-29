//! Editing while the other Machine cannot be reached or a move is being finished, and the saves that
//! wait for that.

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::*;
use markcenter::document::Document;
use markcenter::vault::Vault;

use crate::editor::OpenDocument;
use crate::{Markcenter, drafts};

impl Markcenter {
    /// Whether the open Document can be changed. While its Machine cannot be reached, only one that
    /// has changes: nobody knows what became of the others.
    pub fn can_edit(&self, cx: &App) -> bool {
        if self.is_being_repaired(cx) {
            return false;
        }
        if !self.is_elsewhere() {
            return true;
        }
        let connected = self.opened_vault().is_some_and(Vault::is_connected);
        let open = self.open_editor();
        connected && self.outside.problem.is_none()
            || open.is_some_and(|open| open.read(cx).was_changed())
    }

    /// Whether a save in the open Vault can be done now.
    pub fn can_save(&self) -> bool {
        self.opened_vault().is_some_and(Vault::is_connected) && !self.is_finishing()
    }

    /// Does the saves that waited for the open Vault, also those from before a restart.
    pub fn save_waiting(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.opened_vault().cloned() else {
            return;
        };
        if !self.can_save() {
            return;
        }
        let known = self.left.iter().chain(self.open_editor()).cloned();
        let known: Vec<_> = known
            .filter(|open| *open.read(cx).document.vault() == vault)
            .collect();
        let mut paths = HashSet::new();
        for open in known {
            paths.insert(open.read(cx).document.path().to_owned());
            open.update(cx, |open, cx| open.save_waiting(cx));
        }
        if !self.is_elsewhere() {
            return;
        }
        let found = smol::unblock({
            let vault = vault.clone();
            move || {
                let waiting = drafts().waiting(&vault.id()).unwrap_or_else(|error| {
                    eprintln!("The drafts cannot be listed: {error}");
                    Vec::new()
                });
                let waiting = waiting.into_iter().filter(|path| !paths.contains(path));
                let opened = waiting
                    .filter_map(|path| Document::open(vault.clone(), path, drafts()).ok()?);
                opened.map(Arc::new).collect::<Vec<_>>()
            }
        });
        self.outside.opening = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            // Fails only once the window is gone.
            let _ = this.update(cx, |this, cx| {
                for document in found {
                    let path = document.path();
                    let left = this.left.iter().any(|left| {
                        let left = &left.read(cx).document;
                        *left.vault() == vault && left.path() == path
                    });
                    // Opened meanwhile, it does so itself.
                    if left || this.opened_document() == Some(path) {
                        continue;
                    }
                    let document = Self::follow(OpenDocument::new(document, true), cx);
                    this.left.push(document.clone());
                    document.update(cx, |document, cx| document.save_waiting(cx));
                }
            });
        }));
    }
}
