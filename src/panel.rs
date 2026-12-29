//! The panels at both ends of the window, whose inner edge can be dragged.

use gpui_kit::component::{
    ActiveTheme as _, TitleBar,
    resizable::{HandleEdge, resize_handle},
    v_flex,
};
use gpui_kit::*;
use markcenter::layout::Panel;

use crate::{Markcenter, theme};

const MIN_WIDTH: f32 = 120.;
const MAX_WIDTH: f32 = 400.;
const DEFAULT_WIDTH: f32 = 240.;

/// The drag of a panel's edge. It draws nothing: the edge itself follows the pointer.
#[derive(Clone, Copy)]
pub enum ResizeDrag {
    Left,
    Right,
}

impl Render for ResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// `width` brought within what a panel can be.
pub fn clamped_width(width: Pixels) -> Pixels {
    width.clamp(px(MIN_WIDTH), px(MAX_WIDTH))
}

/// The width of a panel that is open. One read from the file may be out of range or no number.
fn width(panel: Panel) -> Option<Pixels> {
    let width = panel.width.filter(|width| width.is_finite());
    panel
        .open
        .then(|| clamped_width(px(width.unwrap_or(DEFAULT_WIDTH))))
}

pub fn left(panel: Panel, body: Div, cx: &Context<Markcenter>) -> Option<Div> {
    let content = v_flex()
        .w(width(panel)?)
        .h_full()
        .bg(cx.theme().sidebar)
        .border_r_1()
        .border_color(cx.theme().sidebar_border)
        // Holds the traffic lights.
        .child(
            TitleBar::new()
                .window_controls(false)
                .child(theme::app_icon(cx)),
        )
        .child(body);
    Some(resizable(content, ResizeDrag::Left))
}

pub fn right(panel: Panel, body: Div, cx: &Context<Markcenter>) -> Option<Div> {
    let content = v_flex()
        .w(width(panel)?)
        .h_full()
        .border_l_1()
        .border_color(cx.theme().border)
        // Holds the Windows buttons.
        .child(TitleBar::new())
        .child(body);
    Some(resizable(content, ResizeDrag::Right))
}

fn resizable(content: Div, drag: ResizeDrag) -> Div {
    let (id, edge) = match drag {
        ResizeDrag::Left => ("left-edge", HandleEdge::Trailing),
        ResizeDrag::Right => ("right-edge", HandleEdge::Leading),
    };
    div().relative().flex_shrink_0().child(content).child(
        resize_handle(id, Axis::Horizontal)
            .inside(edge)
            .on_drag(drag, |drag, _, _, cx| cx.new(|_| *drag)),
    )
}
