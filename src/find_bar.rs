//! Finding text in the open Document. The editor brings its own bar for that, and this is the one
//! for the rendered view.

use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Enter, Escape, Input, InputEvent, InputState},
    text::{RangeHighlight, RenderedText},
};
use gpui_kit::*;
use markcenter::language::tr;
use markcenter::layout::Mode;
use markcenter::search::Query;

use crate::open::Content;
use crate::{Markcenter, on_key};

actions!(markcenter, [Find]);

pub struct FindBar {
    input: Entity<InputState>,
    _typing: Subscription,
    /// The text that `found` is of.
    searched: Option<RenderedText>,
    found: Vec<Range<usize>>,
    /// The one of `found` that the user is at.
    current: usize,
}

pub fn bind_keys(app: &Entity<Markcenter>, window: &Window, cx: &mut App) {
    let find = if cfg!(target_os = "macos") {
        "cmd-f"
    } else {
        "ctrl-f"
    };
    // Also in place of the editor's own, which works only while that has the focus.
    cx.bind_keys([KeyBinding::new(find, Find, None)]);
    on_key::<Find>(app, window, cx, |app, window, cx| {
        app.update(cx, |app, cx| app.find(window, cx));
    });
}

impl Markcenter {
    fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Content::Document { document, .. } = &self.content else {
            return;
        };
        if window.has_active_dialog(cx) {
            return;
        }
        // Wherever the source shows, that is what is searched: there the user can also replace.
        if self.layout.mode != Mode::Read {
            if let Some(editor) = document.read(cx).open_editor().cloned() {
                editor.update(cx, |editor, cx| editor.open_search(false, cx));
            }
            return;
        }
        let bar = self.find_bar.get_or_insert_with(|| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(tr("Find in this document", "이 문서에서 찾기"))
            });
            let typing = cx.subscribe(&input, |app, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    app.find_anew(cx);
                    app.show_found(cx);
                }
            });
            FindBar {
                input,
                _typing: typing,
                searched: None,
                found: Vec::new(),
                current: 0,
            }
        });
        bar.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    fn close_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_bar = None;
        window.blur(cx);
        self.highlight(cx);
        cx.notify();
    }

    /// Finds what is typed in the bar in the text as it is `rendered` now. Whether that takes new
    /// highlights.
    pub fn find_in(&mut self, rendered: &RenderedText, cx: &App) -> bool {
        let Some(bar) = &mut self.find_bar else {
            return false;
        };
        if bar.searched.as_ref() == Some(rendered) {
            return false;
        }
        let found = Query::new(&bar.input.read(cx).value()).within(rendered.as_str());
        bar.searched = Some(rendered.clone());
        if found == bar.found {
            return false;
        }
        let top = match &self.content {
            Content::Document { text, view, .. } => {
                let row = text.read(cx).list_state().logical_scroll_top().item_ix;
                view.row_start(row)
            }
            _ => None,
        };
        let top = top.and_then(|top| rendered.range_for_source(top..rendered.source().len()));
        let top = top.map_or(0, |shown| shown.start);
        let next = found.partition_point(|found| found.start < top);
        bar.current = if next < found.len() { next } else { 0 };
        bar.found = found;
        true
    }

    /// For another query.
    fn find_anew(&mut self, cx: &mut Context<Self>) {
        if let Some(bar) = &mut self.find_bar {
            bar.searched = None;
        }
        self.settle(cx);
        cx.notify();
    }

    /// Goes to the next match, or to the one before.
    fn find_next(&mut self, back: bool, cx: &mut Context<Self>) {
        if let Some(bar) = &mut self.find_bar
            && !bar.found.is_empty()
        {
            let count = bar.found.len();
            bar.current = (bar.current + if back { count - 1 } else { 1 }) % count;
            self.highlight(cx);
            self.show_found(cx);
            cx.notify();
        }
    }

    /// Scrolls to the match that the user is at.
    fn show_found(&self, cx: &mut Context<Self>) {
        let (Some(bar), Content::Document { text, .. }) = (&self.find_bar, &self.content) else {
            return;
        };
        if let Some(found) = bar.found.get(bar.current).cloned() {
            // Fails only for a text that is shown no longer, and is searched again then.
            let _ = text.update(cx, |text, cx| text.reveal_range(found, cx));
        }
    }

    pub fn found_highlights(&self, cx: &App) -> Vec<RangeHighlight> {
        let Some(bar) = &self.find_bar else {
            return Vec::new();
        };
        if self.layout.mode != Mode::Read {
            return Vec::new();
        }
        let color = cx.theme().yellow;
        let found = bar.found.iter().enumerate();
        found
            .map(|(ix, found)| {
                let strength = if ix == bar.current { 0.6 } else { 0.2 };
                RangeHighlight::new(found.clone(), color.opacity(strength))
            })
            .collect()
    }

    /// The bar, once the user looks for something in the rendered view.
    pub fn find_bar(&self, cx: &Context<Self>) -> Option<Div> {
        let bar = self.find_bar.as_ref()?;
        if self.layout.mode != Mode::Read || !matches!(self.content, Content::Document { .. }) {
            return None;
        }
        let none = bar.found.is_empty();
        let place = if none { 0 } else { bar.current + 1 };
        let step = |id: &'static str, icon, tooltip: &'static str, back| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(tooltip)
                .disabled(none)
                .on_click(cx.listener(move |app, _, _, cx| app.find_next(back, cx)))
        };
        Some(
            h_flex()
                .px_3()
                .py_2()
                .gap_2()
                .border_b_1()
                .border_color(cx.theme().border)
                .on_action(cx.listener(|app, key: &Enter, _, cx| app.find_next(key.shift, cx)))
                .on_action(cx.listener(|app, _: &Escape, window, cx| {
                    app.close_find_bar(window, cx);
                }))
                .child(
                    Input::new(&bar.input)
                        .focus_bordered(false)
                        .small()
                        .flex_1(),
                )
                .child(step(
                    "find-previous",
                    IconName::ChevronLeft,
                    tr("Previous match", "이전 결과"),
                    true,
                ))
                .child(step(
                    "find-next",
                    IconName::ChevronRight,
                    tr("Next match", "다음 결과"),
                    false,
                ))
                .child(
                    div()
                        .min_w_12()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{place}/{}", bar.found.len())),
                )
                .child(
                    Button::new("find-close")
                        .ghost()
                        .xsmall()
                        .icon(IconName::X)
                        .tooltip(tr("Close", "닫기"))
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.close_find_bar(window, cx);
                        })),
                ),
        )
    }
}
