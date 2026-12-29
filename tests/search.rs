//! What a search of a Vault finds, in a real folder.

use std::fs;

use markcenter::search::{self, Line, Query};
use markcenter::vault::Vault;
use tempfile::TempDir;

/// A Vault holding `documents`, each with its text.
fn vault_with(documents: &[(&str, &str)]) -> (TempDir, Vault) {
    let dir = tempfile::tempdir().unwrap();
    for (document, text) in documents {
        let file = dir.path().join(document);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let vault = Vault::local(dir.path());
    (dir, vault)
}

fn found_by_name(documents: &[&str], query: &str) -> Vec<String> {
    let documents: Vec<_> = documents.iter().map(|name| (*name, "")).collect();
    let (_dir, vault) = vault_with(&documents);
    search::by_name(&vault.documents().unwrap(), &Query::new(query))
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_part_of_the_name_finds_a_document_in_any_case() {
    let documents = ["guide/Setup.md", "notes.md", "문서/회의록.md"];

    assert_eq!(found_by_name(&documents, "SET"), ["guide/Setup.md"]);
    assert_eq!(found_by_name(&documents, "회의"), ["문서/회의록.md"]);
    assert!(found_by_name(&documents, "missing").is_empty());
}

#[test]
fn names_that_start_with_the_query_come_first_and_folders_last() {
    let documents = ["log/a.md", "blog.md", "z/logbook.md"];

    assert_eq!(
        found_by_name(&documents, "log"),
        ["z/logbook.md", "blog.md", "log/a.md"]
    );
    // Before anything is typed, all of them in the order of the Vault.
    assert_eq!(
        found_by_name(&documents, " "),
        ["log/a.md", "z/logbook.md", "blog.md"]
    );
}

/// Programs on macOS often write Hangul in file names as separate letters.
#[test]
fn hangul_is_found_however_it_is_stored() {
    let decomposed = "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}.md";

    assert_eq!(found_by_name(&[decomposed], "한글"), [decomposed]);
}

/// The lines that a search finds in `documents`.
fn found_by_text(documents: &[(&str, &str)], query: &str) -> Vec<Line> {
    let (_dir, vault) = vault_with(documents);
    let query = Query::new(query);
    search::by_text(&vault, &vault.documents().unwrap(), &query)
        .flatten()
        .collect()
}

/// The Document, the text and the match of each line.
fn shown(lines: &[Line]) -> Vec<(&str, &str, &str)> {
    lines
        .iter()
        .map(|line| (&*line.document, &*line.text, &line.text[line.found.clone()]))
        .collect()
}

#[test]
fn lines_that_hold_the_query_are_found_in_any_case() {
    let documents = [
        ("a.md", "# Title\n\n  - The Vault of vaults\nnothing\n"),
        ("b/c.md", "금고 VAULT\r\n"),
    ];

    assert_eq!(
        shown(&found_by_text(&documents, "vault")),
        [
            ("b/c.md", "금고 VAULT", "VAULT"),
            ("a.md", "- The Vault of vaults", "Vault"),
        ]
    );
    assert_eq!(
        shown(&found_by_text(&documents, "금고")),
        [("b/c.md", "금고 VAULT", "금고")]
    );
    assert!(found_by_text(&documents, " ").is_empty());
}

#[test]
fn a_line_tells_where_its_match_is_in_the_document() {
    // The first letter grows in lower case, and the Hangul of the last line is decomposed.
    let text = "\u{130}\u{130} one\r\n\r\n\t- a one\n\u{1112}\u{1161}\u{11ab} one";
    let lines = found_by_text(&[("a.md", text)], "ONE");

    let before: Vec<&str> = lines.iter().map(|line| &text[..line.at]).collect();
    assert_eq!(
        before,
        [
            "\u{130}\u{130} ",
            "\u{130}\u{130} one\r\n\r\n\t- a ",
            "\u{130}\u{130} one\r\n\r\n\t- a one\n\u{1112}\u{1161}\u{11ab} ",
        ]
    );
    assert_eq!(
        shown(&lines).iter().map(|line| line.2).collect::<Vec<_>>(),
        ["one"; 3]
    );
}

/// A paragraph is often written as one line.
#[test]
fn a_long_line_is_cut_around_its_match() {
    let text = format!("{}needle{}", "가 ".repeat(5000), " 나".repeat(5000));
    let lines = found_by_text(&[("a.md", &text)], "needle");

    let [line] = &lines[..] else {
        panic!("{lines:?}")
    };
    assert_eq!(&line.text[line.found.clone()], "needle");
    assert!(line.text.starts_with("…"));
    assert!(line.text[..line.found.start].chars().count() <= 50);
    assert!(line.text.chars().count() <= 300);
    assert!(text[line.at..].starts_with("needle"));
}

#[track_caller]
fn found_within<'a>(text: &'a str, query: &str) -> Vec<&'a str> {
    let found = Query::new(query).within(text);
    found.into_iter().map(|range| &text[range]).collect()
}

#[test]
fn every_match_in_a_text_is_found() {
    assert_eq!(Query::new("가").within("가나\n다가"), [0..3, 10..13]);
    assert_eq!(found_within("Ab aB b", "ab"), ["Ab", "aB"]);
    assert_eq!(found_within("aaa", "aa"), ["aa"]);
    assert_eq!(found_within("a b", "c"), [""; 0]);
    assert_eq!(found_within("a b", " "), [""; 0]);
    // Composed in one of them only.
    let parts = "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}";
    assert_eq!(found_within(parts, "글"), [&parts[9..]]);
    assert_eq!(found_within("한글", parts), ["한글"]);
    // Longer in lower case.
    assert_eq!(found_within("İa", "a"), ["a"]);
    assert_eq!(found_within("İa", "i"), ["İ"]);
}
