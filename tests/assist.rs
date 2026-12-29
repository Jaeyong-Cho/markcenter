//! What a key does to the source of a Document. `|` stands for the caret, or for both ends of what
//! is selected.

use std::ops::Range;

use markcenter::assist::{Edit, bold, enter, italic, link};

fn after(marked: &str, key: impl Fn(&str, Range<usize>) -> Option<Edit>) -> Option<String> {
    let source = marked.replace('|', "");
    let start = marked.find('|').unwrap();
    let end = marked.rfind('|').unwrap();
    let edit = key(&source, start..end.saturating_sub(1).max(start))?;
    let mut text = source;
    text.replace_range(edit.range, &edit.with);
    if !edit.selected.is_empty() {
        text.insert(edit.selected.end, '|');
    }
    text.insert(edit.selected.start, '|');
    Some(text)
}

#[track_caller]
fn entered(before: &str, expected: &str) {
    assert_eq!(after(before, enter).as_deref(), Some(expected), "{before}");
}

#[test]
fn enter_goes_on_with_a_list() {
    entered("- 가|", "- 가\n- |");
    entered("a\n\n  * b|\nc", "a\n\n  * b\n  * |\nc");
    entered("\t+   a|", "\t+   a\n\t+   |");
}

#[test]
fn enter_goes_on_with_numbers() {
    entered("1. a|", "1. a\n2. |");
    entered("9) a|\n", "9) a\n10) |\n");
    // Markdown takes nine digits at most.
    entered("999999999. a|", "999999999. a\n999999999. |");
}

#[test]
fn enter_goes_on_with_tasks_that_are_open() {
    entered("- [ ] a|", "- [ ] a\n- [ ] |");
    entered("- [x] a|", "- [x] a\n- [ ] |");
    entered("2. [X]  a|", "2. [X]  a\n3. [ ]  |");
}

#[test]
fn enter_goes_on_with_a_list_in_a_quote() {
    entered("> [!tip]\n> - a|", "> [!tip]\n> - a\n> - |");
    entered(">> 1. a|", ">> 1. a\n>> 2. |");
}

#[test]
fn enter_splits_an_item_and_takes_the_place_of_what_is_selected() {
    entered("- a|b", "- a\n- |b");
    entered("- |ab", "- \n- |ab");
    entered("- a|b\n- c|d", "- a\n- |d");
}

#[test]
fn enter_ends_the_list_in_an_empty_item() {
    entered("- a\n- |", "- a\n|");
    entered("- a\n  - |\nb", "- a\n|\nb");
    entered("1. |", "|");
    entered("- [ ] |", "|");
    entered("- [ ]|", "|");
    entered("> - a\n> - |", "> - a\n> |");
}

#[test]
fn enter_only_starts_a_new_line_elsewhere() {
    for marked in [
        "|",
        "a|",
        "-|",
        "-a|",
        "1.a|",
        "1234567890. a|",
        "**a**|",
        "> a|",
        "- - -|",
        "* * *|",
        // Before the text of the item.
        "|- a",
        "-| a",
        "- [| ] a",
        "```\n- a|\n```",
    ] {
        assert_eq!(after(marked, enter), None, "{marked}");
    }
}

#[track_caller]
fn formatted(before: &str, key: fn(&str, Range<usize>) -> Edit, expected: &str) {
    let result = after(before, |source, selected| Some(key(source, selected)));
    assert_eq!(result.as_deref(), Some(expected), "{before}");
}

#[test]
fn what_is_selected_becomes_bold_or_italic_and_plain_again() {
    formatted("a |가나| b", bold, "a **|가나|** b");
    formatted("a **|가나|** b", bold, "a |가나| b");
    formatted("a |**가나**| b", bold, "a |가나| b");
    formatted("a |가나| b", italic, "a *|가나|* b");
    formatted("a *|가나|* b", italic, "a |가나| b");
}

#[test]
fn bold_and_italic_go_together() {
    formatted("**|a|**", italic, "***|a|***");
    formatted("***|a|***", italic, "**|a|**");
    formatted("***|a|***", bold, "*|a|*");
    formatted("*|a|*", bold, "***|a|***");
    formatted("|**a** b|", italic, "*|**a** b|*");
}

#[test]
fn marks_stand_right_beside_the_text() {
    formatted("a| b |c", bold, "a **|b|** c");
    formatted("|- a\n|", bold, "- **|a|**\n");
    formatted("> 1. [ ] |a|", bold, "> 1. [ ] **|a|**");
    formatted("|## a|", bold, "## **|a|**");
}

/// Marks reach no further than their paragraph.
#[test]
fn each_line_gets_marks_of_its_own() {
    formatted("|a\n\n- b|", bold, "**|a**\n\n- **b|**");
    formatted("**|a**\n\n- **b|**", bold, "|a\n\n- b|");
    formatted("|**a**\nb|", bold, "**|a**\n**b|**");
}

#[test]
fn without_a_selection_the_marks_wait_for_text() {
    formatted("a |", bold, "a **|**");
    formatted("a **|**", bold, "a |");
    formatted("a |", italic, "a *|*");
    formatted("a **|**", italic, "a ***|***");
    formatted("- |", bold, "- **|**");
}

#[test]
fn a_link_waits_for_what_is_missing() {
    formatted("a |가 나| b", link, "a [가 나](|) b");
    formatted("a| b |c", link, "a [b](|) c");
    formatted("|https://a.b/c|", link, "[|](https://a.b/c)");
    formatted("a |", link, "a [|]()");
}
