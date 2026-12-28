//! The headings of a Document, and which one a Link leads to.

use markcenter::heading::{Fragment, Heading, headings};

/// The text of the heading that `fragment` leads to, and where it starts.
fn found(source: &str, fragment: Fragment) -> Option<(String, usize)> {
    let headings = headings(source);
    let Heading { text, at, .. } = fragment.find(&headings)?;
    Some((text.clone(), *at))
}

fn by_anchor(source: &str, anchor: &str) -> Option<usize> {
    found(source, Fragment::Anchor(anchor.into())).map(|(_, at)| at)
}

fn by_text(source: &str, text: &str) -> Option<usize> {
    found(source, Fragment::Text(text.into())).map(|(_, at)| at)
}

fn anchors(source: &str) -> Vec<String> {
    headings(source).into_iter().map(|h| h.anchor).collect()
}

#[test]
fn headings_are_those_that_the_document_shows() {
    let source = "# One\n\n```\n# no\n```\n\nTwo\n---\n\n> ## Three\n\n- ### Four\n";
    let headings: Vec<_> = headings(source)
        .into_iter()
        .map(|h| (h.level, h.text, h.at))
        .collect();

    assert_eq!(
        headings,
        [
            (1, "One".into(), 0),
            (2, "Two".into(), source.find("Two").unwrap()),
            (2, "Three".into(), source.find("## Three").unwrap()),
            (3, "Four".into(), source.find("### Four").unwrap()),
        ]
    );
}

#[test]
fn an_anchor_is_the_one_that_github_gives() {
    assert_eq!(anchors("# Hello, World!\n"), ["hello-world"]);
    assert_eq!(anchors("# 설치 방법 (macOS)\n"), ["설치-방법-macos"]);
    assert_eq!(anchors("# a - b_c\n"), ["a---b_c"]);
    assert_eq!(
        anchors("# Use `cargo` and *this* [one](x)\n"),
        ["use-cargo-and-this-one"]
    );
}

#[test]
fn headings_that_repeat_have_anchors_of_their_own() {
    assert_eq!(
        anchors("# 예시\n# 예시\n# 예시-1\n# 예시\n"),
        ["예시", "예시-1", "예시-1-1", "예시-2"]
    );
}

#[test]
fn an_anchor_leads_to_its_heading() {
    let source = "# 개요\n\n## 예시\n\n## 예시\n";
    assert_eq!(by_anchor(source, "예시"), source.find("## 예시"));
    assert_eq!(by_anchor(source, "예시-1"), source.rfind("## 예시"));
    assert_eq!(by_anchor(source, "예시-2"), None);
    // As some write them.
    assert_eq!(by_anchor("# My Part\n", "My-Part"), Some(0));
    // Hangul in parts, as macOS writes it.
    assert_eq!(by_anchor("# 가\n", "\u{1100}\u{1161}"), Some(0));
}

#[test]
fn a_text_leads_to_the_first_heading_with_it() {
    let source = "# 개요\n\n## Use *this* now\n\n## 개요\n";
    assert_eq!(by_text(source, "개요"), Some(0));
    let marked = source.find("## Use");
    assert_eq!(by_text(source, "Use this now"), marked);
    assert_eq!(by_text(source, "Use *this* now"), marked);
    assert_eq!(by_text(source, " use  THIS now "), marked);
    assert_eq!(by_text(source, "this"), None);
}

#[test]
fn a_text_need_not_hold_what_a_link_cannot() {
    assert_eq!(by_text("# C# [a|b]^2\n", "C a b 2"), Some(0));
    assert_eq!(by_text("# About C#\n", "About C#"), Some(0));
}

#[test]
fn a_text_that_no_heading_has_may_be_an_anchor() {
    let source = "# 예시\n\n# 예시\n";
    assert_eq!(by_text(source, "예시-1"), source.rfind("# 예시"));
    // The text comes first.
    let source = "# 예시\n\n# 예시\n\n# 예시-1\n";
    assert_eq!(by_text(source, "예시-1"), source.find("# 예시-1"));
}

#[test]
fn the_text_for_a_link_to_a_heading_leads_back_to_it() {
    let source = "# 예시\n\n# C# `x`\n\n# 예시\n\n# ![a](b.png)\n";
    let headings = headings(source);
    let texts: Vec<_> = (0..headings.len())
        .map(|ix| Heading::link_text(&headings, ix))
        .collect();

    let expected = ["예시", "C x", "예시-1"].map(|text| Some(text.to_owned()));
    assert_eq!(texts[..3], expected);
    // Nothing to write.
    assert_eq!(texts[3], None);
    for (text, heading) in texts.into_iter().flatten().zip(&headings) {
        assert_eq!(by_text(source, &text), Some(heading.at));
    }
}
