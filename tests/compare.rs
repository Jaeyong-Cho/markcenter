//! How two versions of a text differ.

use markcenter::compare::{Edits, patch};

/// The text that follows `place` in `new`, for a place given by what follows it in `old`.
fn moved<'a>(old: &str, new: &'a str, place: &str) -> &'a str {
    let at = old.find(place).unwrap();
    &new[Edits::between(old, new).moved(at)..]
}

#[test]
fn a_place_stays_with_the_text_after_it() {
    let old = "one\n\ntwo\n\nthree\n";
    let new = "zero\n\none\n\ntwo and a half\n\nthree\n";

    assert!(moved(old, new, "one").starts_with("one"));
    assert!(moved(old, new, "three").starts_with("three"));
    assert!(moved(old, old, "two").starts_with("two"));
}

#[test]
fn a_place_in_what_was_replaced_goes_to_where_that_was() {
    let new = "one\nABC\nthree\n";
    assert_eq!(moved("one\ntwo\nthree\n", new, "wo"), "ABC\nthree\n");
    assert_eq!(moved("one\ntwo\n", "one\n", "wo"), "");
    // Never within a letter.
    assert_eq!(moved("가나\n", "가다\n", "나"), "다\n");
}

#[test]
fn a_place_within_a_line_stays_when_the_line_only_grows() {
    assert_eq!(moved("ab cd\n", "ab X cd\n", "cd"), "cd\n");
}

#[test]
fn the_span_of_the_edits_makes_the_new_text_from_the_old() {
    let texts = ["", "a", "a\nb\n", "가\n나\n", "각\n나\n", "x\na\nb\ny"];
    for old in texts {
        for new in texts {
            let mut edited = old.to_owned();
            if let Some((before, after)) = Edits::between(old, new).span() {
                edited.replace_range(before, &new[after]);
            }
            assert_eq!(edited, new);
        }
    }
}

#[test]
fn a_patch_leads_from_theirs_to_mine() {
    assert_eq!(
        patch("one\ntwo\n", "one\nzwei").unwrap(),
        "--- theirs\n+++ mine\n@@ -1,2 +1,2 @@\n one\n-two\n+zwei\n\\ No newline at end of file\n"
    );
}

#[test]
fn line_breaks_alone_make_no_patch() {
    assert_eq!(patch("a\r\nb\r\n", "a\nb\n"), None);
    assert!(!patch("a\r\nb\r\n", "a\nc\n").unwrap().contains('\r'));
}
