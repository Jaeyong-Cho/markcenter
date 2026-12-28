//! Going back and forward between places.

use markcenter::history::History;

#[test]
fn going_back_and_forward_returns_to_where_each_place_was_left() {
    let mut history = History::default();
    history.visit("a, scrolled");
    history.visit("b");

    assert_eq!(history.back("c, scrolled"), Some("b"));
    assert_eq!(history.back("b, scrolled"), Some("a, scrolled"));
    assert_eq!(history.back("a"), None);
    assert_eq!(history.forward("a, again"), Some("b, scrolled"));
    assert_eq!(history.forward("b"), Some("c, scrolled"));
    assert_eq!(history.forward("c"), None);
    assert_eq!(history.back("c"), Some("b"));
}

#[test]
fn a_new_place_takes_the_way_forward() {
    let mut history = History::default();
    history.visit("a");
    history.back("b");
    assert!(history.can_go_forward() && !history.can_go_back());

    history.visit("a");
    assert!(!history.can_go_forward() && history.can_go_back());
    assert_eq!(history.forward("c"), None);
}
