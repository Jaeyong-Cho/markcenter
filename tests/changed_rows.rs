//! Which rows of the rendered view an edit of the source changes, so that the rest can stay.

use std::ops::Range;

use markcenter::view_text::ViewText;

/// The rows that go, and how many come in their place.
fn changed(before: &str, after: &str) -> (Range<usize>, usize) {
    ViewText::of(before).changed_rows(&ViewText::of(after))
}

#[test]
fn only_the_rows_that_differ_change() {
    let before = "# One\n\ntwo\n\nthree\n";
    assert_eq!(changed(before, before), (3..3, 0));
    assert_eq!(changed(before, "# One\n\n2\n\nthree\n"), (1..2, 1));
    assert_eq!(changed(before, "# One\n\n2\n\n2.5\n\nthree\n"), (1..2, 2));
    assert_eq!(changed(before, "# One\n\nthree\n"), (1..2, 0));
    assert_eq!(changed("a\n\na\n", "a\n\na\n\na\n"), (2..2, 1));
}

#[test]
fn a_heading_that_only_moved_stays() {
    let before = "# One\n\n# Two\n\nend[^1]\n\n[^1]: note\n";
    let after = format!("# New\n\n{before}");
    assert_eq!(changed(before, &after), (0..0, 1));
}
