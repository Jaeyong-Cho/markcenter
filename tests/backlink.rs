//! The Backlinks of a Document, followed file by file.

use std::fs;

use markcenter::backlink::{Backlink, Index};
use markcenter::link::Documents;
use markcenter::vault::Vault;

fn index(files: &[(&str, &str)]) -> Index {
    let mut index = Index::default();
    for (document, text) in files {
        index.update(document, Some(text));
    }
    index
}

fn documents(paths: &[&str]) -> Documents {
    Documents::new(paths.iter().map(|path| (*path).to_owned()).collect())
}

/// The Document and the marked part of each.
fn found(backlinks: &[Backlink]) -> Vec<(&str, &str)> {
    let found = backlinks.iter();
    found
        .map(|it| (&*it.document, &it.text[it.shown.clone()]))
        .collect()
}

#[test]
fn both_kinds_of_links_are_backlinks() {
    let index = index(&[
        ("b.md", "See [[a#One|this]].\n"),
        ("c/d.md", "Or [that](../a.md#one), not [this](a.md).\n"),
        ("a.md", "[[b]]\n"),
    ]);
    let documents = documents(&["a.md", "b.md", "c/d.md"]);
    assert_eq!(
        found(&index.backlinks(&documents, "a.md")),
        [
            ("b.md", "[[a#One|this]]"),
            ("c/d.md", "[that](../a.md#one)")
        ]
    );
}

#[test]
fn a_name_leads_elsewhere_once_a_document_comes_or_goes() {
    let index = index(&[("x/b.md", "[[a]]\n")]);
    let before = documents(&["a.md", "x/b.md"]);
    assert_eq!(found(&index.backlinks(&before, "a.md")).len(), 1);
    // The same folder comes first.
    let after = documents(&["a.md", "x/a.md", "x/b.md"]);
    assert_eq!(index.backlinks(&after, "a.md"), []);
    assert_eq!(found(&index.backlinks(&after, "x/a.md")).len(), 1);
}

#[test]
fn the_links_of_the_document_itself_are_none() {
    let index = index(&[("a.md", "# One\n\n[[#One]] [[a]] [x](a.md)\n")]);
    assert_eq!(index.backlinks(&documents(&["a.md"]), "a.md"), []);
}

#[test]
fn a_backlink_follows_the_text_of_its_document() {
    let documents = documents(&["a.md", "b.md"]);
    let mut index = index(&[("b.md", "[[a]]\n")]);
    index.update("b.md", Some("New.\n\nNow [[a|here]].\n"));
    let backlinks = index.backlinks(&documents, "a.md");
    assert_eq!(found(&backlinks), [("b.md", "[[a|here]]")]);
    assert_eq!(
        (backlinks[0].at, &*backlinks[0].text),
        (10, "Now [[a|here]].")
    );
    index.update("b.md", None);
    assert_eq!(index.backlinks(&documents, "a.md"), []);
}

#[test]
fn a_definition_is_seen_where_it_is_used() {
    let source = "One [x][a], two [a].\n\n[a]: a.md\n[b]: a.md\n";
    let index = index(&[("b.md", source)]);
    let backlinks = index.backlinks(&documents(&["a.md", "b.md"]), "a.md");
    let places: Vec<_> = backlinks.iter().map(|it| it.at).collect();
    assert_eq!(places, [4, 16, 32]);
    let written: Vec<_> = backlinks
        .iter()
        .map(|it| &source[it.link.range.clone()])
        .collect();
    assert_eq!(written, ["[a]: a.md", "[a]: a.md", "[b]: a.md"]);
}

#[test]
fn what_is_far_from_the_link_is_cut_off() {
    let source = format!(
        "{}가[[a]]나{}\r\nnext\n",
        "앞 ".repeat(100),
        " 뒤".repeat(100)
    );
    let index = index(&[("b.md", &source)]);
    let backlinks = index.backlinks(&documents(&["a.md", "b.md"]), "a.md");
    assert_eq!(found(&backlinks), [("b.md", "[[a]]")]);
    let text = &backlinks[0].text;
    assert!(text.starts_with('…') && text.ends_with('…'), "{text}");
    assert!(text.contains("앞 가[[a]]나 뒤"), "{text}");
    assert!(text.chars().count() < 130, "{text}");
}

#[test]
fn a_link_over_two_lines_shows_the_first() {
    let index = index(&[("b.md", "See [this\r\nthing](a.md) now.\r\n")]);
    let backlinks = index.backlinks(&documents(&["a.md", "b.md"]), "a.md");
    assert_eq!(found(&backlinks), [("b.md", "[this")]);
}

#[test]
fn only_the_changed_files_of_a_vault_are_read() {
    let folder = tempfile::tempdir().unwrap();
    let write = |file: &str, text: &str| fs::write(folder.path().join(file), text).unwrap();
    let vault = Vault::local(folder.path());
    let documents = documents(&["a.md", "b.md", "c.md"]);
    let files = ["b.md", "c.md", "d.txt"].map(str::to_owned);
    for file in &files {
        write(file, "[[a]]\n");
    }
    let mut index = Index::default();
    index.read(&vault, &files);
    let linking = |index: &Index| -> Vec<String> {
        let backlinks = index.backlinks(&documents, "a.md").into_iter();
        backlinks.map(|it| it.document).collect()
    };
    assert_eq!(linking(&index), ["b.md", "c.md"]);

    let before = index.clone();
    fs::remove_file(folder.path().join("b.md")).unwrap();
    write("c.md", "nothing\n");
    index.read(&vault, &files[..1]);
    assert_eq!(linking(&index), ["c.md"]);
    // What was read before stays as it is.
    assert_eq!(linking(&before), ["b.md", "c.md"]);
}
