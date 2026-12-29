//! Reading, editing, or both side by side, and keeping the place in the Document across them.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{EditorState, RopeExt as _},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use markcenter::compare::Edits;
use markcenter::language::tr;
use markcenter::layout::Mode;
use markcenter::view_text::ViewText;

use crate::Markcenter;
use crate::open::Content;

/// How long the user stops typing before the rendered view follows. Showing a long Document anew
/// holds up the window for a moment.
pub const PAUSE: Duration = Duration::from_millis(150);
const LONG_PAUSE: Duration = Duration::from_secs(1);
const LONG: usize = 200 * 1024;

/// One of the two views of a Document.
#[derive(Clone, Copy, PartialEq)]
enum Pane {
    Source,
    Rendered,
}

#[derive(Clone, Copy)]
enum At {
    /// A line of the source, with the part of it that is above.
    Line(f64),
    /// A row of the rendered view, with the part of it that is above.
    Row(usize, f64),
}

/// Which part of a Document a pane shows.
#[derive(Clone, Copy)]
pub struct Spot {
    at: At,
    /// Where in the pane that is, from 0 at the top to 1 at the bottom. It is as far down as the
    /// pane is scrolled, so that both panes reach their ends together although their heights
    /// differ.
    anchor: f64,
    /// The top of the rendered view. Shown while the heights of its rows are not known.
    top: Option<ListOffset>,
    pub caret: Option<usize>,
}

/// What a pane is asked to show.
struct Held {
    spot: Spot,
    /// The layout that it was last scrolled in. Its size can still change with the next one.
    scrolled_in: Option<Shape>,
    /// How far it was scrolled in the end. As long as it stays there, it shows the `spot`.
    settled_at: Option<f64>,
    /// The `changes` of the Document then.
    changes: usize,
}

/// The layout of both panes, without how far they are scrolled.
#[derive(Clone, Copy, PartialEq)]
struct Shape {
    source: Size<Pixels>,
    source_height: f64,
    rendered: Size<Pixels>,
    rendered_height: Pixels,
    changes: usize,
}

/// How the panes scroll. The one that the user last touched leads, and the other one follows.
#[derive(Default)]
pub struct Scrolling {
    rendered_leads: bool,
    held: Option<Held>,
    /// Which pane the other one last followed, how far that was scrolled, and in which layout.
    followed: Option<(Pane, f64, Shape)>,
    /// How far the source was scrolled when a key was pressed in it.
    at_key: Option<f64>,
    /// Whether to move the caret into view, once the source shows what it should.
    show_caret: bool,
}

/// The next text of the rendered view, on its way.
#[derive(Default)]
pub struct ViewUpdate {
    /// The `changes` of the Document that it is made for.
    changes: usize,
    /// Whether the user waits for it to read.
    then_read: bool,
    task: Option<Task<()>>,
    /// What the view was given and does not show yet, with the `changes` that it was made of.
    parsing: Vec<(ViewText, usize)>,
    /// What another program changed in the text that the view shows.
    edits: Option<Edits>,
}

impl Scrolling {
    fn leader(&self, mode: Mode) -> Pane {
        match mode {
            Mode::Both if !self.rendered_leads => Pane::Source,
            Mode::Edit => Pane::Source,
            Mode::Read | Mode::Both => Pane::Rendered,
        }
    }

    /// Has the pane that the `spot` was left in show it.
    pub fn place(&mut self, spot: Spot) {
        let from_rendered = matches!(spot.at, At::Row(..));
        *self = Self {
            rendered_leads: from_rendered,
            held: Some(Held {
                spot,
                scrolled_in: None,
                settled_at: None,
                changes: 0,
            }),
            // The user scrolled without it.
            show_caret: from_rendered,
            ..Self::default()
        };
    }

    /// Leaves it to the rendered view where to go.
    pub fn follow_rendered(&mut self) {
        *self = Self {
            rendered_leads: true,
            ..Self::default()
        };
    }

    /// The user takes over.
    fn let_go(&mut self) {
        self.held.take_if(|held| held.settled_at.is_none());
        self.show_caret = false;
    }
}

/// Both views of the open Document.
struct Panes<'a> {
    editor: Option<Entity<EditorState>>,
    list: ListState,
    view: &'a ViewText,
    /// Whether the rendered view shows the text as it is in the editor.
    current: bool,
    changes: usize,
}

impl Panes<'_> {
    fn shape(&self, cx: &App) -> Shape {
        let editor = self.editor.as_ref().map(|editor| editor.read(cx));
        Shape {
            source: editor.map_or(Size::default(), |editor| editor.input_bounds().size),
            source_height: editor.map_or(0., |editor| editor.content_height_f64()),
            rendered: self.list.viewport_bounds().size,
            rendered_height: self.list.max_offset_for_scrollbar().y,
            changes: self.changes,
        }
    }

    /// How far the `pane` is scrolled.
    fn scrolled(&self, pane: Pane, cx: &App) -> f64 {
        match pane {
            Pane::Source => {
                let editor = self.editor.as_ref();
                editor.map_or(0., |editor| -editor.read(cx).scroll_y_f64())
            }
            Pane::Rendered => -f64::from(self.list.scroll_px_offset_for_scrollbar().y),
        }
    }

    /// What the `pane` shows. `None` before it is laid out.
    fn spot(&self, pane: Pane, cx: &App) -> Option<Spot> {
        let scrolled = self.scrolled(pane, cx);
        let anchor = |max: f64| {
            if max > 0. {
                (scrolled / max).clamp(0., 1.)
            } else {
                0.
            }
        };
        match pane {
            Pane::Source => {
                let editor = self.editor.as_ref()?.read(cx);
                let line_height = f64::from(editor.line_height()?);
                let viewport = f64::from(editor.input_bounds().size.height);
                let map = editor.display_map();
                let rows = map.display_row_count();
                let anchor = anchor(rows as f64 * line_height - viewport);
                let at = (scrolled + anchor * viewport) / line_height;
                // The map takes a row past the last one for the first.
                let row = (at as usize).min(rows.checked_sub(1)?);
                let line = map.display_row_to_buffer_line(row);
                let rows = map.buffer_line_to_display_row_range(line)?;
                let within = (at - rows.start as f64) / rows.len() as f64;
                Some(Spot {
                    at: At::Line(line as f64 + within.clamp(0., 1.)),
                    anchor,
                    top: None,
                    caret: None,
                })
            }
            Pane::Rendered => {
                let viewport = self.list.viewport_bounds();
                let anchor = anchor(f64::from(self.list.max_offset_for_scrollbar().y));
                let y = viewport.top() + viewport.size.height * anchor as f32;
                let top = self.list.logical_scroll_top();
                let last = self.list.item_count().checked_sub(1)?;
                let mut row = top.item_ix.min(last);
                let bounds = loop {
                    let bounds = self.list.bounds_for_item(row)?;
                    if y < bounds.bottom() || row == last {
                        break bounds;
                    }
                    row += 1;
                };
                let height = f64::from(bounds.size.height).max(1.);
                let within = (f64::from(y - bounds.top()) / height).clamp(0., 1.);
                Some(Spot {
                    at: At::Row(row, within),
                    anchor,
                    top: Some(top),
                    caret: None,
                })
            }
        }
    }

    /// Scrolls the `pane` to the `spot`. Returns whether it is laid out, which that takes.
    fn show(&self, spot: &Spot, pane: Pane, cx: &mut App) -> bool {
        match pane {
            Pane::Source => self.show_source(spot, cx).is_some(),
            Pane::Rendered => self.show_rendered(spot),
        }
    }

    fn show_source(&self, spot: &Spot, cx: &mut App) -> Option<()> {
        let line = match spot.at {
            At::Line(line) => line,
            At::Row(row, within) => self.view.alignment.line_at(row, within),
        };
        self.editor.as_ref()?.update(cx, |editor, cx| {
            let line_height = f64::from(editor.line_height()?);
            let viewport = f64::from(editor.input_bounds().size.height);
            let map = editor.display_map();
            let whole = (line as usize).min(map.buffer_line_count().checked_sub(1)?);
            let rows = map.buffer_line_to_display_row_range(whole)?;
            let within = (line - whole as f64).min(1.) * rows.len() as f64;
            let y = (rows.start as f64 + within) * line_height - spot.anchor * viewport;
            editor.set_scroll_y_f64(-y.max(0.), cx);
            Some(())
        })
    }

    fn show_rendered(&self, spot: &Spot) -> bool {
        let (row, within) = match spot.at {
            At::Line(line) => match self.view.alignment.row_at(line) {
                Some(place) => place,
                // An empty Document.
                None => return true,
            },
            At::Row(row, within) => (row, within),
        };
        let list = &self.list;
        let before = list.logical_scroll_top();
        let row_top = ListOffset {
            item_ix: row,
            offset_in_item: px(0.),
        };
        // The list tells the heights only from its top on.
        list.scroll_to(row_top);
        let Some(bounds) = list.bounds_for_item(row) else {
            list.scroll_to(spot.top.unwrap_or(before));
            return false;
        };
        list.scroll_to(ListOffset {
            offset_in_item: bounds.size.height * within as f32,
            ..row_top
        });
        list.scroll_by(-list.viewport_bounds().size.height * spot.anchor as f32);
        true
    }

    /// Moves the caret into the part of the source that shows, unless it is there.
    fn show_caret(&self, cx: &mut App) {
        let Some(editor) = &self.editor else {
            return;
        };
        editor.update(cx, |editor, cx| {
            let Some(line_height) = editor.line_height().map(f64::from) else {
                return;
            };
            let scrolled = editor.scroll_y_f64();
            let map = editor.display_map();
            let line = editor.text().offset_to_point(editor.cursor()).row;
            let caret = map.buffer_line_to_display_row(line) as f64 * line_height + scrolled;
            let viewport = f64::from(editor.input_bounds().size.height);
            if caret >= 0. && caret + line_height <= viewport {
                return;
            }
            let first = (-scrolled / line_height).ceil() as usize;
            let first = first.min(map.display_row_count().saturating_sub(1));
            let mut line = map.display_row_to_buffer_line(first);
            if map.buffer_line_to_display_row(line) < first {
                line += 1;
            }
            let at = editor.text().line_start_offset(line);
            editor.set_selected_range(at..at, cx);
            editor.set_scroll_y_f64(scrolled, cx);
        });
    }
}

impl Markcenter {
    fn panes(&self, cx: &App) -> Option<Panes<'_>> {
        let Content::Document {
            text,
            view,
            document,
            changes,
            ..
        } = &self.content
        else {
            return None;
        };
        let list = text.read(cx).list_state().clone();
        let document = document.read(cx);
        Some(Panes {
            editor: document.open_editor().cloned(),
            current: document.changes == *changes
                && self.is_settled(cx)
                && list.item_count() == view.row_count(),
            list,
            view,
            changes: document.changes,
        })
    }

    /// Which part of the open Document the user sees.
    pub fn spot(&self, cx: &App) -> Option<Spot> {
        let panes = self.panes(cx)?;
        let leader = self.scrolling.leader(self.mode(cx));
        // Calculated anew, it would drift with each change of the mode.
        let held = self.scrolling.held.as_ref().filter(|held| {
            held.settled_at.is_none_or(|settled_at| {
                settled_at == panes.scrolled(leader, cx)
                    && (held.changes == panes.changes || matches!(held.spot.at, At::Line(_)))
            })
        });
        let spot = held
            .map(|held| held.spot)
            .or_else(|| panes.spot(leader, cx))?;
        let caret = self.open_editor()?.read(cx).caret(cx);
        Some(Spot {
            caret: caret.or(spot.caret),
            ..spot
        })
    }

    /// How the open Document is shown. One that cannot be changed is only rendered.
    pub fn mode(&self, cx: &App) -> Mode {
        if self.can_edit(cx) {
            self.layout.mode
        } else {
            Mode::Read
        }
    }

    pub fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) || mode == self.mode(cx) || !self.can_edit(cx) {
            return;
        }
        let Content::Document {
            document, changes, ..
        } = &self.content
        else {
            return;
        };
        if mode == Mode::Read {
            window.blur(cx);
            // A Document that is still being read is rendered anyway.
            if document.read(cx).changes != *changes && !self.navigation.is_reading() {
                self.update_view(Duration::ZERO, true, cx);
                return;
            }
        } else {
            self.focus_source(window, cx);
        }
        self.enter_mode(mode, cx);
    }

    /// Has the user write in the open Document.
    pub fn focus_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(document) = self.open_editor().cloned() {
            let app = cx.weak_entity();
            let editor = document.update(cx, |document, cx| document.editor(app, window, cx));
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
    }

    fn enter_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        let spot = self.spot(cx);
        self.layout.mode = mode;
        if self.navigation.is_going() {
            // Still on the way to another place.
            if !self.navigation.is_reading() {
                self.place_caret(cx);
            }
        } else if let Some(spot) = spot {
            self.scrolling.place(spot);
        }
        self.follow_changes(cx);
        if self.find_bar.is_some() {
            // What the bar found stands out only while it is there.
            self.highlight(cx);
        }
        cx.notify();
    }

    /// Has the rendered view follow what is typed, after a pause.
    pub fn follow_changes(&mut self, cx: &mut Context<Self>) {
        let Content::Document {
            view,
            document,
            changes,
            update,
            ..
        } = &self.content
        else {
            return;
        };
        let now = document.read(cx).changes;
        let made = if update.task.is_some() || !update.parsing.is_empty() {
            update.changes
        } else {
            *changes
        };
        if self.mode(cx) == Mode::Edit {
            self.follow_headings(cx);
            return;
        }
        if made == now {
            return;
        }
        let pause = if view.text.len() > LONG {
            LONG_PAUSE
        } else {
            PAUSE
        };
        let then_read = update.then_read;
        if self.mode(cx) == Mode::Both {
            self.scrolling.let_go();
            self.scrolling.rendered_leads = false;
        }
        self.update_view(pause, then_read, cx);
    }

    /// Renders the source as it is after the `pause`, and `then_read`s it.
    fn update_view(&mut self, pause: Duration, then_read: bool, cx: &mut Context<Self>) {
        let Content::Document {
            document, update, ..
        } = &mut self.content
        else {
            return;
        };
        let document = document.clone();
        let changes = document.read(cx).changes;
        // Gone with the content, so it never reaches another Document.
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(pause).await;
            let (made_of, source) = cx.update(|cx| {
                let open = document.read(cx);
                open.take_source(cx);
                (open.changes, open.document.clone())
            });
            let made = cx.background_spawn(async move { ViewText::of(&source.text()) });
            let made = made.await;
            // Fails only once the window is gone.
            let _ = this.update(cx, |this, cx| this.show_update(made, made_of, cx));
        });
        update.changes = changes;
        update.then_read = then_read;
        update.task = Some(task);
        cx.notify();
    }

    /// Goes on with the update of a content that was taken away for a while, which may have ended
    /// without it.
    pub fn resume_update(&mut self, cx: &mut Context<Self>) {
        if let Content::Document { update, .. } = &mut self.content {
            update.task = None;
        }
        self.settle(cx);
        self.follow_changes(cx);
    }

    /// Renders the open Document as another program left it, which the `edits` lead to. What the user
    /// sees stays in its place.
    pub fn show_edits(&mut self, made: ViewText, edits: Edits, cx: &mut Context<Self>) {
        let Content::Document {
            document, update, ..
        } = &mut self.content
        else {
            return;
        };
        update.task = None;
        update.edits = Some(edits);
        let made_of = document.read(cx).changes;
        self.show_update(made, made_of, cx);
    }

    fn show_update(&mut self, made: ViewText, made_of: usize, cx: &mut Context<Self>) {
        let Content::Document { text, update, .. } = &mut self.content else {
            return;
        };
        if self.navigation.is_drawn() {
            text.update(cx, |text, cx| text.set_text(&made.text, cx));
        }
        update.changes = made_of;
        update.parsing.push((made, made_of));
        // Not dropped: this runs in it.
        if let Some(task) = update.task.take() {
            task.detach();
        }
        self.settle(cx);
        // Typed meanwhile.
        self.follow_changes(cx);
        cx.notify();
    }

    /// Takes over an update of the view once that shows it, which takes a while to parse when it is
    /// long.
    pub fn take_update(&mut self, cx: &mut Context<Self>) {
        let drawn = self.navigation.is_drawn();
        let Content::Document {
            text,
            view,
            changes,
            update,
            ..
        } = &mut self.content
        else {
            return;
        };
        if update.parsing.is_empty() {
            return;
        }
        let rendered = text.read(cx).rendered_text();
        // The view gets its first text only once it is drawn.
        let shown = |(made, _): &(ViewText, usize)| !drawn || made.text == rendered.source();
        let Some(ix) = update.parsing.iter().rposition(shown) else {
            return;
        };
        let Some((made, made_of)) = update.parsing.drain(..=ix).next_back() else {
            return;
        };
        let top = update.edits.take().and_then(|edits| {
            let top = text.read(cx).list_state().logical_scroll_top().item_ix;
            let start = edits.moved(view.to_source(view.row_start(top)?));
            Some(made.row_at(made.from_source(start))?.0)
        });
        self.navigation.change_rows(view.changed_rows(&made), top);
        **view = made;
        *changes = made_of;
        if std::mem::take(&mut update.then_read) {
            self.enter_mode(Mode::Read, cx);
        }
    }

    /// Scrolls the panes, right before they are drawn: the leading one to where it is asked to be,
    /// and the other one to the same place.
    fn line_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = self.mode(cx);
        let mut scrolling = std::mem::take(&mut self.scrolling);
        if let Some(panes) = self.panes(cx)
            && scroll_panes(&mut scrolling, &panes, mode, cx)
        {
            // The layout tells whether they are there.
            window.request_animation_frame();
        }
        if mode != Mode::Edit && !self.navigation.is_drawn() && self.open_editor().is_some() {
            // The view does not tell when it was drawn if this read its state before.
            cx.on_next_frame(window, |this, _, cx| this.text_changed(cx));
        }
        self.scrolling = scrolling;
    }

    /// The user presses or scrolls in the `pane`.
    fn touch(&mut self, pane: Pane, cx: &mut Context<Self>) {
        let mut scrolling = std::mem::take(&mut self.scrolling);
        scrolling.let_go();
        scrolling.at_key = None;
        scrolling.rendered_leads = pane == Pane::Rendered;
        if let (Some(followed), Some(panes)) = (&mut scrolling.followed, self.panes(cx)) {
            // Only what comes now is to be followed.
            *followed = (pane, panes.scrolled(pane, cx), panes.shape(cx));
        }
        self.scrolling = scrolling;
    }

    /// The user presses a key in the source, which may scroll it, but need not.
    fn touch_key(&mut self, cx: &mut Context<Self>) {
        self.scrolling.let_go();
        let panes = self.panes(cx);
        self.scrolling.at_key = panes.map(|panes| panes.scrolled(Pane::Source, cx));
    }

    /// The open Document as the mode wants it, or why there is none.
    pub fn shown(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let source = self.source(window, cx);
        self.line_up(window, cx);
        let both = source.is_some() && self.mode(cx) == Mode::Both;
        let rendered = (source.is_none() || both).then(|| self.content(cx));
        h_flex()
            .flex_1()
            .min_h_0()
            .items_stretch()
            .children(source.map(|source| {
                pane(Pane::Source, cx)
                    .capture_key_down(cx.listener(|this, _, _, cx| this.touch_key(cx)))
                    .child(source)
            }))
            .children(rendered.map(|rendered| {
                pane(Pane::Rendered, cx)
                    .when(both, |pane| {
                        pane.border_l_1().border_color(cx.theme().border)
                    })
                    .child(rendered)
            }))
    }

    pub fn mode_buttons(&self, cx: &Context<Self>) -> Option<Div> {
        self.open_editor().filter(|_| self.can_edit(cx))?;
        let (key, both_key) = if cfg!(target_os = "macos") {
            ("⌘E", "⇧⌘E")
        } else {
            ("Ctrl+E", "Ctrl+Shift+E")
        };
        let button = |id, icon, tooltip: &str, key, mode| {
            Button::new(id)
                .ghost()
                .small()
                .icon(icon)
                .selected(self.mode(cx) == mode)
                .tooltip(format!("{tooltip} ({key})"))
                .on_click(cx.listener(move |this, _, window, cx| this.set_mode(mode, window, cx)))
        };
        let [read, edit, both] = [
            tr("Read", "읽기"),
            tr("Edit", "편집"),
            tr("Side by side", "나란히 보기"),
        ];
        // Of a long Document this takes a moment.
        let rendering =
            matches!(&self.content, Content::Document { update, .. } if update.then_read);
        let rendering = rendering.then(|| {
            div()
                .mr_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(tr("Rendering…", "렌더링 중…"))
        });
        Some(
            h_flex()
                .mr_2()
                .occlude()
                .children(rendering)
                .child(button("read", IconName::BookOpen, read, key, Mode::Read))
                .child(button("edit", IconName::Pencil, edit, key, Mode::Edit))
                .child(button(
                    "both",
                    IconName::Columns2,
                    both,
                    both_key,
                    Mode::Both,
                )),
        )
    }
}

/// Returns whether something has to be done again after the next layout.
fn scroll_panes(scrolling: &mut Scrolling, panes: &Panes, mode: Mode, cx: &mut App) -> bool {
    if let Some(before) = scrolling.at_key
        && panes.scrolled(Pane::Source, cx) != before
    {
        scrolling.at_key = None;
        scrolling.rendered_leads = false;
    }
    let leader = scrolling.leader(mode);
    let shape = panes.shape(cx);
    let mut moved = false;
    if let Some(held) = &mut scrolling.held
        && held.settled_at.is_none()
    {
        if held.scrolled_in == Some(shape) {
            held.settled_at = Some(panes.scrolled(leader, cx));
            held.changes = panes.changes;
        } else if leader == Pane::Source || panes.current {
            let shown = panes.show(&held.spot, leader, cx);
            held.scrolled_in = shown.then_some(shape);
            moved = true;
        }
    }
    if mode == Mode::Both && panes.current {
        let now = (leader, panes.scrolled(leader, cx), shape);
        if scrolling.followed != Some(now) {
            let other = match leader {
                Pane::Source => Pane::Rendered,
                Pane::Rendered => Pane::Source,
            };
            let spot = panes
                .spot(leader, cx)
                .map(|spot| Spot { top: None, ..spot });
            let shown = spot.is_some_and(|spot| panes.show(&spot, other, cx));
            scrolling.followed = shown.then_some(now);
            scrolling.at_key = None;
            moved = true;
        }
    }
    if scrolling.show_caret && !moved {
        scrolling.show_caret = false;
        if mode != Mode::Read {
            panes.show_caret(cx);
        }
    }
    moved
}

/// Notices when the user presses or scrolls in it.
fn pane(pane: Pane, cx: &Context<Markcenter>) -> Div {
    let app = cx.weak_entity();
    let wheel = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            // Before what is in the pane scrolls.
            window.on_mouse_event(move |_: &ScrollEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && hitbox.should_handle_scroll(window) {
                    // Fails only once the window is gone.
                    let _ = app.update(cx, |app, cx| app.touch(pane, cx));
                }
            });
        },
    );
    v_flex()
        .relative()
        .flex_1()
        .min_w_0()
        .capture_any_mouse_down(cx.listener(move |app, _, _, cx| app.touch(pane, cx)))
        .child(wheel.absolute().size_full())
}
