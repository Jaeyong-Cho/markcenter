//! Where a link or an image of a Document leads.

use markcenter::target::Target;

fn file(path: &str) -> Target {
    Target::InVault(path.into())
}

#[test]
fn a_relative_path_starts_at_the_folder_of_the_document() {
    assert_eq!(Target::of("note.md", "img/a.png"), file("img/a.png"));
    assert_eq!(Target::of("guide/note.md", "a.png"), file("guide/a.png"));
    assert_eq!(Target::of("guide/note.md", "./a.png"), file("guide/a.png"));
    assert_eq!(Target::of("guide/note.md", "../a.png"), file("a.png"));
    assert_eq!(Target::of("a/b/note.md", "../../c/d.pdf"), file("c/d.pdf"));
}

#[test]
fn a_path_may_be_percent_encoded_and_have_a_query_or_fragment() {
    assert_eq!(
        Target::of("note.md", "%EA%B7%B8%EB%A6%BC%201.png"),
        file("그림 1.png")
    );
    assert_eq!(Target::of("note.md", "그림 1.png"), file("그림 1.png"));
    assert_eq!(Target::of("note.md", "a.pdf#page=2"), file("a.pdf"));
    assert_eq!(Target::of("note.md", "a.png?raw=true"), file("a.png"));
    assert_eq!(Target::of("note.md", "50%25%20%23.png"), file("50% #.png"));
}

#[test]
fn a_web_address_leads_to_the_web() {
    for url in [
        "https://example.com/a?b#c",
        "http://localhost:8000/a%20b.png",
        "HTTPS://EXAMPLE.COM",
        "mailto:someone@example.com",
    ] {
        assert_eq!(Target::of("note.md", url), Target::Web(url.into()));
    }
    // What a web address cannot hold is encoded: macOS ignores one that does.
    assert_eq!(
        Target::of("note.md", "https://example.com/한 글"),
        Target::Web("https://example.com/%ED%95%9C%20%EA%B8%80".into())
    );
}

#[test]
fn a_fragment_leads_to_the_document_itself() {
    assert_eq!(Target::of("guide/note.md", "#제목"), file("guide/note.md"));
}

#[test]
fn everything_else_is_out_of_reach() {
    for url in [
        "../a.png",
        "a/../../a.png",
        "%2e%2e/a.png",
        "/etc/passwd",
        "//example.com/a.png",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "vscode://file/a",
        "data:image/png;base64,AAAA",
        "C:/a.png",
    ] {
        assert_eq!(Target::of("note.md", url), Target::OutOfReach, "{url}");
    }
    #[cfg(windows)]
    for url in ["C:a.png", "..\\a.png", "a\\..\\..\\b.png", "\\\\server\\a"] {
        assert_eq!(Target::of("note.md", url), Target::OutOfReach, "{url}");
    }
}
