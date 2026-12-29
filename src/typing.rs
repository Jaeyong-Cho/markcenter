//! The keys that help whoever writes in the editor, and the boxes of tasks in the rendered view.

use std::ops::Range;

use gpui_kit::component::input::{EditorState, Enter};
use gpui_kit::component::text::TaskToggleEvent;
use gpui_kit::*;
use markcenter::assist::{self, Edit};

use crate::Markcenter;
use crate::editor::OpenDocument;
use crate::open::Content;

actions!(markcenter, [Bold, Italic, Link]);

pub fn bind_keys(cx: &mut App) {
    let [bold, italic, link] = if cfg!(target_os = "macos") {
        ["cmd-b", "cmd-i", "cmd-k"]
    } else {
        ["ctrl-b", "ctrl-i", "ctrl-k"]
    };
    cx.bind_keys([
        KeyBinding::new(bold, Bold, None),
        KeyBinding::new(italic, Italic, None),
        KeyBinding::new(link, Link, None),
    ]);
}

/// Has the keys work in the `editor` of the `document`, which `field` holds.
pub fn with_keys(field: Div, document: &Entity<OpenDocument>, editor: &Entity<EditorState>) -> Div {
    let (document, entered) = (document.clone(), editor.clone());
    field
        // Before the editor starts a new line by itself.
        .capture_action(move |key: &Enter, window, cx| {
            let state = entered.read(cx);
            if key.shift
                || key.secondary
                // The field to find something is in the editor too.
                || !state.focus_handle(cx).is_focused(window)
                // Enter takes what is suggested, or ends the letter that is being composed.
                || document.read(cx).is_suggesting(cx)
                || state.is_composing()
                || state.selections().len() > 1
            {
                return;
            }
            if let Some(edit) = assist::enter(&state.value(), state.selected_range()) {
                entered.update(cx, |editor, cx| apply(editor, edit, window, cx));
                cx.stop_propagation();
            }
        })
        .on_action(formatting::<Bold>(editor, assist::bold))
        .on_action(formatting::<Italic>(editor, assist::italic))
        .on_action(formatting::<Link>(editor, assist::link))
}

fn formatting<A: Action>(
    editor: &Entity<EditorState>,
    format: fn(&str, Range<usize>) -> Edit,
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    let editor = editor.clone();
    move |_, window, cx| {
        if !editor.focus_handle(cx).is_focused(window) {
            return;
        }
        editor.update(cx, |editor, cx| {
            let edit = format(&editor.value(), editor.selected_range());
            apply(editor, edit, window, cx);
        });
    }
}

/// Makes the `edit` a single step to undo.
fn apply(editor: &mut EditorState, edit: Edit, window: &mut Window, cx: &mut Context<EditorState>) {
    editor.begin_undo_group();
    editor.set_selected_range(edit.range, cx);
    editor.replace(edit.with, window, cx);
    editor.set_selected_range(edit.selected, cx);
    editor.end_undo_group();
}

impl OpenDocument {
    /// Puts `letter` in the place of the one at `at` of the Document's text, as if it was typed.
    fn replace_letter(
        &mut self,
        at: usize,
        letter: &str,
        app: WeakEntity<Markcenter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = self.document.to_source(at);
        let editor = self.editor(app, window, cx);
        editor.update(cx, |editor, cx| {
            let edit = Edit {
                range: at..at + 1,
                with: letter.into(),
                selected: editor.selected_range(),
            };
            apply(editor, edit, window, cx);
        });
    }
}

impl Markcenter {
    /// Checks the task whose box in the rendered view was clicked, or no longer.
    pub fn check_task(
        &mut self,
        task: &TaskToggleEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_settled(cx) {
            return;
        }
        let Content::Document {
            text,
            view,
            document,
            changes,
            ..
        } = &mut self.content
        else {
            return;
        };
        let open = document.read(cx);
        let at = if open.changes == *changes {
            let at = view.check(task.marker_range(), task.checked());
            if at.is_some() {
                text.update(cx, |text, cx| text.set_text(&view.text, cx));
                // The view has this one already.
                *changes += 1;
            }
            at
        } else {
            // The view follows what is typed only after a pause.
            open.take_source(cx);
            view.box_in(task.marker_range(), &open.document.text())
        };
        let Some(at) = at else {
            return;
        };
        let app = cx.weak_entity();
        let letter = if task.checked() { "x" } else { " " };
        document.update(cx, |document, cx| {
            document.replace_letter(at, letter, app, window, cx);
        });
    }
}
