//! What the editor colors in the source of a Document.

use markcenter::highlight::spans;

/// What is colored in the `source`, with the name of its color.
fn colored(source: &str) -> Vec<(&str, &str)> {
    let spans = spans(source).into_iter();
    spans.map(|(range, name)| (&source[range], name)).collect()
}

#[test]
fn headings_and_marked_text_are_colored() {
    assert_eq!(
        colored("## 제목\n글 **굵게** *기울임* `코드` [a](b.md) [[이름]] 2 * 3\n#tag"),
        [
            ("## 제목\n", "title.2"),
            ("**굵게**", "emphasis.strong"),
            ("*기울임*", "emphasis"),
            ("`코드`", "text.literal"),
            ("[a]", "link_text"),
            ("(b.md)", "link_uri"),
            ("[[이름]]", "link_uri"),
        ]
    );
}

#[test]
fn a_fence_is_code_until_one_like_it() {
    assert_eq!(
        colored("````md\n```\n# code\n````\n# title"),
        [
            ("````md\n", "text.literal"),
            ("```\n", "text.literal"),
            ("# code\n", "text.literal"),
            ("````\n", "text.literal"),
            ("# title", "title.1"),
        ]
    );
}

#[test]
fn each_level_of_heading_has_its_name() {
    assert_eq!(
        colored("# 1\n###### 6\n####### 7"),
        [("# 1\n", "title.1"), ("###### 6\n", "title.6")]
    );
}
