//! The box above a Document that says what went wrong.

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, StyledExt as _, h_flex, v_flex};
use gpui_kit::*;

/// Says `what` went wrong and what to do now, with the `cause` below.
pub fn problem(what: &'static str, now: String, cause: String, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .m_2()
        .p_3()
        .gap_2()
        .text_sm()
        .border_1()
        .border_color(theme.border)
        .rounded(theme.radius)
        .child(
            h_flex()
                .gap_2()
                .font_semibold()
                .child(Icon::new(IconName::TriangleAlert).text_color(theme.danger))
                .child(what),
        )
        .child(now)
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(cause),
        )
}
