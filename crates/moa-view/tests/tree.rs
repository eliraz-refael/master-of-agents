//! The sessions tree, on the Lantern fixture.

use moa_core::panel::View;
use moa_core::publish::Topic;
use moa_view::ctx::Ctx;
use moa_view::data::Data;
use moa_view::fixture::{lantern, session};
use moa_view::line::{Item, Line, Tone, debug_lines};
use moa_view::text;
use moa_view::views::{self, ViewUi};

fn tree(data: &Data, ctx: &Ctx, width: u16) -> Vec<Line> {
    views::tree::build(data, ctx, &ViewUi::default(), width)
}

fn texts(lines: &[Line]) -> Vec<String> {
    lines.iter().map(Line::text).collect()
}

/// The line holding `needle`.
fn line_with<'a>(lines: &'a [Line], needle: &str) -> &'a Line {
    lines
        .iter()
        .find(|l| l.text().contains(needle))
        .unwrap_or_else(|| panic!("no line holds {needle:?}:\n{}", debug_lines(lines)))
}

#[test]
fn tree_model() {
    let (data, ctx) = lantern();
    insta::assert_snapshot!("tree_model", debug_lines(&tree(&data, &ctx, 80)));
}

#[test]
fn tree_header_counts() {
    let (data, ctx) = lantern();
    let lines = tree(&data, &ctx, 80);
    // Under moa's row.
    assert_eq!(
        lines[1].text(),
        "10 sessions · 8 live · 1 asleep · ⠸ 1 working · 1 waiting on you"
    );
    assert_eq!(lines[1].item, None);
    assert!(lines[1].animated, "its spinner ticks");
}

#[test]
fn groups_nest_with_guides_and_empty_groups_show() {
    let (data, ctx) = lantern();
    let lines = tree(&data, &ctx, 80);
    let starts = [
        "moa",
        "10 sessions",
        "▾ Private  8 · 7 live ⠸",
        "├─ ▾ Lantern  3 · 3 live ⠸",
        "│  ├─ ! Fix login",
        "│  ├─ ⠸ Rust scaffold",
        "│  └─ ◌ Import the whole archive",
        "├─ ▾ Kite  3 · 2 live",
        "│  ├─ ? Release notes",
        "│  ├─ ✓ 設計レビュー",
        "│  └─ ○ Closed thing 👨 ",
        "├─ ▾ Harbor  2 · 2 live",
        "│  ├─ ● Dev server 👍 ",
        "│  └─ ● Hand started",
        "└─ ▾ Ideas  0",
        "▾ Work  1 · 1 live",
        "└─ ▾ Harbor  1 · 1 live",
        "   └─ ✗ Migrate DB",
        "▾ Loose  1",
        "└─ 💤Old spike",
    ];
    let got = texts(&lines);
    assert_eq!(got.len(), starts.len(), "{got:#?}");
    for (line, start) in got.iter().zip(starts) {
        assert!(line.starts_with(start), "{line:?} doesn't start {start:?}");
    }
    // A group line names its node by path, a session line its session.
    assert_eq!(
        lines[3].item,
        Some(Item::Group("Private/Lantern".to_string()))
    );
    assert_eq!(lines[16].item, Some(Item::Group("Work/Harbor".to_string())));
    assert_eq!(lines[18].item, Some(Item::Group("Loose".to_string())));
    assert_eq!(lines[4].item, Some(Item::Session(session(1))));
    assert!(
        !got.iter().any(|l| l.contains("Gone")),
        "archived is left out"
    );
}

#[test]
fn a_folded_node_hides_its_subtree() {
    let (mut data, ctx) = lantern();
    data.brain.as_mut().expect("a brain row").folded =
        vec!["Private/Kite".to_string(), "Loose".to_string()];
    let lines = tree(&data, &ctx, 80);
    let got = texts(&lines);
    assert!(got.iter().any(|l| l.starts_with("├─ ▸ Kite  3 · 2 live")));
    assert!(got.iter().any(|l| l.starts_with("▸ Loose  1")));
    for gone in ["Release notes", "設計レビュー", "Closed thing", "Old spike"] {
        assert!(!got.iter().any(|l| l.contains(gone)), "{gone} still shows");
    }
    assert!(got.iter().any(|l| l.contains("Fix login")));
}

#[test]
fn columns_follow_the_width_left_after_the_guides() {
    let (data, ctx) = lantern();
    let at = |width: u16| line_with(&tree(&data, &ctx, width), "Fix login").text();
    let narrow = at(77);
    assert!(narrow.starts_with("│  ├─ "), "Fix login sits 6 cells deep");
    assert!(narrow.contains("acct- "), "{narrow:?}");
    assert!(!narrow.contains("private/lantern"), "{narrow:?}");
    assert_eq!(text::width(&narrow), 77);

    let wide = at(117);
    assert!(wide.contains("acct- "), "{wide:?}");
    assert!(wide.contains("~/private/lantern"), "{wide:?}");
    assert_eq!(text::width(&wide), 117);

    let sixty = at(57);
    assert!(sixty.contains("acct- ") && !sixty.contains("private/lantern"));

    let forty = at(37);
    assert!(!forty.contains("acct-") && !forty.contains("private/lantern"));
    assert!(forty.ends_with("  1m"), "the age stays: {forty:?}");
}

#[test]
fn asleep_takes_the_glyph_and_its_space() {
    let (mut data, ctx) = lantern();
    // Hand started joins Old spike under Loose, both one level deep.
    let mut row = serde_json::to_value(&data.sessions[&session(8)]).expect("a row");
    row["key"] = serde_json::json!(session(8).to_string());
    row["group_path"] = serde_json::Value::Null;
    data.upsert(Topic::Sessions, vec![row]);
    let lines = tree(&data, &ctx, 80);
    let column = |title: &str| {
        let line = line_with(&lines, title).text();
        let at = line.find(title).expect("the title");
        text::width(&line[..at])
    };
    assert!(
        line_with(&lines, "Old spike")
            .text()
            .contains("💤Old spike")
    );
    assert!(
        line_with(&lines, "Hand started")
            .text()
            .contains("● Hand started")
    );
    assert_eq!(column("Old spike"), column("Hand started"));
}

#[test]
fn a_session_line_animates_and_changes_with_its_age() {
    let (data, ctx) = lantern();
    let lines = tree(&data, &ctx, 80);
    assert!(line_with(&lines, "Rust scaffold").animated);
    assert!(line_with(&lines, "Fix login").animated);
    assert!(!line_with(&lines, "Release notes").animated);
    // Seen a minute ago: "1m" turns "2m" a minute later.
    let seen = data.sessions[&session(1)]
        .session
        .last_seen_at
        .expect("seen");
    assert_eq!(
        line_with(&lines, "Fix login").changes_at,
        Some(moa_core::UtcMs(seen.0 + 2 * 60_000))
    );
}

#[test]
fn no_width_or_title_breaks_a_line() {
    let (mut data, ctx) = lantern();
    let mut row = serde_json::to_value(&data.sessions[&session(1)]).expect("a row");
    row["key"] = serde_json::json!(session(1).to_string());
    row["title"] = serde_json::json!("a\u{1b}[31mred\ttitle");
    row["group_path"] = serde_json::json!("A//B/");
    data.upsert(Topic::Sessions, vec![row]);
    // A group nested past any reason.
    let mut deep = serde_json::to_value(&data.sessions[&session(2)]).expect("a row");
    deep["key"] = serde_json::json!(session(2).to_string());
    deep["group_path"] = serde_json::json!(vec!["g"; 100_000].join("/"));
    data.upsert(Topic::Sessions, vec![deep]);
    for width in [0, 1, 5, 10, 33, 34, 75, 76, 200] {
        for line in tree(&data, &ctx, width) {
            assert!(!line.text().chars().any(char::is_control), "{line:?}");
        }
    }
}

#[test]
fn quiet_is_dim_in_the_tree() {
    let (data, ctx) = lantern();
    let lines = tree(&data, &ctx, 80);
    let quiet = &line_with(&lines, "Import the whole archive").spans[0];
    assert_eq!((quiet.tone, quiet.bold), (Tone::Dim, false));
    let idle = &line_with(&lines, "Hand started").spans[0];
    assert_eq!((idle.tone, idle.bold), (Tone::Ok, false));
}

#[test]
fn a_long_wide_group_name_is_cut_to_the_width() {
    let (mut data, ctx) = lantern();
    let mut row = serde_json::to_value(&data.sessions[&session(1)]).expect("a row");
    row["key"] = serde_json::json!(session(1).to_string());
    row["group_path"] = serde_json::json!(format!("Private/{}", "設計".repeat(40)));
    data.upsert(Topic::Sessions, vec![row]);
    for width in [10u16, 40, 77] {
        let lines = tree(&data, &ctx, width);
        let group = line_with(&lines, "▾ 設");
        let w = text::width(&group.text());
        // `├─ ▾ ` is 5 cells and each character 2: at an even width the cut ends a cell short
        // rather than split one; at an odd width they fit exactly.
        let want = usize::from(width) - usize::from(width % 2 == 0);
        assert_eq!(w, want, "{width}: {:?}", group.text());
        for line in &lines {
            assert!(
                text::width(&line.text()) <= usize::from(width),
                "{width}: {line:?}"
            );
        }
    }
}

/// The moa row with `unread` replies, as the `feed` topic's state row has them.
fn with_unread(data: &mut Data, unread: u32) {
    data.moa = Some(moa_core::publish::MoaRow {
        phase: "ready".into(),
        thread: None,
        why: None,
        queued: 0,
        asking: Vec::new(),
        auto: true,
        unread,
    });
    data.touch();
}

/// The tree's first row is moa's: `moa`, with ` · N` while N of its replies are unread. It
/// is an item of its own, above the counts.
#[test]
fn the_first_row_is_moa_with_its_unread_count() {
    let (mut data, ctx) = lantern();
    let lines = tree(&data, &ctx, 80);
    assert_eq!(lines[0].text(), "moa");
    assert_eq!(lines[0].item, Some(Item::Moa));
    assert!(lines[1].text().starts_with("10 sessions"));
    with_unread(&mut data, 0);
    assert_eq!(tree(&data, &ctx, 80)[0].text(), "moa");
    with_unread(&mut data, 3);
    let lines = tree(&data, &ctx, 80);
    assert_eq!(lines[0].text(), "moa · 3");
    assert_eq!(lines[0].item, Some(Item::Moa));
    insta::assert_snapshot!("moa_row", debug_lines(&lines[..2]));
    // Never wider than the tree.
    assert_eq!(tree(&data, &ctx, 4)[0].text(), "moa ");
}

/// Enter or a click on moa's row opens moa's inbox (the quick chat).
#[test]
fn moa_s_row_opens_the_inbox() {
    use moa_view::geometry::Size;
    use moa_view::keys::Key;
    use moa_view::panel::{Mouse, Out, Panel};
    let (data, ctx) = lantern();
    let size = Size { w: 80, h: 30 };
    let mut panel = Panel::new(View::Tree);
    panel.screen(&data, &ctx, size);
    assert_eq!(
        panel.selected(),
        Some(&Item::Moa),
        "the first row is selected"
    );
    assert_eq!(panel.key(Key::Enter, &data, &ctx, size), vec![Out::Inbox]);
    assert_eq!(panel.here(&data), None);
    let screen = panel.screen(&data, &ctx, size);
    let b = screen.geometry.body;
    assert_eq!(screen.body[0].0.text(), "moa");
    let click = Mouse::Click { x: b.x, y: b.y };
    assert_eq!(panel.mouse(click, &data, &ctx, size).out, vec![Out::Inbox]);
}

/// The tree with `spot` as the session in its window's agent spot.
fn tree_with_spot(data: &Data, ctx: &Ctx, spot: Option<moa_core::model::SessionId>) -> Vec<Line> {
    let ui = ViewUi {
        spot,
        ..ViewUi::default()
    };
    views::tree::build(data, ctx, &ui, 80)
}

/// The lines whose first column holds the spot's bar.
fn marked(lines: &[Line]) -> Vec<String> {
    lines
        .iter()
        .filter(|l| l.text().starts_with('▌'))
        .map(Line::text)
        .collect()
}

/// The session in the spot gets an orange, bold bar in its first column, in place of its
/// guide; its own text and tone stay, in bold. No spot marks nothing.
#[test]
fn the_spot_session_is_marked_whatever_the_cursor() {
    let (data, ctx) = lantern();
    assert!(marked(&tree_with_spot(&data, &ctx, None)).is_empty());
    let plain = tree(&data, &ctx, 80);
    let lines = tree_with_spot(&data, &ctx, Some(session(3)));
    assert_eq!(marked(&lines).len(), 1, "{}", debug_lines(&lines));
    let line = line_with(&lines, "Release notes");
    let was = line_with(&plain, "Release notes");
    assert!(
        line.text().starts_with("▌  ├─ ? Release notes"),
        "{:?}",
        line.text()
    );
    assert_eq!(text::width(&line.text()), text::width(&was.text()));
    assert_eq!(line.spans[0].text, "▌");
    assert_eq!((line.spans[0].tone, line.spans[0].bold), (Tone::Spot, true));
    assert_eq!(
        (line.spans[1].tone, line.spans[1].bold),
        (was.spans[0].tone, true)
    );
    assert_eq!(line.item, Some(Item::Session(session(3))));
    // Every other line is as it was.
    for (got, want) in lines.iter().zip(&plain) {
        if got.item != Some(Item::Session(session(3))) {
            assert_eq!(got, want);
        }
    }
    // An archived session isn't listed: nothing is marked.
    let mut gone = data.clone();
    let mut row = serde_json::to_value(&gone.sessions[&session(3)]).expect("a row");
    row["key"] = serde_json::json!(session(3).to_string());
    row["display_state"] = serde_json::json!("archived");
    gone.upsert(Topic::Sessions, vec![row]);
    assert!(marked(&tree_with_spot(&gone, &ctx, Some(session(3)))).is_empty());
}

/// A spot hidden in a collapsed group marks the outermost collapsed group it is under.
#[test]
fn a_spot_in_a_collapsed_group_marks_the_group() {
    let (mut data, ctx) = lantern();
    data.brain.as_mut().expect("a brain row").folded = vec!["Private/Kite".to_string()];
    data.touch();
    let lines = tree_with_spot(&data, &ctx, Some(session(3)));
    assert_eq!(marked(&lines), vec!["▌─ ▸ Kite  3 · 2 live".to_string()]);
    let line = line_with(&lines, "Kite");
    assert_eq!(line.item, Some(Item::Group("Private/Kite".to_string())));
    assert_eq!((line.spans[0].tone, line.spans[0].bold), (Tone::Spot, true));

    // Both folded: the top one. Its bar takes column 0 and its `▸` moves into the blank
    // after it, so the name stays where it was.
    data.brain.as_mut().expect("a brain row").folded =
        vec!["Private/Kite".to_string(), "Private".to_string()];
    data.touch();
    let plain = tree(&data, &ctx, 80);
    let lines = tree_with_spot(&data, &ctx, Some(session(3)));
    assert_eq!(marked(&lines), vec!["▌▸Private  8 · 7 live ⠸".to_string()]);
    let was = line_with(&plain, "Private");
    let line = line_with(&lines, "Private");
    assert!(line.text().contains('▸'), "the fold glyph stays");
    assert_eq!(text::width(&line.text()), text::width(&was.text()));
    assert_eq!((line.spans[0].tone, line.spans[0].bold), (Tone::Spot, true));
    assert_eq!(
        (line.spans[1].tone, line.spans[1].bold),
        (was.spans[0].tone, true)
    );
    assert_eq!(
        line_with(&lines, "Private").item,
        Some(Item::Group("Private".to_string()))
    );
}

/// The bar fits any width the tree is built at.
#[test]
fn the_spots_bar_fits_any_width() {
    let (data, ctx) = lantern();
    let ui = ViewUi {
        spot: Some(session(3)),
        ..ViewUi::default()
    };
    for width in [0u16, 1, 2, 5, 10, 33, 200] {
        for line in views::tree::build(&data, &ctx, &ui, width) {
            assert!(
                text::width(&line.text()) <= usize::from(width),
                "{width}: {line:?}"
            );
        }
    }
}
