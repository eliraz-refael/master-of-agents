//! The keymap per view, the hints, and the footer's editor.

use moa_core::panel::View;
use moa_view::editor::{Edited, Editor};
use moa_view::keys::{Action, Key, actions, hint};

/// The picture's tabs (the spike's six).
const TABS: [View; 6] = [
    View::Plan,
    View::Today,
    View::Projects,
    View::Tree,
    View::Activity,
    View::Status,
];

/// Every view a panel lists, with the tab the picture shows.
fn every_view() -> Vec<(View, Option<View>)> {
    let mut out: Vec<(View, Option<View>)> = TABS.iter().map(|v| (*v, None)).collect();
    out.extend(TABS.iter().map(|t| (View::Picture, Some(*t))));
    out
}

fn key_of(word: &str) -> Key {
    match word {
        "Tab" => Key::Tab,
        "BackTab" => Key::BackTab,
        "Right" => Key::Right,
        "Left" => Key::Left,
        "Up" => Key::Up,
        "Down" => Key::Down,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        "Enter" => Key::Enter,
        "Space" => Key::Char(' '),
        c => {
            let mut chars = c.chars();
            let k = chars.next().expect("a key");
            assert!(chars.next().is_none(), "one character: {c}");
            Key::Char(k)
        }
    }
}

fn has_all(view: View, tab: Option<View>, keys: &str) {
    for word in keys.split_whitespace() {
        assert!(
            !actions(view, tab, key_of(word)).is_empty(),
            "{view} (tab {tab:?}): {word} has no action"
        );
    }
}

#[test]
fn every_spec_key_has_an_action() {
    has_all(View::Tree, None, "n N + m r D a x R");
    has_all(View::Plan, None, "d x n N a s l h Right Left");
    has_all(View::Picture, Some(View::Plan), "d x n N a s");
    for (view, tab) in [
        (View::Status, None),
        (View::Projects, None),
        (View::Picture, Some(View::Status)),
    ] {
        has_all(view, tab, "a x n N");
    }
    has_all(View::Projects, None, "n N");
    has_all(View::Today, None, "d o p n N Tab");
    has_all(View::Plan, None, "Tab");
    for tab in TABS {
        has_all(
            View::Picture,
            Some(tab),
            "Tab BackTab l h Right Left 1 2 3 4 5 6 q",
        );
    }
    for (view, tab) in every_view() {
        has_all(
            view,
            tab,
            "j k Up Down g G Home End PageUp PageDown Enter Space",
        );
    }
}

#[test]
fn moving_keys_mean_the_same_everywhere() {
    for (view, tab) in every_view() {
        for (keys, action) in [
            ("j Down", Action::Down),
            ("k Up", Action::Up),
            ("g Home", Action::Top),
            ("G End", Action::Bottom),
            ("PageUp", Action::PageUp),
            ("PageDown", Action::PageDown),
            ("Enter Space", Action::Activate),
        ] {
            for word in keys.split_whitespace() {
                assert_eq!(actions(view, tab, key_of(word)), [action], "{view} {word}");
            }
        }
        assert_eq!(actions(view, tab, Key::Ctrl('c')), [Action::Quit]);
    }
}

#[test]
fn the_picture_has_its_own_tab_keys_and_q() {
    let p = |k| actions(View::Picture, Some(View::Status), k);
    assert_eq!(p(Key::Tab), [Action::NextTab]);
    assert_eq!(p(Key::Char('l')), [Action::NextTab]);
    assert_eq!(p(Key::BackTab), [Action::PrevTab]);
    assert_eq!(p(Key::Left), [Action::PrevTab]);
    assert_eq!(p(Key::Char('1')), [Action::Tab(1)]);
    assert_eq!(p(Key::Char('6')), [Action::Tab(6)]);
    assert_eq!(p(Key::Char('7')), []);
    assert_eq!(p(Key::Char('q')), [Action::Quit]);
    for view in TABS {
        assert_eq!(actions(view, None, Key::Char('q')), [], "{view}: q");
        let face = matches!(view, View::Plan | View::Today);
        let tab: &[Action] = if face { &[Action::Face] } else { &[] };
        assert_eq!(actions(view, None, Key::Tab), tab, "{view}: Tab");
    }
}

#[test]
fn the_day_faces_keys_and_n_is_new_elsewhere() {
    let key = Key::Char;
    let day = [
        ('d', Action::Done),
        ('o', Action::OffToday),
        ('p', Action::DayPopup),
        ('n', Action::NewSession),
        ('N', Action::ChooseAccount),
    ];
    for (c, action) in day {
        assert_eq!(actions(View::Today, None, key(c)), [action], "{c}");
        assert_eq!(
            actions(View::Picture, Some(View::Today), key(c)),
            [action],
            "{c}"
        );
        // The plan panel on its day face reads the today view's keys.
        assert_eq!(
            actions(View::Plan, Some(View::Today), key(c)),
            [action],
            "{c}"
        );
    }
    // Its old keys went.
    for c in ['y', 'x', 'a'] {
        assert_eq!(actions(View::Today, None, key(c)), [], "{c}");
    }
    // Tab flips the face; in the picture it is the next tab.
    assert_eq!(actions(View::Plan, None, Key::Tab), [Action::Face]);
    assert_eq!(
        actions(View::Plan, Some(View::Plan), Key::Tab),
        [Action::Face]
    );
    assert_eq!(
        actions(View::Plan, Some(View::Today), Key::Tab),
        [Action::Face]
    );
    assert_eq!(actions(View::Today, None, Key::Tab), [Action::Face]);
    assert_eq!(
        actions(View::Picture, Some(View::Today), Key::Tab),
        [Action::NextTab]
    );
    // The big picture keeps its own keys.
    assert_eq!(
        actions(View::Plan, Some(View::Plan), key('d')),
        [Action::Done]
    );
    assert_eq!(
        actions(View::Plan, Some(View::Plan), key('x')),
        [Action::Drop]
    );
    let n = key('n');
    assert_eq!(actions(View::Tree, None, n), [Action::NewSession]);
    assert_eq!(actions(View::Status, None, n), [Action::NewSession]);
    assert_eq!(
        actions(View::Projects, None, Key::Char('N')),
        [Action::ChooseAccount]
    );
}

/// `w` asks for a new worktree session in the tree and the projects view, and in the
/// picture's tabs of those two; nowhere else.
#[test]
fn w_is_a_new_worktree_in_the_tree_and_projects() {
    let w = Key::Char('w');
    for (view, tab) in every_view() {
        let want: &[Action] = match tab.unwrap_or(view) {
            View::Tree | View::Projects => &[Action::NewWorktree],
            _ => &[],
        };
        assert_eq!(actions(view, tab, w), want, "{view} (tab {tab:?})");
    }
}

#[test]
fn x_in_the_plan_only_drops() {
    let x = Key::Char('x');
    assert_eq!(actions(View::Plan, None, x), [Action::Drop]);
    assert_eq!(actions(View::Picture, Some(View::Plan), x), [Action::Drop]);
    assert!(actions(View::Picture, Some(View::Status), x).contains(&Action::Close));
    assert!(actions(View::Tree, None, x).contains(&Action::Close));
}

#[test]
fn the_plan_opens_closes_and_shelves_but_the_pictures_arrows_switch_tabs() {
    for k in [Key::Right, Key::Char('l')] {
        assert_eq!(actions(View::Plan, None, k), [Action::Expand]);
        assert_eq!(
            actions(View::Picture, Some(View::Plan), k),
            [Action::NextTab]
        );
    }
    for k in [Key::Left, Key::Char('h')] {
        assert_eq!(actions(View::Plan, None, k), [Action::Collapse]);
        assert_eq!(
            actions(View::Picture, Some(View::Plan), k),
            [Action::PrevTab]
        );
    }
    let s = Key::Char('s');
    assert_eq!(actions(View::Plan, None, s), [Action::Shelve]);
    assert_eq!(
        actions(View::Picture, Some(View::Plan), s),
        [Action::Shelve]
    );
    assert_eq!(actions(View::Status, None, s), []);
    assert_eq!(actions(View::Projects, None, Key::Right), []);
}

#[test]
fn the_picture_rows_follow_its_tab() {
    let r = Key::Char('R');
    assert_eq!(actions(View::Tree, None, r), [Action::Restart]);
    assert_eq!(
        actions(View::Picture, Some(View::Tree), r),
        [Action::Restart]
    );
    assert_eq!(actions(View::Picture, Some(View::Status), r), []);
    assert_eq!(
        actions(View::Picture, Some(View::Plan), Key::Char('d')),
        [Action::Done]
    );
    assert_eq!(actions(View::Status, None, Key::Char('d')), []);
}

#[test]
fn hints_are_the_spikes() {
    let tree = "⏎/click open · n new · w worktree · + group · m move · r rename · D del group · \
                a archive · x close";
    assert_eq!(hint(View::Tree, false), tree);
    assert_eq!(
        hint(View::Tree, true),
        format!("{tree} · R restart under moa")
    );
    assert_eq!(
        hint(View::Plan, false),
        "⏎/click open · ←→ fold · s shelve · d done · x drop · a archive · n/N new · tab today"
    );
    // Session rows take `a`, `x`, `n` and `N` in the status, today and projects views (V21).
    assert_eq!(
        hint(View::Status, false),
        "⏎/click jump · j/k · a archive · x close · n/N new · Ctrl-a / find"
    );
    assert_eq!(
        hint(View::Today, false),
        "⏎ go · d done · o off today · p plan · n/N new · tab big picture"
    );
    assert_eq!(
        hint(View::Projects, false),
        "⏎ expand · a archive · x close · n new session · w worktree · N choose account"
    );
    assert_eq!(hint(View::Activity, true), "j/k scroll");
    assert_eq!(
        hint(View::Picture, false),
        "1-6/tab · j/k · ⏎ open · n/N new · a archive · x close · y/n suggestion · q quit"
    );
}

fn typed(e: &mut Editor, s: &str) {
    for c in s.chars() {
        assert_eq!(e.key(Key::Char(c)), Edited::Typing);
    }
}

#[test]
fn editor_keys() {
    let mut e = Editor::new("title:", "");
    typed(&mut e, "fix the  bug");
    assert_eq!(e.text, "fix the  bug");
    assert_eq!(e.key(Key::Backspace), Edited::Typing);
    assert_eq!(e.text, "fix the  bu");
    assert_eq!(e.key(Key::Ctrl('w')), Edited::Typing);
    assert_eq!(e.text, "fix the  ");
    e.key(Key::Ctrl('w'));
    assert_eq!(e.text, "fix ");
    e.key(Key::Ctrl('w'));
    assert_eq!(e.text, "");
    typed(&mut e, "word");
    e.key(Key::Ctrl('w'));
    assert_eq!(e.text, "", "a single word goes whole");
    typed(&mut e, "gone");
    assert_eq!(e.key(Key::Ctrl('u')), Edited::Typing);
    assert_eq!(e.text, "");
    assert_eq!(e.key(Key::Backspace), Edited::Typing, "nothing to erase");

    typed(&mut e, "  hello  ");
    assert_eq!(e.key(Key::Up), Edited::Typing, "other keys do nothing");
    assert_eq!(e.text, "  hello  ");
    assert_eq!(e.key(Key::Enter), Edited::Done("hello".into()));

    let mut e = Editor::new("folder:", "~/private");
    assert_eq!(e.key(Key::Esc), Edited::Cancelled);

    let mut e = Editor::new("title:", "");
    e.paste("a\nb");
    assert_eq!(e.text, "a b");

    let mut e = Editor::new("t:", "");
    e.paste("🇮🇱 launch 👍🏽\r\nnow\u{2028}x\u{202e}y");
    assert_eq!(
        e.text, "🇮🇱 launch 👍🏽 now xy",
        "a paste keeps what typing keeps"
    );
    assert_eq!(
        e.shown(40),
        "t: IL launch 👍 now xy",
        "and is cleaned only to draw"
    );

    let e = Editor::new("folder:", "~/private/lantern/src");
    assert_eq!(e.shown(40), "folder: ~/private/lantern/src");
    assert_eq!(e.shown(10), "antern/src", "the end is kept");
}

#[test]
fn the_editor_erases_and_shows_by_display_width() {
    let mut e = Editor::new("title:", "日本");
    e.key(Key::Backspace);
    assert_eq!(e.text, "日");
    let e = Editor::new("t:", "語語語");
    assert_eq!(e.shown(5), "語語", "a wide character never splits");
}

/// B7: the console's input moves its cursor (Left, Right, Home, End) by grapheme; typing and
/// a paste go in at the cursor and Backspace, Ctrl-w and Ctrl-u erase before it. A ZWJ
/// sequence is one grapheme. `view` keeps the cursor in sight, cleaned for drawing.
#[test]
fn editor_moves_its_cursor() {
    let mut e = Editor::new("", "held");
    assert_eq!(e.at, 4, "a prefill leaves the cursor at its end");
    for _ in 0..2 {
        assert!(e.step(Key::Left));
    }
    typed(&mut e, "XY");
    assert_eq!((e.text.as_str(), e.at), ("heXYld", 4));
    e.key(Key::Backspace);
    assert_eq!(
        (e.text.as_str(), e.at),
        ("heXld", 3),
        "erases before the cursor"
    );
    assert!(e.step(Key::Home));
    assert_eq!(e.at, 0);
    e.key(Key::Backspace);
    assert_eq!(e.text, "heXld", "nothing before the cursor");
    assert!(e.step(Key::Left));
    assert_eq!(e.at, 0, "the start stops it");
    assert!(e.step(Key::End));
    assert_eq!(e.at, 5);
    e.step(Key::Right);
    assert_eq!(e.at, 5, "the end stops it");
    assert!(!e.step(Key::Up), "Up isn't the cursor's");

    // A family emoji (ZWJ) is one grapheme: one step over it, one Backspace erases it.
    let family = "👨\u{200d}👩\u{200d}👧";
    let mut e = Editor::new("", format!("a{family}b"));
    assert_eq!(e.at, 3);
    e.step(Key::Left);
    e.step(Key::Left);
    assert_eq!(e.at, 1);
    e.step(Key::Right);
    e.key(Key::Backspace);
    assert_eq!((e.text.as_str(), e.at), ("ab", 1));

    // Ctrl-w drops the word before the cursor, Ctrl-u all before it; a paste goes in there.
    let mut e = Editor::new("", "one two three");
    for _ in 0..5 {
        e.step(Key::Left);
    }
    e.key(Key::Ctrl('w'));
    assert_eq!((e.text.as_str(), e.at), ("one three", 4));
    e.paste("x\ny ");
    assert_eq!((e.text.as_str(), e.at), ("one x y three", 8));
    e.key(Key::Ctrl('u'));
    assert_eq!((e.text.as_str(), e.at), ("three", 0));

    // The view keeps the cursor in sight: the start goes when it is past the edge.
    let e = Editor::new("", "abcdefghij");
    assert_eq!(e.view(20), ("abcdefghij".to_string(), 10));
    assert_eq!(
        e.view(5),
        ("ghij".to_string(), 4),
        "a cell is kept for the cursor"
    );
    let mut e = Editor::new("", "abcdefghij");
    e.step(Key::Home);
    assert_eq!(e.view(5), ("abcde".to_string(), 0));
    let e = Editor::new("", format!("{family}\u{1b}x"));
    assert_eq!(
        e.view(10),
        ("👨 x".to_string(), 4),
        "cleaned, the ZWJ sequence one glyph"
    );
}

/// The footer's prompts keep their cursor at the end: what they type, erase and show is as
/// before the cursor came.
#[test]
fn the_footer_prompts_still_work() {
    let mut e = Editor::new("title:", "old");
    typed(&mut e, " name");
    assert_eq!(e.text, "old name");
    assert_eq!(e.at, 8);
    e.key(Key::Ctrl('w'));
    assert_eq!(e.text, "old ");
    e.key(Key::Left);
    typed(&mut e, "x");
    assert_eq!(e.text, "old x", "key() never moves the cursor");
    assert_eq!(e.shown(40), "title: old x");
    assert_eq!(e.key(Key::Enter), Edited::Done("old x".into()));
}
