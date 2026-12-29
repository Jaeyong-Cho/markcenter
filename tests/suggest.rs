//! What is suggested while the user writes a Link, and what that inserts.

use markcenter::heading::{Fragment, headings};
use markcenter::link::{Documents, Lead, Place, links};
use markcenter::suggest::{Suggestion, suggestions};

/// The Document that the user edits.
const FROM: &str = "notes/today.md";

/// A Vault holding `documents`, each with its text.
struct Vault(&'static [(&'static str, &'static str)]);

impl Vault {
    fn documents(&self) -> Documents {
        Documents::new(self.0.iter().map(|(path, _)| (*path).into()).collect())
    }

    /// What is suggested in `written`, where `^` is the caret.
    fn suggest(&self, written: &str) -> Vec<Suggestion> {
        let (source, caret) = at_caret(written);
        suggestions(&source, caret, FROM, &self.documents(), |path| {
            let (_, text) = self.0.iter().find(|(own, _)| *own == path)?;
            Some((*text).into())
        })
    }

    fn labels(&self, written: &str) -> Vec<String> {
        let suggested = self.suggest(written).into_iter();
        suggested.map(|suggestion| suggestion.label).collect()
    }

    /// The text after the suggestion with the `label` and the `detail` was accepted.
    fn accept(&self, written: &str, label: &str, detail: &str) -> String {
        let suggested = self.suggest(written);
        let chosen = suggested
            .iter()
            .find(|one| one.label == label && one.detail == detail)
            .unwrap_or_else(|| panic!("no {label} ({detail}) in {suggested:?}"));
        let (mut source, _) = at_caret(written);
        source.replace_range(chosen.range.clone(), &chosen.text);
        source
    }

    /// Where the only Link in `source` leads.
    fn lead(&self, source: &str) -> Lead {
        let links = links(source);
        assert_eq!(links.len(), 1, "{source}");
        self.documents().lead(FROM, &links[0].to)
    }
}

fn at_caret(written: &str) -> (String, usize) {
    (written.replacen('^', "", 1), written.find('^').unwrap())
}

fn to(document: &str) -> Lead {
    Lead::Document(Place {
        document: document.into(),
        heading: None,
    })
}

#[test]
fn a_name_is_suggested_after_two_brackets() {
    let vault = Vault(&[
        ("notes/today.md", ""),
        ("plan.md", ""),
        ("a/Airplane.md", ""),
    ]);
    assert_eq!(vault.labels("see [[^]]"), ["plan", "Airplane", "today"]);
    // Those that start with it come first.
    assert_eq!(vault.labels("see [[PLA^]]"), ["plan", "Airplane"]);
    assert_eq!(vault.labels("[[a/^"), ["Airplane"]);
    assert_eq!(vault.labels("[[md^]]"), [""; 0]);
    assert_eq!(vault.labels("[pla^]"), [""; 0]);
    assert_eq!(vault.labels("[[plan]] pla^"), [""; 0]);
}

#[test]
fn an_accepted_name_replaces_what_was_typed() {
    let vault = Vault(&[("plan.md", ""), ("old.md", "")]);
    let accept = |written| vault.accept(written, "plan", "");
    assert_eq!(accept("see [[pl^]] now"), "see [[plan]] now");
    assert_eq!(accept("see [[pl^ now"), "see [[plan]] now");
    assert_eq!(accept("[[^ and [[old]]"), "[[plan]] and [[old]]");
    // The heading was one of the other Document, the label is the user's.
    assert_eq!(accept("[[p^old#Then|the *plan*]]"), "[[plan|the *plan*]]");
    assert_eq!(
        accept("| a |\n| - |\n| [[p^\\|b]] |"),
        "| a |\n| - |\n| [[plan\\|b]] |"
    );
}

#[test]
fn nothing_is_suggested_where_brackets_make_no_link() {
    let vault = Vault(&[("plan.md", "")]);
    for written in [
        "`[[^]]`",
        "```sh\nif [[^ -f x ]]; then\n```",
        "    [[^]]",
        "\\[[^]]",
        "![[^]]",
        "[[plan|^]]",
        "[[\n^]]",
    ] {
        assert_eq!(vault.labels(written), [""; 0], "{written}");
    }
    assert_eq!(vault.labels("- `x` [[^]] `y`"), ["plan"]);
}

#[test]
fn documents_of_the_same_name_are_told_apart() {
    let vault = Vault(&[
        ("same.md", ""),
        ("a/same.md", ""),
        ("notes/same.md", ""),
        ("notes/same.markdown", ""),
    ]);
    for (detail, label, document) in [
        ("", "same", "same.md"),
        ("a", "same", "a/same.md"),
        ("notes", "same", "notes/same.md"),
        ("notes", "same.markdown", "notes/same.markdown"),
    ] {
        let source = vault.accept("[[same^]]", label, detail);
        assert_eq!(vault.lead(&source), to(document), "{source}");
    }
}

#[test]
fn a_document_that_no_name_leads_to_gets_a_standard_link() {
    let vault = Vault(&[
        ("C# [1].md", ""),
        ("notes/a|b.md", ""),
        ("notes/www.example.com.md", ""),
        ("x^y/me@example.com.md", ""),
        ("a`b.md", ""),
        ("$5.md", ""),
        ("Case.md", ""),
        ("case.md", ""),
        ("x: y.md", ""),
        (" space.md", ""),
        ("space.md", ""),
    ]);
    let documents = vault.documents();
    let suggested = vault.suggest("[[^]]");
    assert_eq!(suggested.len(), vault.0.len());
    let mut led: Vec<_> = suggested
        .iter()
        .map(|suggestion| match vault.lead(&suggestion.text) {
            Lead::Document(place) => place.document,
            lead => panic!("{suggestion:?} {lead:?}"),
        })
        .collect();
    led.sort();
    let mut all: Vec<_> = vault.0.iter().map(|(path, _)| (*path).to_owned()).collect();
    all.sort();
    assert_eq!(led, all);
    assert_eq!(documents.name_of("C# [1].md"), None);
    assert_eq!(
        vault.accept("see [[C^]] now", "C# [1]", ""),
        "see [C\\# \\[1\\]](../C%23%20%5B1%5D.md) now"
    );
    assert_eq!(
        vault.accept("[[a^|*b*]]", "a|b", "notes"),
        "[*b*](a%7Cb.md)"
    );
    // A backtick or a dollar in the rest of the line would pair with the one in the name.
    assert_eq!(
        vault.lead(&vault.accept("[[a^]] ` $3", "a`b", "")),
        to("a`b.md")
    );
    assert_eq!(
        vault.lead(&vault.accept("[[5^]] ` $3", "$5", "")),
        to("$5.md")
    );
}

#[test]
fn hangul_is_matched_while_a_syllable_is_incomplete() {
    // The second is stored in separate letters, as macOS may do.
    const APART: &str = "\u{1112}\u{116a}\u{110b}\u{116f}\u{11af}";
    let vault = Vault(&[
        ("한글 값.md", ""),
        ("\u{1112}\u{116a}\u{110b}\u{116f}\u{11af}.md", ""),
    ]);
    for typed in [
        "ㅎ",
        "하",
        "한",
        "한ㄱ",
        "한그",
        "한글",
        "글",
        "한글 ㄱ",
        "갑",
        "값",
    ] {
        assert!(
            vault
                .labels(&format!("[[{typed}^]]"))
                .contains(&"한글 값".into()),
            "{typed}"
        );
    }
    // The last letter of a syllable may be the first of the next, and a vowel may grow.
    for typed in ["호", "화", "황", "화우", "화워", "화월"] {
        assert_eq!(vault.labels(&format!("[[{typed}^]]")), [APART], "{typed}");
    }
    assert_eq!(vault.labels("[[한굴^]]"), [""; 0]);
    let source = vault.accept("[[화우^]]", APART, "");
    assert_eq!(vault.lead(&source), to(vault.0[1].0));
}

const HEADINGS: &str = "# 예시\n\n## C# [e]\n\n## 예시\n\n## www.a.com\n\n## costs $5\n\n### ^\n";

/// Where each suggestion for the heading of the Document at `document` leads.
fn assert_leads_to_headings(vault: &Vault, written: &str, document: &str, source: &str) {
    let headings = headings(source);
    let suggested = vault.suggest(written);
    // Nothing leads to the last one.
    assert_eq!(suggested.len(), headings.len() - 1, "{suggested:?}");
    for (suggestion, heading) in suggested.iter().zip(&headings) {
        assert_eq!(suggestion.label, heading.text);
        let Lead::Document(place) = vault.lead(&suggestion.text) else {
            panic!("{suggestion:?}");
        };
        assert_eq!(place.document, document);
        assert_eq!(place.heading.unwrap().find(&headings), Some(heading));
    }
}

#[test]
fn headings_are_suggested_after_a_name() {
    let vault = Vault(&[
        ("guide.md", HEADINGS),
        ("a/same.md", HEADINGS),
        ("same.md", "# Other\n"),
        ("C#/x.md", HEADINGS),
    ]);
    assert_leads_to_headings(&vault, "[[guide#^]]", "guide.md", HEADINGS);
    assert_leads_to_headings(&vault, "[[a/same#^]]", "a/same.md", HEADINGS);
    assert_eq!(vault.labels("[[same#^]]"), ["Other"]);
    assert_eq!(
        vault.labels("[[guide#c^]]"),
        ["C# [e]", "www.a.com", "costs $5"]
    );
    assert_eq!(vault.labels("[[guide#ㅇㅖㅅ^]]"), ["예시", "예시"]);
    assert_eq!(
        vault.accept("[[guide#예^|그것]]", "예시", "guide"),
        "[[guide#예시|그것]]"
    );
    assert_eq!(vault.labels("[[nowhere#^]]"), [""; 0]);
}

#[test]
fn a_name_that_is_not_complete_stands_for_the_first_suggestion() {
    let vault = Vault(&[("guide.md", "# One\n"), ("a/guidance.md", "# Two\n")]);
    assert_eq!(vault.accept("[[gui#^]]", "One", "guide"), "[[guide#One]]");
    // It is one in a folder that no name can hold.
    let vault = Vault(&[("C#/x.md", "# Two\n")]);
    assert_eq!(vault.accept("[[x#^]]", "Two", "x"), "[[x#Two]]");
}

#[test]
fn headings_of_the_same_document_are_those_of_its_draft() {
    let vault = Vault(&[(FROM, "# Saved\n")]);
    assert_eq!(vault.labels("[[#^]]\n\n# Draft\n"), ["Draft"]);
    assert_eq!(vault.labels("[[today#^]]\n\n# Draft\n"), ["Draft"]);
    let source = vault.accept("[[#^]]\n\n# Draft\n", "Draft", "today");
    assert_eq!(source, "[[#Draft]]\n\n# Draft\n");
    assert_eq!(
        vault.lead(&source),
        Lead::Document(Place {
            document: FROM.into(),
            heading: Some(Fragment::Text("Draft".into())),
        })
    );
    let written = format!("[[#^]]\n\n{HEADINGS}");
    assert_leads_to_headings(&vault, &written, FROM, &at_caret(&written).0);
}

#[test]
fn a_name_with_a_hash_is_still_suggested_past_it() {
    let vault = Vault(&[("C# notes.md", ""), ("c.md", "# Not this\n\n# Other\n")]);
    assert_eq!(vault.labels("[[C#^]]"), ["Not this", "Other", "C# notes"]);
    assert_eq!(vault.labels("[[C# no^]]"), ["Not this", "C# notes"]);
}
