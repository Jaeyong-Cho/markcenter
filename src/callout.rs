//! How callouts look.

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, text::MarkdownExtensions};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use markcenter::language::tr;
use markcenter::view_text::{Callout, TITLED};

/// Has the view draw every kind of callout, with its own title and without.
pub fn surfaces(extensions: MarkdownExtensions) -> MarkdownExtensions {
    Callout::ALL.into_iter().fold(extensions, |view, kind| {
        view.block_surface(kind.name(), move |_, cx| surface(kind, false, cx))
            .block_surface(format!("{}{TITLED}", kind.name()), move |_, cx| {
                surface(kind, true, cx)
            })
    })
}

/// What the text of a callout stands in.
fn surface(kind: Callout, titled: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let (icon, title, color) = match kind {
        Callout::Note => (IconName::Pencil, tr("Note", "참고"), theme.blue),
        Callout::Info => (IconName::Info, tr("Info", "정보"), theme.blue),
        Callout::Abstract => (IconName::ClipboardList, tr("Abstract", "요약"), theme.cyan),
        Callout::Todo => (IconName::ListTodo, tr("To do", "할 일"), theme.blue),
        Callout::Tip => (IconName::Lightbulb, tr("Tip", "팁"), theme.green),
        Callout::Important => (
            IconName::MessageSquareWarning,
            tr("Important", "중요"),
            theme.magenta,
        ),
        Callout::Success => (IconName::Check, tr("Success", "성공"), theme.green),
        Callout::Question => (
            IconName::MessageCircleQuestionMark,
            tr("Question", "질문"),
            theme.yellow,
        ),
        Callout::Warning => (IconName::TriangleAlert, tr("Warning", "경고"), theme.yellow),
        Callout::Caution => (IconName::OctagonAlert, tr("Caution", "주의"), theme.red),
        Callout::Failure => (IconName::X, tr("Failure", "실패"), theme.red),
        Callout::Bug => (IconName::Bug, tr("Bug", "버그"), theme.red),
        Callout::Example => (IconName::List, tr("Example", "예시"), theme.magenta),
        Callout::Quote => (IconName::Quote, tr("Quote", "인용"), theme.muted_foreground),
    };
    div()
        .relative()
        .pl_10()
        .pr_4()
        .py_3()
        .border_l_2()
        .border_color(color)
        .rounded(theme.radius)
        .bg(color.opacity(0.08))
        .child(
            div()
                .absolute()
                .top(px(15.))
                .left_3()
                .child(Icon::new(icon).small().text_color(color)),
        )
        .when(!titled, |surface| {
            // Like the heading that a title of its own is.
            surface.child(
                div()
                    .pb_1()
                    .line_height(relative(1.35))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
        })
}
