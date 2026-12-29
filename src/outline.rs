//! What the right panel holds: the headings of the open Document, and its Backlinks.

use std::mem;
use std::ops::Range;
use std::sync::Arc;

use gpui_kit::component::{
    ActiveTheme as _, h_flex, list::ListItem, scroll::ScrollableElement as _, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use markcenter::backlink::{Backlink, Index};
use markcenter::heading::{Heading, headings};
use markcenter::language::tr;
use markcenter::vault::Vault;

use crate::Markcenter;
use crate::open::Content;
use crate::view_mode::PAUSE;

/// Width of one level of headings.
const INDENT: f32 = 12.;

pub struct Outline {
    /// The path of the Document that all this is for.
    document: Option<String>,
    /// The headings of the source in the editor, while the rendered view does not follow it.
    typed: Option<Typed>,
    /// Finds the next `typed` ones, for these `changes` of the Document. Replacing it stops it.
    typing: Option<(usize, Task<()>)>,
    headings_scroll: UniformListScrollHandle,
    /// The Links of the open Vault. `None` until all its Documents are read.
    index: Option<Arc<Index>>,
    /// The files that changed since.
    files: Vec<String>,
    /// Reads the `files`, as long as there are some.
    reading: Option<Task<()>>,
    /// `None` until they are found.
    backlinks: Option<Vec<Backlink>>,
    backlinks_list: ListState,
    /// Finds the `backlinks`. Replacing it stops it.
    finding: Option<Task<()>>,
}

struct Typed {
    document: EntityId,
    changes: usize,
    headings: Vec<Heading>,
}

impl Default for Outline {
    fn default() -> Self {
        Self {
            document: None,
            typed: None,
            typing: None,
            headings_scroll: UniformListScrollHandle::new(),
            index: None,
            files: Vec::new(),
            reading: None,
            backlinks: None,
            backlinks_list: ListState::new(0, ListAlignment::Top, px(200.)),
            finding: None,
        }
    }
}

impl Outline {
    /// The Vault cannot be read. Once it can be again, all its files are new.
    pub fn forget_vault(&mut self) {
        *self = Self::default();
    }

    /// The Document is now at `path`. Its Backlinks are the same.
    pub fn follow_document(&mut self, path: &str) {
        self.document = self.document.take().map(|_| path.into());
    }
}

impl Markcenter {
    /// Finds the headings of what is typed, after a pause, for while no rendered view does.
    pub fn follow_headings(&mut self, cx: &mut Context<Self>) {
        let Content::Document {
            document, changes, ..
        } = &self.content
        else {
            return;
        };
        let now = document.read(cx).changes;
        if now == *changes {
            self.outline.typing = None;
            return;
        }
        let known = |typed: &Typed| typed.document == document.entity_id() && typed.changes == now;
        let coming = |(changes, _): &(usize, Task<()>)| *changes == now;
        if self.outline.typed.as_ref().is_some_and(known)
            || self.outline.typing.as_ref().is_some_and(coming)
        {
            return;
        }
        let document = document.clone();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let (changes, source) = cx.update(|cx| {
                let open = document.read(cx);
                open.take_source(cx);
                (open.changes, open.document.clone())
            });
            let headings = cx.background_spawn(async move { headings(&source.text()) });
            let headings = headings.await;
            // Fails only once the window is gone.
            let _ = this.update(cx, |this, cx| {
                this.outline.typed = Some(Typed {
                    document: document.entity_id(),
                    changes,
                    headings,
                });
                cx.notify();
            });
        });
        self.outline.typing = Some((now, task));
    }

    /// The headings of the open Document, as last found.
    fn headings(&self) -> &[Heading] {
        let Content::Document {
            document,
            view,
            changes,
            ..
        } = &self.content
        else {
            return &[];
        };
        let typed = self.outline.typed.as_ref();
        let newer = typed
            .filter(|typed| typed.document == document.entity_id() && typed.changes > *changes);
        newer.map_or(&view.headings, |typed| &typed.headings)
    }

    /// Reads the Links of the `files`, which changed, in the background.
    pub fn read_links(&mut self, files: &[String], cx: &mut Context<Self>) {
        self.outline.files.extend_from_slice(files);
        if self.outline.reading.is_some() {
            return;
        }
        self.outline.reading = Some(cx.spawn(async move |this, cx| {
            loop {
                // Both fail only once the window is gone.
                let Ok(Some((vault, files, index))) = this.update(cx, |this, _| this.next_files())
                else {
                    return;
                };
                let read = cx.background_spawn(async move {
                    let mut index = index.as_deref().cloned().unwrap_or_default();
                    index.read(&vault, &files);
                    Arc::new(index)
                });
                let index = read.await;
                let _ = this.update(cx, |this, cx| {
                    this.outline.index = Some(index);
                    this.find_backlinks(cx);
                });
            }
        }));
    }

    /// What to read next, and what is known so far.
    fn next_files(&mut self) -> Option<(Vault, Vec<String>, Option<Arc<Index>>)> {
        let files = mem::take(&mut self.outline.files);
        let vault = self.opened_vault().cloned();
        let next = vault.filter(|_| !files.is_empty() || self.outline.index.is_none());
        if next.is_none() {
            // Not dropped: this runs in it.
            if let Some(reading) = self.outline.reading.take() {
                reading.detach();
            }
        }
        Some((next?, files, self.outline.index.clone()))
    }

    /// Finds the Backlinks of the open Document in the background.
    pub fn find_backlinks(&mut self, cx: &mut Context<Self>) {
        let Some(document) = self.opened_document().map(str::to_owned) else {
            return;
        };
        if self.outline.document.as_ref() != Some(&document) {
            self.outline.document = Some(document.clone());
            self.outline.backlinks = None;
            let top = self.outline.headings_scroll.0.borrow().base_handle.clone();
            top.set_offset(Point::default());
        }
        let Some(index) = self.outline.index.clone() else {
            return;
        };
        let documents = self.navigation.documents();
        let found = cx.background_spawn(async move { index.backlinks(&documents, &document) });
        self.outline.finding = Some(cx.spawn(async move |this, cx| {
            let found = Some(found.await);
            // Fails only once the window is gone.
            let _ = this.update(cx, |this, cx| {
                let outline = &mut this.outline;
                if outline.backlinks == found {
                    return;
                }
                let list = &outline.backlinks_list;
                let top = list.logical_scroll_top();
                list.reset(found.as_ref().map_or(0, Vec::len));
                if outline.backlinks.is_some() {
                    list.scroll_to(top);
                }
                outline.backlinks = found;
                cx.notify();
            });
        }));
    }

    /// The headings of the open Document, and below them its Backlinks.
    pub fn outline(&self, cx: &Context<Self>) -> Div {
        let panel = v_flex().flex_1().min_h_0();
        if matches!(self.content, Content::Nothing) {
            return panel;
        }
        let count = self.headings().len();
        let headings = if count == 0 {
            note(tr("There are no headings.", "헤더가 없습니다."), cx)
        } else {
            let rows = uniform_list("headings", count, cx.processor(Self::heading_rows));
            let scroll = &self.outline.headings_scroll;
            filled(rows.track_scroll(scroll).size_full()).vertical_scrollbar(scroll)
        };
        let backlinks = match self.outline.backlinks.as_deref() {
            None => note(tr("Looking for links…", "Link를 찾는 중…"), cx),
            Some([]) => note(
                tr(
                    "No other document links here.",
                    "이 문서로 오는 Link가 없습니다.",
                ),
                cx,
            ),
            Some(_) => {
                let state = &self.outline.backlinks_list;
                let rows = list(state.clone(), cx.processor(Self::backlink_row));
                filled(rows.size_full()).vertical_scrollbar(state)
            }
        };
        panel
            .child(section(tr("Outline", "목차"), cx).child(headings))
            .child(
                section(tr("Backlinks", "Backlink"), cx)
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(backlinks),
            )
    }

    fn heading_rows(
        &mut self,
        rows: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<ListItem> {
        let headings = self.headings();
        let top = headings.iter().map(|heading| heading.level).min();
        let shown = rows.filter_map(|ix| Some((ix, headings.get(ix)?)));
        shown
            .map(|(ix, heading)| {
                let level = heading.level - top.unwrap_or_default();
                let anchor = heading.anchor.clone();
                ListItem::new(("heading", ix))
                    .w_full()
                    .h_6()
                    .py_0()
                    .pr_2()
                    .pl(px(8. + INDENT * f32::from(level)))
                    .rounded_sm()
                    .text_sm()
                    .accessibility_label(heading.text.clone())
                    .child(div().truncate().child(heading.text.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.go_to_heading(anchor.clone(), cx);
                    }))
            })
            .collect()
    }

    fn backlink_row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let backlinks = self.outline.backlinks.as_deref().unwrap_or_default();
        let Some(backlink) = backlinks.get(ix) else {
            return Empty.into_any_element();
        };
        let before = ix.checked_sub(1).map(|before| &backlinks[before]);
        let first = before.is_none_or(|before| before.document != backlink.document);
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let found = HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            background_color: Some(cx.theme().selection),
            ..Default::default()
        };
        let text = StyledText::new(backlink.text.clone())
            .with_highlights([(backlink.shown.clone(), found)]);
        let (folder, name) = backlink
            .document
            .rsplit_once('/')
            .unwrap_or(("", &backlink.document));
        let (document, at) = (backlink.document.clone(), backlink.at);
        v_flex()
            .w_full()
            .when(first && ix > 0, |row| {
                row.mt_1().pt_1().border_t_1().border_color(border)
            })
            .when(first, |row| {
                row.child(
                    h_flex()
                        .px_2()
                        .gap_2()
                        .text_sm()
                        .child(div().min_w_0().truncate().child(name.to_owned()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(muted)
                                .child(folder.to_owned()),
                        ),
                )
            })
            .child(
                ListItem::new(("backlink", ix))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .text_xs()
                    .accessibility_label(format!("{}, {}", backlink.text, backlink.document))
                    .child(div().w_full().child(text))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_found(document.clone(), Some(at), cx);
                    })),
            )
            .into_any_element()
    }
}

/// Half of the panel, under its `title`.
fn section(title: &'static str, cx: &App) -> Div {
    v_flex().flex_1().min_h_0().px_1().pt_1().child(
        div()
            .px_2()
            .py_1()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(title),
    )
}

fn filled(rows: impl IntoElement) -> Div {
    div().relative().flex_1().min_h_0().child(rows)
}

fn note(text: &'static str, cx: &App) -> Div {
    div()
        .px_2()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}
