//! The text a Document is shown as, and where its source is in it.

use markcenter::view_text::ViewText;

fn shown(source: &str) -> String {
    ViewText::of(source).text
}

#[test]
fn text_without_callouts_and_math_is_shown_as_written() {
    let source = "# 제목\r\n\r\n> quote\n\n[!note]\n\n- [ ] a\n";

    assert_eq!(shown(source), source);
}

#[test]
fn a_callout_is_shown_as_its_kind() {
    assert_eq!(shown("> [!note]\n> a\n"), "> [!note]\n> a\n");
    assert_eq!(shown("> [!TIP]\n> a\n"), "> [!tip]\n> a\n");
    assert_eq!(shown("a\n\n> [!tldr]\n> b\n"), "a\n\n> [!abstract]\n> b\n");
    assert_eq!(shown("> [!warning]"), "> [!warning]");
}

#[test]
fn a_callout_of_an_unknown_kind_is_a_note() {
    assert_eq!(shown("> [!recipe]\n> a\n"), "> [!note]\n> a\n");
    assert_eq!(shown("> [!레시피]\n> a\n"), "> [!note]\n> a\n");
}

#[test]
fn the_title_of_a_callout_is_a_heading_in_it() {
    assert_eq!(
        shown("> [!tip] Use *this*\n> a\n"),
        "> [!tip-titled]\n> #### Use *this* #\n> a\n"
    );
    assert_eq!(shown("> [!tip] 제목  "), "> [!tip-titled]\n> #### 제목 #  ");
    // Whatever it ends with.
    assert_eq!(
        shown("  > [!tip]  About C #\r\n  > a\r\n"),
        "  > [!tip-titled]\n> #### About C # #\r\n  > a\r\n"
    );
}

#[test]
fn a_callout_that_folds_is_shown_open() {
    assert_eq!(shown("> [!tip]-\n> a\n"), "> [!tip]\n> a\n");
    assert_eq!(
        shown("> [!tip]+ Title\n> a\n"),
        "> [!tip-titled]\n> #### Title #\n> a\n"
    );
}

#[test]
fn a_callout_keeps_lines_that_go_on_without_a_mark() {
    assert_eq!(
        shown("> [!tip] Title\na\nb\n\nc\n"),
        "> [!tip-titled]\n> #### Title #\n> a\nb\n\nc\n"
    );
}

#[test]
fn a_quote_that_only_resembles_a_callout_stays_one() {
    for source in [
        "> [!note](https://example.com)\n",
        "> [!note]: a\n",
        "> [!note]a\n",
        "> \\[!note]\n> a\n",
        "> [!]\n> a\n",
        "> a\n> [!note]\n",
        "    > [!note]\n",
        "```\n> [!NOTE]\n```\n",
        // The view draws only those at the top level.
        "- > [!NOTE]\n  > a\n",
    ] {
        assert_eq!(shown(source), source);
    }
}

#[test]
fn math_within_a_line_is_code() {
    assert_eq!(shown("so $x^2$ is\n"), "so `$x^2$` is\n");
    assert_eq!(shown("| $x$ |\n|-|\n"), "| `$x$` |\n|-|\n");
    assert_eq!(shown("> [!tip] $x$\n"), "> [!tip-titled]\n> #### `$x$` #\n");
    // As many as the text around it does not have.
    assert_eq!(shown("a ` b $x$\n"), "a ` b ``$x$``\n");
    // The view shows a block of math as code by itself.
    assert_eq!(shown("$$\nx\n$$\n"), "$$\nx\n$$\n");
}

#[test]
fn sums_of_money_are_not_math() {
    for source in ["spent $5 and $10\n", "$5-$10\n", "`$x$`\n", "\\$x$\n"] {
        assert_eq!(shown(source), source);
    }
}

#[test]
fn a_position_in_the_source_is_that_of_the_same_text_in_the_view() {
    let source = "가 $x$\n\n> [!TLDR]- 제목\n> 본문\n\n- [ ] 끝\n";
    let view = ViewText::of(source);
    assert_eq!(
        view.text,
        "가 `$x$`\n\n> [!abstract-titled]\n> #### 제목 #\n> 본문\n\n- [ ] 끝\n"
    );

    for text in ["가", "$x$", "제목", "본문", "[ ]", "끝"] {
        let (in_source, in_view) = (source.find(text).unwrap(), view.text.find(text).unwrap());
        assert_eq!(view.from_source(in_source), in_view, "{text}");
        assert_eq!(view.to_source(in_view), in_source, "{text}");
    }
    assert_eq!(view.from_source(source.len()), view.text.len());
    assert_eq!(view.to_source(view.text.len()), source.len());
}

#[test]
fn a_position_in_rewritten_text_is_where_that_starts() {
    let source = "> [!TLDR] 제목\n";
    let view = ViewText::of(source);

    let name = source.find("TLDR").unwrap();
    assert_eq!(view.from_source(name + 2), name);
    assert_eq!(view.to_source(name + "abstract".len() - 1), name);
    // The mark of the heading stands for the space before the title.
    let mark = view.text.find("####").unwrap();
    assert_eq!(view.to_source(mark), source.find(" 제목").unwrap());
}
