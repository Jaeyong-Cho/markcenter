//! The Links of a Document, and where each leads.

use markcenter::heading::{Fragment, headings};
use markcenter::link::{Destination, Documents, Lead, Place, link_at, links};
use markcenter::target::Target;

/// The Links of `source`: what is written there, and what it leads to.
fn found(source: &str) -> Vec<(&str, Destination)> {
    links(source)
        .into_iter()
        .map(|link| (&source[link.range], link.to))
        .collect()
}

fn name(name: &str, heading: Option<&str>) -> Destination {
    Destination::Name {
        name: name.into(),
        heading: heading.map(Into::into),
    }
}

fn url(url: &str) -> Destination {
    Destination::Url(url.into())
}

fn documents(paths: &[&str]) -> Documents {
    Documents::new(paths.iter().map(|path| (*path).to_owned()).collect())
}

fn to(document: &str) -> Lead {
    Lead::Document(Place {
        document: document.into(),
        heading: None,
    })
}

#[test]
fn links_are_standard_ones_and_names_in_brackets() {
    let source = "# See [[가]]\n\nA [b](c.md#d) and [[e#f|g]], [[h/i]].\n\n> - [[#j]]\n";
    assert_eq!(
        found(source),
        [
            ("[[가]]", name("가", None)),
            ("[b](c.md#d)", url("c.md#d")),
            ("[[e#f|g]]", name("e", Some("f"))),
            ("[[h/i]]", name("h/i", None)),
            ("[[#j]]", name("", Some("j"))),
        ]
    );
}

#[test]
fn a_link_through_a_definition_is_where_its_address_is() {
    assert_eq!(found("[a][b]\n\n[b]: c.md\n"), [("[b]: c.md", url("c.md"))]);
}

#[test]
fn a_name_in_a_table_escapes_its_bar() {
    assert_eq!(
        found("| a |\n|---|\n| [[b\\|c]] |\n"),
        [("[[b\\|c]]", name("b", None))]
    );
}

#[test]
fn a_name_may_have_spaces_around_it_and_code_in_its_heading() {
    assert_eq!(
        found("[[ a b # c | d ]] [[e#`f`]]\n"),
        [
            ("[[ a b # c | d ]]", name("a b", Some("c"))),
            ("[[e#`f`]]", name("e", Some("`f`"))),
        ]
    );
}

#[test]
fn what_only_resembles_a_name_is_no_link() {
    for source in [
        "`[[a]]`\n",
        "```\n[[a]]\n```\n",
        "    [[a]]\n",
        "$[[a]]$\n",
        "\\[[a]]\n",
        "![[a]]\n",
        "[[]]\n",
        "[[ ]]\n",
        "[[|a]]\n",
        "[[#]]\n",
        "[[a]\n",
        "[[a\nb]]\n",
        "[[a [b]]\n",
        "[[a `b]] c`\n",
    ] {
        assert_eq!(found(source), [], "{source}");
    }
    assert_eq!(found("[[[a]]](b)\n"), [("[[[a]]](b)", url("b"))]);
    assert_eq!(found("[[[a]]]\n"), [("[[a]]", name("a", None))]);
}

#[test]
fn a_name_leads_to_the_document_in_the_same_folder_then_to_the_shortest_path() {
    let vault = documents(&[
        "a/deep/note.md",
        "b/note.md",
        "b/other.md",
        "long-folder/note.md",
    ]);
    assert_eq!(vault.lead("a/x.md", &name("note", None)), to("b/note.md"));
    assert_eq!(
        vault.lead("a/deep/x.md", &name("note", None)),
        to("a/deep/note.md")
    );
    assert_eq!(vault.lead("a/x.md", &name("OTHER", None)), to("b/other.md"));
    assert_eq!(
        vault.lead("a/x.md", &name("no", None)),
        Lead::Missing("no".into())
    );
}

#[test]
fn a_name_may_tell_the_folder() {
    let vault = documents(&["guide/note.md", "x/guide/note.md", "note.md", "x/note.md"]);
    let lead = |from, written| vault.lead(from, &name(written, None));
    assert_eq!(lead("x/a.md", "guide/note"), to("guide/note.md"));
    assert_eq!(lead("a.md", "x/guide/note"), to("x/guide/note.md"));
    // From the top of the Vault.
    assert_eq!(lead("x/a.md", "note"), to("x/note.md"));
    assert_eq!(lead("x/a.md", "/note"), to("note.md"));
    assert_eq!(
        lead("a.md", "/other/note"),
        Lead::Missing("/other/note".into())
    );
    // The end of a path is enough, the end of a folder is not.
    let vault = documents(&["x/my guide/note.md"]);
    assert_eq!(
        vault.lead("a.md", &name("my guide/note", None)),
        to("x/my guide/note.md")
    );
    assert_eq!(
        vault.lead("a.md", &name("guide/note", None)),
        Lead::Missing("guide/note".into())
    );
}

#[test]
fn a_name_may_have_the_extension_and_dots() {
    let vault = documents(&["v1.2.md", "a.markdown", "b.md", "b.markdown"]);
    let lead = |written| vault.lead("x.md", &name(written, None));
    assert_eq!(lead("v1.2"), to("v1.2.md"));
    assert_eq!(lead("v1.2.md"), to("v1.2.md"));
    assert_eq!(lead("a"), to("a.markdown"));
    assert_eq!(lead("b"), to("b.md"));
    assert_eq!(lead("b.markdown"), to("b.markdown"));
}

#[test]
fn a_name_is_the_same_in_composed_and_in_separate_letters() {
    let vault = documents(&["\u{1100}\u{1161}.md"]);
    assert_eq!(
        vault.lead("x.md", &name("가", None)),
        to("\u{1100}\u{1161}.md")
    );
    // Also in an address, for the Document that the Vault lists.
    assert_eq!(vault.lead("x.md", &url("가.md")), to("\u{1100}\u{1161}.md"));
}

#[test]
fn a_link_may_lead_to_a_heading() {
    let vault = documents(&["a.md", "b/c.md"]);
    let at = |document: &str, heading| {
        Lead::Document(Place {
            document: document.into(),
            heading: Some(heading),
        })
    };
    let (text, anchor) = (
        Fragment::Text("한 글".into()),
        Fragment::Anchor("한-글".into()),
    );
    assert_eq!(
        vault.lead("a.md", &name("c", Some("한 글"))),
        at("b/c.md", text.clone())
    );
    assert_eq!(
        vault.lead("a.md", &name("", Some("한 글"))),
        at("a.md", text)
    );
    for (from, written) in [
        ("a.md", "b/c.md#한-글"),
        ("b/x.md", "c.md?y#%ED%95%9C-%EA%B8%80"),
        ("b/c.md", "#한-글"),
    ] {
        assert_eq!(
            vault.lead(from, &url(written)),
            at("b/c.md", anchor.clone())
        );
    }
    assert_eq!(vault.lead("a.md", &url("b/c.md#")), to("b/c.md"));
}

#[test]
fn an_address_may_lead_elsewhere() {
    let vault = documents(&["a.md"]);
    let other = |written| vault.lead("a.md", &url(written));
    assert_eq!(
        other("https://a.com/b.md#c"),
        Lead::Other(Target::Web("https://a.com/b.md#c".into()))
    );
    assert_eq!(
        other("b.pdf#c"),
        Lead::Other(Target::InVault("b.pdf".into()))
    );
    assert_eq!(other("../b.md"), Lead::Other(Target::OutOfReach));
    // The Vault does not list every Document.
    assert_eq!(other(".hidden/b.md"), to(".hidden/b.md"));
}

#[test]
fn a_destination_can_be_told_by_an_address() {
    for destination in [
        name("폴더/a (b)", Some("c > d %20")),
        name("", Some("c")),
        name("a", None),
        url("b.md#c"),
    ] {
        assert_eq!(Destination::of_url(&destination.to_url()), destination);
    }
}

#[test]
fn a_document_has_the_shortest_name_that_leads_to_it_from_anywhere() {
    let vault = documents(&[
        "a.md",
        "x/a.md",
        "x/b.md",
        "y/z.md",
        "y/z.markdown",
        "c#.md",
    ]);
    let name_of = |document| vault.name_of(document);
    assert_eq!(name_of("x/b.md").as_deref(), Some("b"));
    assert_eq!(name_of("x/a.md").as_deref(), Some("x/a"));
    assert_eq!(name_of("a.md").as_deref(), Some("/a"));
    assert_eq!(name_of("y/z.markdown").as_deref(), Some("y/z.markdown"));
    // No name can hold it.
    assert_eq!(name_of("c#.md"), None);

    for document in ["a.md", "x/a.md", "x/b.md", "y/z.md", "y/z.markdown"] {
        let written = name(&vault.name_of(document).unwrap(), None);
        for from in ["a.md", "x/b.md", "y/z.md"] {
            assert_eq!(
                vault.lead(from, &written),
                to(document),
                "{document} {from}"
            );
        }
    }
}

#[test]
fn a_heading_has_a_link_that_leads_to_it_from_anywhere() {
    let vault = documents(&["a.md", "x/a.md", "b.md", "x/C# 1.md"]);
    let source = "# 예시\n\n# D [e]\n\n# 예시\n\n# ^\n";
    let headings = headings(source);
    let link = |document, ix| vault.link_to(document, &headings, ix);
    assert_eq!(link("b.md", 0), "[[b#예시]]");
    assert_eq!(link("x/a.md", 1), "[[x/a#D e]]");
    assert_eq!(link("a.md", 2), "[[/a#예시-1]]");
    // Nothing tells the heading.
    assert_eq!(link("b.md", 3), "[[b]]");
    // No name can hold a `#`, so this one leads there only from the same folder.
    let standard = link("x/C# 1.md", 1);
    assert_eq!(standard, "[D \\[e\\]](C%23%201.md#d-e)");
    let to = &links(&standard)[0].to;
    assert_eq!(
        vault.lead("x/a.md", to),
        Lead::Document(Place {
            document: "x/C# 1.md".into(),
            heading: Some(Fragment::Anchor("d-e".into())),
        })
    );
}

#[test]
fn a_document_for_a_name_that_leads_nowhere_is_where_the_name_leads() {
    let paths = ["Guide/Deep/a.md", "b.md"];
    for (from, name, path) in [
        ("b.md", "new", "new.md"),
        ("Guide/Deep/a.md", "new", "Guide/Deep/new.md"),
        ("Guide/Deep/a.md", "/new", "new.md"),
        ("Guide/Deep/a.md", "other/v1.2", "other/v1.2.md"),
        ("b.md", "new.markdown", "new.markdown"),
        // In the folder that is there, also where the disk tells upper from lower case.
        ("b.md", "guide/new", "Guide/new.md"),
        ("b.md", "guide/deep/new", "Guide/Deep/new.md"),
    ] {
        let link = self::name(name, None);
        let before = documents(&paths);
        assert_eq!(before.lead(from, &link), Lead::Missing(name.into()));
        assert_eq!(before.path_for(from, name), path);

        let after = documents(&[paths[0], paths[1], path]);
        assert_eq!(after.lead(from, &link), to(path));
    }
}

#[test]
fn a_link_is_found_at_an_offset_of_the_source() {
    let source = "한글 [a](b.md) [[c#D]] <https://a.com> [text][Ref] [ref]\n\n[ref]: d.md\n";
    let at = |part: &str| link_at(source, source.find(part).unwrap());
    assert_eq!(at("한글"), None);
    assert_eq!(at("[a]"), Some(url("b.md")));
    assert_eq!(at(".md)"), Some(url("b.md")));
    assert_eq!(at(" [[c"), None);
    assert_eq!(at("c#D"), Some(name("c", Some("D"))));
    assert_eq!(at("a.com"), Some(url("https://a.com")));
    // Through a definition, and there.
    assert_eq!(at("[text]"), Some(url("d.md")));
    assert_eq!(at("[ref]\n"), Some(url("d.md")));
    assert_eq!(at("d.md"), Some(url("d.md")));
    assert_eq!(link_at("[a][b]", 1), None);
}
