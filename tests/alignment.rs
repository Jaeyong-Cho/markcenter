//! Which part of the source stands beside which part of the rendered view.

use markcenter::view_text::ViewText;

/// The row that shows the `line` of the `source`, and which part of it.
fn row_at(source: &str, line: f64) -> Option<(usize, f64)> {
    ViewText::of(source).alignment.row_at(line)
}

#[test]
fn the_first_line_of_a_block_is_at_the_top_of_its_row() {
    let source = "# One\n\ntwo\nlines\n\n```\ncode\n```\n";
    for (line, row) in [(0., 0), (2., 1), (5., 2)] {
        assert_eq!(row_at(source, line), Some((row, 0.)), "line {line}");
    }
}

#[test]
fn a_line_within_a_block_is_as_far_down_in_its_row() {
    // The line after a block belongs to it.
    let source = "```\none\ntwo\n\n```\nlast\n";
    assert_eq!(row_at(source, 2.5), Some((0, 0.5)));
}

#[test]
fn a_long_line_takes_the_room_of_the_lines_it_wraps_to() {
    // Nine lines of the editor, and an empty one.
    let source = format!("{}\n\nnext\n", "x".repeat(70 * 9));
    assert_eq!(row_at(&source, 1.), Some((0, 0.9)));
    let source = format!("{}\n\nnext\n", "가".repeat(35 * 9));
    assert_eq!(row_at(&source, 1.), Some((0, 0.9)));
}

#[test]
fn both_ends_meet() {
    let footnote_above = "[^1]: note\n\none[^1]\n\ntwo\n";
    for (source, last) in [
        ("one\n\ntwo\n", 1),
        (footnote_above, 2),
        ("one[^1]\n\n[^1]: note\n", 1),
    ] {
        assert_eq!(row_at(source, 0.), Some((0, 0.)), "{source}");
        assert_eq!(row_at(source, 1000.), Some((last, 1.)), "{source}");
    }
    assert_eq!(row_at("", 0.), None);
}

#[test]
fn a_part_of_a_row_leads_back_to_its_line() {
    let source = "\n# One\n\ntwo\nlines\n\n- a\n- b\n\n[^1]: note\n\nend[^1]\n";
    let alignment = ViewText::of(source).alignment;
    for line in [0., 0.5, 1., 2.25, 4., 7.75, 11.] {
        let (row, part) = alignment.row_at(line).unwrap();
        let back = alignment.line_at(row, part);
        assert!((back - line).abs() < 1e-9, "{line} became {back}");
    }
}

#[test]
fn every_row_can_be_reached() {
    // The row of the footnotes has no line of its own here.
    let source = "[^1]: note\n\none[^1]\n\ntwo";
    assert_eq!(row_at(source, 4.), Some((1, 0.)));
}
