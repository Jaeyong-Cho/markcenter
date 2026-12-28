//! The language of the texts. It holds for the whole process, so one test does all the switching.

use markcenter::language::{Language, tr};

#[test]
fn switching_changes_the_texts() {
    let text = || tr("Documents", "문서");

    assert_eq!(text(), "Documents");
    Language::Korean.select();
    assert_eq!(text(), "문서");
    Language::current().other().select();
    assert_eq!(text(), "Documents");
}

#[test]
fn only_a_korean_locale_starts_in_korean() {
    for locale in ["ko", "ko-KR", "ko_KR"] {
        assert_eq!(Language::of_locale(locale), Language::Korean, "{locale}");
    }
    // `kok` is Konkani.
    for locale in ["en-US", "kok-IN", "ja-JP", ""] {
        assert_eq!(Language::of_locale(locale), Language::English, "{locale}");
    }
}
