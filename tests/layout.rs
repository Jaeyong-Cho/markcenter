//! The file that keeps the panels, the language, the window size and what is open from one run to
//! the next.

use std::fs;

use markcenter::language::Language;
use markcenter::layout::{Layout, Mode, Opened, Panel, WindowSize};

#[test]
fn a_saved_layout_loads_again_from_a_directory_that_was_not_there() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("markcenter").join("layout.toml");
    let windowed = WindowSize::Windowed {
        width: 1200.,
        height: 800.5,
    };

    for (window, mode) in [
        (WindowSize::Maximized, Mode::Read),
        (WindowSize::Fullscreen, Mode::Edit),
        (windowed, Mode::Both),
    ] {
        let layout = Layout {
            left: Panel {
                open: false,
                width: Some(260.),
            },
            right: Panel {
                open: true,
                width: Some(312.5),
            },
            language: Some(Language::Korean),
            window,
            mode,
            opened: Some(Opened {
                host: Some("server".into()),
                vault: "/home/me/notes".into(),
                document: Some("문서/첫 글.md".into()),
            }),
        };

        layout.save(&file).unwrap();

        assert_eq!(Layout::load(&file), layout);
    }
}

#[test]
fn both_panels_are_open_when_the_file_is_missing_or_malformed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("layout.toml");
    let open = Panel {
        open: true,
        width: None,
    };

    for text in [None, Some("left = wide\n")] {
        if let Some(text) = text {
            fs::write(&file, text).unwrap();
        }
        let layout = Layout::load(&file);
        assert_eq!((layout.left, layout.right), (open, open));
        assert_eq!(layout.language, None);
        assert_eq!(layout.window, WindowSize::Maximized);
        assert_eq!(layout.mode, Mode::Read);
        assert_eq!(layout.opened, None);
    }
}

#[test]
fn what_the_file_leaves_out_keeps_its_default() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("layout.toml");
    fs::write(&file, "[left]\nwidth = 300.0\n\n[right]\nopen = false\n").unwrap();

    let layout = Layout::load(&file);

    let left = Panel {
        open: true,
        width: Some(300.),
    };
    let right = Panel {
        open: false,
        width: None,
    };
    assert_eq!((layout.left, layout.right), (left, right));
}
