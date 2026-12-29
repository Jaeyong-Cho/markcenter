//! What a moved Document or folder changes in the Links of a Vault.

use markcenter::relink::Move;

/// The `text` of the `document` once the item at `from` is at `to`, and how many of its Links
/// changed.
fn repaired(
    documents: &[&str],
    (from, to): (&str, &str),
    (document, text): (&str, &str),
) -> (String, usize) {
    let documents = documents.iter().map(|path| (*path).to_owned()).collect();
    let moved = Move::new(documents, from.into(), to.into());
    match moved.repair(document, text).unwrap() {
        Some(repaired) => (repaired.text, repaired.links),
        None => (text.into(), 0),
    }
}

#[test]
fn a_name_follows_the_document_and_all_else_stays() {
    let text = "# note\r\n\r\nSee [[ note # A b | the note ]], [[NOTE]] and note.\r\n";
    assert_eq!(
        repaired(&["a.md", "note.md"], ("note.md", "memo.md"), ("a.md", text)),
        (
            "# note\r\n\r\nSee [[ memo # A b | the note ]], [[memo]] and note.\r\n".into(),
            2
        )
    );
}

/// Each Link by itself, as it is written before and after the move.
fn check(documents: &[&str], moved: (&str, &str), document: &str, links: &[(&str, &str)]) {
    for (before, after) in links {
        let (text, _) = repaired(documents, moved, (document, before));
        assert_eq!(text, *after, "{before} in {document}");
    }
}

#[test]
fn a_name_keeps_its_form() {
    let documents = ["a.md", "guide/note.md", "x/b.md"];
    check(
        &documents,
        ("guide/note.md", "x/memo.md"),
        "a.md",
        &[
            ("[[note.md]]", "[[memo.md]]"),
            ("[[guide/note]]", "[[x/memo]]"),
            ("[[/guide/note]]", "[[/x/memo]]"),
            ("[[guide/note.md#h|l]]", "[[x/memo.md#h|l]]"),
            (
                "| a |\n|-|\n| [[note\\|l]] |",
                "| a |\n|-|\n| [[memo\\|l]] |",
            ),
            // These are no Links to it.
            ("[[no]] `[[note]]` [[b]]", "[[no]] `[[note]]` [[b]]"),
        ],
    );
    // It still leads there.
    check(
        &documents,
        ("guide/note.md", "x/note.md"),
        "a.md",
        &[("[[note]]", "[[note]]")],
    );
}

#[test]
fn a_name_leads_to_the_same_document_although_another_now_has_it() {
    // `note.md` takes over the name from the other.
    check(
        &["a.md", "deep/er/note.md", "x/old.md"],
        ("x/old.md", "note.md"),
        "a.md",
        &[
            ("[[note]]", "[[deep/er/note]]"),
            ("[[old]]", "[[note]]"),
            ("[[er/note]]", "[[er/note]]"),
        ],
    );
    // It leaves the name to the other.
    check(
        &["a.md", "deep/note.md", "note.md"],
        ("note.md", "deep/er/note.md"),
        "a.md",
        &[("[[note]]", "[[deep/er/note]]")],
    );
    // From the moved Document another is the nearest.
    check(
        &["x/a.md", "x/note.md", "y/note.md"],
        ("x/a.md", "y/a.md"),
        "x/a.md",
        &[("[[note]]", "[[x/note]]")],
    );
}

#[test]
fn an_address_follows_what_moves() {
    check(
        &["a.md", "guide/note.md", "x/b.md"],
        ("guide/note.md", "x/새 memo.md"),
        "a.md",
        &[
            (
                "[*t*](guide/note.md#h \"guide/note.md\")",
                "[*t*](x/새%20memo.md#h \"guide/note.md\")",
            ),
            ("[t]( <guide/note.md> 't')", "[t]( <x/새%20memo.md> 't')"),
            ("[t](./guide/note.md?q)", "[t](./x/새%20memo.md?q)"),
            // Written with encoded letters, it stays so.
            ("[t](%67uide/note.md)", "[t](x/%EC%83%88%20memo.md)"),
            (
                "> [t][r]\n>\n> [r]:\n>   guide/note.md 'T'",
                "> [t][r]\n>\n> [r]:\n>   x/새%20memo.md 'T'",
            ),
            (
                "[`](`\\](x](guide/note.md) ![\\](y [z]](guide/note.md)",
                "[`](`\\](x](x/새%20memo.md) ![\\](y [z]](x/새%20memo.md)",
            ),
            (
                "[a][r] [b][r]\r\n\r\n[r]: guide/note.md\r\n",
                "[a][r] [b][r]\r\n\r\n[r]: x/새%20memo.md\r\n",
            ),
            ("[](guide/note.md)", "[](x/새%20memo.md)"),
            (
                "[t](x/b.md) [t](https://a.com/guide/note.md) [t](#h)",
                "[t](x/b.md) [t](https://a.com/guide/note.md) [t](#h)",
            ),
        ],
    );
}

#[test]
fn an_address_in_the_moved_document_leads_where_it_led() {
    check(
        &["guide/a.md", "guide/b (1).md", "c.md"],
        ("guide/a.md", "x/y/a.md"),
        "guide/a.md",
        &[
            ("[t](b%20%281%29.md#h)", "[t](../../guide/b%20%281%29.md#h)"),
            ("[t](b\\ (1).md) [[b (1)]]", "[t](b\\ (1).md) [[b (1)]]"),
            ("[t](<b (1).md>)", "[t](<../../guide/b (1).md>)"),
            ("[t](../c.md)", "[t](../../c.md)"),
            ("[t](../guide/)", "[t](../../guide/)"),
            ("[t](../../outside.md)", "[t](../../../outside.md)"),
            // Not a Document, but it would no longer open.
            ("[t](a.pdf)", "[t](../../guide/a.pdf)"),
            ("![[x]](img\\_1.png)", "![[x]](../../guide/img\\_1.png)"),
            (
                "[![a](p.png)](../c.md)",
                "[![a](../../guide/p.png)](../../c.md)",
            ),
            (
                "[t](a.md) [t](/c.md) <https://a.com>",
                "[t](a.md) [t](/c.md) <https://a.com>",
            ),
        ],
    );
}

#[test]
fn all_in_a_moved_folder_stays_together() {
    let documents = ["a.md", "guide/b.md", "guide/deep/c.md", "guide 2/d.md"];
    let moved = ("guide", "x/manual");
    check(
        &documents,
        moved,
        "a.md",
        &[
            ("[t](guide/deep/c.md)", "[t](x/manual/deep/c.md)"),
            ("![t](guide/p.png)", "![t](x/manual/p.png)"),
            ("[[guide/b]] [[c]]", "[[x/manual/b]] [[c]]"),
            ("[t](guide%202/d.md)", "[t](guide%202/d.md)"),
        ],
    );
    check(
        &documents,
        moved,
        "guide/b.md",
        &[
            ("[t](deep/c.md) [[deep/c]]", "[t](deep/c.md) [[deep/c]]"),
            ("[t](../a.md)", "[t](../../a.md)"),
        ],
    );
}

#[test]
fn a_name_that_no_brackets_can_hold_becomes_an_address() {
    check(
        &["guide/a.md", "note.md"],
        ("note.md", "C# [1].md"),
        "guide/a.md",
        &[
            (
                "[[note#A b!|the *n*]]",
                "[the *n*](../C%23%20%5B1%5D.md#a-b)",
            ),
            ("[[note]]", "[C\\# \\[1\\]](../C%23%20%5B1%5D.md)"),
            (
                "| a |\n|-|\n| [[note\\|l]] |",
                "| a |\n|-|\n| [l](../C%23%20%5B1%5D.md) |",
            ),
        ],
    );
}

#[test]
fn a_change_of_case_only_is_followed() {
    check(
        &["a.md", "note.md"],
        ("note.md", "Note.md"),
        "a.md",
        &[("[t](note.md) [[note]]", "[t](Note.md) [[note]]")],
    );
}
