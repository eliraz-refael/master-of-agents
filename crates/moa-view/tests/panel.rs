//! The panel's state machine on the sessions tree: keys, prompts, confirms, replies and the
//! hover mark, and the geometry it lays out.

use std::path::{Path, PathBuf};

use moa_core::UtcMs;
use moa_core::model::ProjectId;
use moa_core::op::{Done, Op};
use moa_core::panel::View;
use moa_core::publish::{PanelRow, Topic};
use moa_view::ctx::Ctx;
use moa_view::data::Data;
use moa_view::fixture::{lantern, session};
use moa_view::geometry::{Rect, Size, geometry};
use moa_view::keys::Key;
use moa_view::line::{Item, Tone};
use moa_view::panel::{EVENT_SHOWN_MS, Mark, Mouse, Out, Panel, debug_screen};
use serde_json::json;

const SIZE: Size = Size { w: 80, h: 16 };

/// Fix login, Release notes, Hand started and Old spike, by their fixture number.
const FIX_LOGIN: u8 = 1;
const RELEASE_NOTES: u8 = 3;
const HAND_STARTED: u8 = 8;
const OLD_SPIKE: u8 = 9;

/// The screen row of Release notes at 80 × 16: the body starts at row 1, and it is line 8
/// (under moa's row and the counts).
const RELEASE_ROW: u16 = 9;

fn id(n: u8) -> String {
    session(n).to_string()
}

fn group(path: &str) -> Item {
    Item::Group(path.to_string())
}

fn on(n: u8) -> Item {
    Item::Session(session(n))
}

struct T {
    panel: Panel,
    data: Data,
    ctx: Ctx,
}

impl T {
    fn new() -> T {
        let (data, ctx) = lantern();
        let mut panel = Panel::new(View::Tree);
        panel.screen(&data, &ctx, SIZE);
        T { panel, data, ctx }
    }

    /// A tree panel with `item` selected.
    fn on(item: Item) -> T {
        let mut t = T::new();
        assert!(t.panel.select(&item), "{item:?} isn't listed");
        t
    }

    fn key(&mut self, k: Key) -> Vec<Out> {
        self.panel.key(k, &self.data, &self.ctx, SIZE)
    }

    fn keys(&mut self, keys: &[Key]) -> Vec<Out> {
        keys.iter().flat_map(|k| self.key(*k)).collect()
    }

    fn char(&mut self, c: char) -> Vec<Out> {
        self.key(Key::Char(c))
    }

    fn typed(&mut self, text: &str) -> Vec<Out> {
        text.chars().flat_map(|c| self.char(c)).collect()
    }

    /// Clears the prompt's prefill and answers it with `text`.
    fn answer(&mut self, text: &str) -> Vec<Out> {
        let mut out = self.key(Key::Ctrl('u'));
        out.extend(self.typed(text));
        out.extend(self.key(Key::Enter));
        out
    }

    fn mouse(&mut self, m: Mouse) -> moa_view::panel::Handled {
        self.panel.mouse(m, &self.data, &self.ctx, SIZE)
    }

    fn footer(&mut self) -> String {
        self.panel.screen(&self.data, &self.ctx, SIZE).footer.text
    }

    fn marks(&mut self) -> Vec<Mark> {
        let screen = self.panel.screen(&self.data, &self.ctx, SIZE);
        screen.body.into_iter().map(|(_, m)| m).collect()
    }

    fn hint(&mut self) -> &'static str {
        moa_view::keys::hint(View::Tree, false)
    }
}

fn send(op: Op) -> Vec<Out> {
    vec![Out::Send(op)]
}

// ---------- Enter ----------

#[test]
fn enter_on_a_session_focuses_it() {
    let mut t = T::on(on(FIX_LOGIN));
    assert_eq!(
        t.key(Key::Enter),
        send(Op::SessionFocus { q: id(FIX_LOGIN) })
    );
}

#[test]
fn enter_on_a_node_folds_it() {
    let mut t = T::on(group("Private/Lantern"));
    assert_eq!(
        t.key(Key::Enter),
        send(Op::GroupFold {
            path: "Private/Lantern".to_string(),
            collapsed: true
        })
    );
    t.data.brain.as_mut().expect("a brain").folded = vec!["Private/Lantern".to_string()];
    assert_eq!(
        t.key(Key::Enter),
        send(Op::GroupFold {
            path: "Private/Lantern".to_string(),
            collapsed: false
        })
    );
    let mut t = T::on(group("Loose"));
    assert_eq!(
        t.key(Key::Enter),
        send(Op::GroupFold {
            path: "Loose".to_string(),
            collapsed: true
        })
    );
}

// ---------- n and N ----------

#[test]
fn n_asks_folder_title_account_then_opens() {
    let mut t = T::on(group("Private/Lantern"));
    assert!(t.char('n').is_empty());
    assert_eq!(
        t.footer(),
        "new session in Private/Lantern · folder: ~/private/lantern"
    );
    assert!(t.key(Key::Enter).is_empty());
    assert_eq!(t.footer(), "title: ");
    assert!(t.typed("Probe").is_empty());
    assert!(t.key(Key::Enter).is_empty());
    assert_eq!(t.footer(), "account (acct-a / acct-b): acct-a");
    assert_eq!(
        t.key(Key::Enter),
        send(Op::SessionOpen {
            path: PathBuf::from("/h/private/lantern"),
            account: Some("acct-a".to_string()),
            title: Some("Probe".to_string()),
            group: Some("Private/Lantern".to_string()),
            prompt: None,
            bg: false,
        })
    );
    let hint = t.hint();
    assert_eq!(t.footer(), hint, "the prompt is done");
}

#[test]
fn n_stops_at_a_folder_it_cant_use() {
    let mut t = T::on(group("Private/Lantern"));
    t.ctx.is_dir = |p: &Path| p != Path::new("/h/private/nope");

    t.char('n');
    assert!(t.answer("~/private/nope").is_empty());
    assert_eq!(t.footer(), "no folder ~/private/nope");

    t.char('n');
    assert!(t.answer("work/x").is_empty());
    assert_eq!(t.footer(), "a folder starts with ~ or /");

    // The core judges which brain a folder belongs to.
    t.char('n');
    assert!(t.answer("/h/work/x").is_empty());
    assert_eq!(t.footer(), "title: ");
}

#[test]
fn n_on_a_session_prefills_its_own_folder_and_group() {
    let mut t = T::on(on(RELEASE_NOTES));
    t.char('n');
    assert_eq!(
        t.footer(),
        "new session in Private/Kite · folder: ~/private/kite"
    );
    let mut t = T::on(on(OLD_SPIKE));
    t.char('n');
    assert_eq!(t.footer(), "new session in top level · folder: ~/private");
}

#[test]
#[allow(non_snake_case)]
fn N_in_the_tree_asks_the_account_for_a_sessions_project() {
    let mut t = T::on(on(FIX_LOGIN));
    assert!(t.char('N').is_empty());
    assert_eq!(t.footer(), "account (acct-a / acct-b): acct-a");
    assert_eq!(
        t.answer("acct-b"),
        send(Op::SessionOpen {
            path: PathBuf::from("/h/private/lantern"),
            account: Some("acct-b".to_string()),
            title: None,
            group: None,
            prompt: None,
            bg: false,
        })
    );

    let mut t = T::on(group("Private/Lantern"));
    assert!(t.char('N').is_empty());
    let hint = t.hint();
    assert_eq!(t.footer(), hint, "no prompt on a group");

    // A session with no project says so.
    let mut t = T::on(on(OLD_SPIKE));
    assert!(t.char('N').is_empty());
    assert_eq!(t.footer(), "this row has no project");
}

#[test]
fn n_on_a_group_prefills_from_its_subgroups() {
    let mut t = T::on(group("Private"));
    t.char('n');
    assert_eq!(
        t.footer(),
        "new session in Private · folder: ~/private/lantern"
    );
}

#[test]
fn an_empty_account_answer_cancels() {
    let mut t = T::on(group("Private/Lantern"));
    let mut out = t.char('n');
    out.extend(t.keys(&[Key::Enter, Key::Enter]));
    out.extend(t.answer(""));
    assert!(out.is_empty(), "{out:?}");
    assert_eq!(t.footer(), "cancelled");
}

// ---------- w: a new worktree session ----------

/// The new-worktree popup, asked for `project`.
fn worktree_popup(project: Option<u8>) -> Vec<Out> {
    vec![Out::Popup {
        view: View::Worktree,
        project: project.map(|id| ProjectId(i64::from(id))),
    }]
}

/// `w` on a session's row asks for the popup for the session's project: in the tree, and in
/// the projects view on a session under its project. Nothing is asked in the footer.
#[test]
fn w_on_a_session_row_asks_for_its_projects_popup() {
    let mut t = T::on(on(FIX_LOGIN));
    assert_eq!(t.char('w'), worktree_popup(Some(1)));
    let hint = t.hint();
    assert_eq!(t.footer(), hint);

    let (data, ctx) = lantern();
    let mut panel = Panel::new(View::Projects);
    panel.screen(&data, &ctx, SIZE);
    assert!(panel.select(&Item::Project(ProjectId(1))));
    assert!(panel.key(Key::Enter, &data, &ctx, SIZE).is_empty());
    // Expanded, the project lists its sessions once drawn again.
    panel.screen(&data, &ctx, SIZE);
    assert!(panel.select(&on(FIX_LOGIN)));
    assert_eq!(
        panel.key(Key::Char('w'), &data, &ctx, SIZE),
        worktree_popup(Some(1))
    );
}

/// `w` on any other row asks for the popup with no project, as does `w` on a session with
/// none: a group, moa's row, a session outside every project.
#[test]
fn w_elsewhere_asks_with_no_project() {
    for item in [
        group("Private/Lantern"),
        group("Loose"),
        Item::Moa,
        on(OLD_SPIKE),
    ] {
        let mut t = T::on(item.clone());
        assert_eq!(t.char('w'), worktree_popup(None), "{item:?}");
    }
}

// ---------- the other tree keys ----------

#[test]
#[allow(non_snake_case)]
fn plus_m_r_D_a_send_their_ops() {
    let mut t = T::on(group("Private/Lantern"));
    t.char('+');
    assert_eq!(t.footer(), "new group: Private/Lantern/");
    t.typed("Sub");
    assert_eq!(
        t.key(Key::Enter),
        send(Op::GroupAdd {
            path: "Private/Lantern/Sub".to_string()
        })
    );

    let mut t = T::on(on(OLD_SPIKE));
    t.char('+');
    assert_eq!(t.footer(), "new group: ", "empty at the top level");
    assert_eq!(
        t.answer("Kite/"),
        send(Op::GroupAdd {
            path: "Kite".to_string()
        })
    );

    let mut t = T::on(on(FIX_LOGIN));
    t.char('m');
    assert_eq!(t.footer(), "move Fix login to group: Private/Lantern");
    assert_eq!(
        t.answer("Work"),
        send(Op::SessionSet {
            q: id(FIX_LOGIN),
            title: None,
            group: Some("Work".to_string()),
        })
    );

    t.char('r');
    assert_eq!(t.footer(), "rename session: Fix login");
    assert_eq!(
        t.answer("Login fix"),
        send(Op::SessionSet {
            q: id(FIX_LOGIN),
            title: Some("Login fix".to_string()),
            group: None,
        })
    );

    let mut t = T::on(group("Private/Lantern"));
    t.char('r');
    assert_eq!(t.footer(), "rename group: Lantern");
    assert_eq!(
        t.answer("Beacon"),
        send(Op::GroupRename {
            old: "Private/Lantern".to_string(),
            new: "Private/Beacon".to_string(),
        })
    );
    // The same name is no rename.
    t.char('r');
    assert!(t.key(Key::Enter).is_empty());
    assert_eq!(t.footer(), "cancelled");

    let mut t = T::on(group("Private/Ideas"));
    assert_eq!(
        t.char('D'),
        send(Op::GroupRm {
            path: "Private/Ideas".to_string()
        })
    );

    let mut t = T::on(on(FIX_LOGIN));
    assert_eq!(
        t.char('a'),
        send(Op::SessionArchive {
            qs: vec![id(FIX_LOGIN)]
        })
    );
    // D on a session and a/m/x on a group do nothing.
    assert!(t.char('D').is_empty());
    let mut t = T::on(group("Private/Lantern"));
    assert!(t.char('a').is_empty());
    assert!(t.char('m').is_empty());
    assert!(t.char('x').is_empty());
    let hint = t.hint();
    assert_eq!(t.footer(), hint);
}

#[test]
fn x_closes_the_session_it_named_even_after_the_list_moved() {
    let mut t = T::on(on(FIX_LOGIN));
    assert!(t.char('x').is_empty());
    assert_eq!(t.footer(), "close Fix login? y/N");

    // A newer session lands above it: every line below moves down one.
    let mut row = serde_json::to_value(&t.data.sessions[&session(FIX_LOGIN)]).expect("a row");
    let newer = "5e5500ff-0000-4000-8000-0000000000ff";
    row["key"] = serde_json::json!(newer);
    row["id"] = serde_json::json!(newer);
    row["title"] = serde_json::json!("Newer");
    row["last_seen_at"] = serde_json::json!(t.ctx.now.0);
    t.data.upsert(Topic::Sessions, vec![row]);
    assert_eq!(t.footer(), "close Fix login? y/N");

    assert_eq!(t.char('y'), send(Op::SessionClose { q: id(FIX_LOGIN) }));

    // Any other key answers no.
    for k in [Key::Char('n'), Key::Enter, Key::Esc, Key::Char('Y')] {
        let mut t = T::on(on(FIX_LOGIN));
        t.char('x');
        assert!(t.key(k).is_empty(), "{k:?}");
        let hint = t.hint();
        assert_eq!(t.footer(), hint);
    }
}

#[test]
#[allow(non_snake_case)]
fn R_restarts_only_an_adopted_session() {
    let mut t = T::on(on(HAND_STARTED));
    assert!(t.footer().ends_with(" · R restart under moa"));
    assert!(t.char('R').is_empty());
    assert_eq!(t.footer(), "restart Hand started under moa? y/N");
    assert_eq!(
        t.char('y'),
        send(Op::SessionRestart {
            q: id(HAND_STARTED)
        })
    );

    let mut t = T::on(on(FIX_LOGIN));
    assert!(t.char('R').is_empty());
    let footer = t.footer();
    assert!(!footer.contains('R'), "{footer:?}");
}

#[test]
fn esc_in_a_prompt_says_cancelled() {
    let mut t = T::on(group("Private/Lantern"));
    t.char('n');
    assert!(t.key(Key::Esc).is_empty());
    assert_eq!(t.footer(), "cancelled");
    // Keys move again.
    t.char('j');
    assert_eq!(t.panel.selected(), Some(&on(FIX_LOGIN)));
}

#[test]
fn a_reply_shows_its_last_line_and_the_next_key_clears_it() {
    let mut t = T::new();
    t.panel.replied(
        0,
        Ok(Done {
            text: "opening\nopened Probe in a new tab\n\n".to_string(),
            data: serde_json::Value::Null,
        }),
    );
    assert_eq!(t.footer(), "opened Probe in a new tab");
    t.char('j');
    let hint = t.hint();
    assert_eq!(t.footer(), hint);

    t.panel
        .replied(0, Err("no session matches\u{1b}[2J".to_string()));
    assert_eq!(t.footer(), "no session matches [2J");

    t.panel.replied(
        0,
        Ok(Done {
            text: String::new(),
            data: serde_json::Value::Null,
        }),
    );
    assert_eq!(t.footer(), hint, "an empty text shows nothing");

    t.panel.note("moa went away; reconnecting");
    assert_eq!(t.footer(), "moa went away; reconnecting");
}

#[test]
fn an_event_shows_dim_and_goes_at_its_deadline() {
    // No data: no line of the tree has a deadline of its own.
    let mut t = T::new();
    t.data = Data::default();
    let hint = t.hint();
    let screen = t.panel.screen(&t.data, &t.ctx, SIZE);
    assert_eq!(screen.wake_at, None);

    let at = t.ctx.now;
    t.panel.event("archived Fix login", at);
    let ends = UtcMs(at.0 + EVENT_SHOWN_MS);
    let screen = t.panel.screen(&t.data, &t.ctx, SIZE);
    assert_eq!(screen.footer.text, "archived Fix login");
    assert_eq!(screen.footer.tone, Tone::Dim);
    assert_eq!(screen.wake_at, Some(ends));

    t.ctx.now = UtcMs(ends.0 - 1);
    assert_eq!(t.footer(), "archived Fix login");
    t.ctx.now = ends;
    let screen = t.panel.screen(&t.data, &t.ctx, SIZE);
    assert_eq!(screen.footer.text, hint);
    assert_eq!(screen.wake_at, None);

    // A newer event takes the footer, with its own deadline; a key clears it.
    t.panel.event("renamed Kite", t.ctx.now);
    assert_eq!(t.footer(), "renamed Kite");
    t.char('j');
    assert_eq!(t.footer(), hint);
}

#[test]
fn an_error_stays_until_a_key() {
    let mut t = T::new();
    t.data = Data::default();
    let hint = t.hint();
    t.panel.replied(0, Err("no group Kite".to_string()));
    // Another panel's event doesn't hide it.
    t.panel.event("archived Fix login", t.ctx.now);
    let screen = t.panel.screen(&t.data, &t.ctx, SIZE);
    assert_eq!(screen.footer.text, "no group Kite");
    assert_eq!(screen.footer.tone, Tone::Warn);
    assert_eq!(screen.wake_at, None, "an error has no deadline");
    t.ctx.now = UtcMs(t.ctx.now.0 + 3_600_000);
    assert_eq!(t.footer(), "no group Kite");
    t.char('j');
    assert_eq!(t.footer(), hint);

    // The panel's own lines (an error event, the connection's) stay too.
    t.panel.note("sessions stopped and was restarted");
    t.ctx.now = UtcMs(t.ctx.now.0 + 3_600_000);
    let screen = t.panel.screen(&t.data, &t.ctx, SIZE);
    assert_eq!(screen.footer.text, "sessions stopped and was restarted");
    assert_eq!(screen.footer.tone, Tone::Warn);
}

#[test]
#[allow(non_snake_case)]
fn r_and_D_on_a_node_that_isnt_a_group_say_so() {
    let mut t = T::new();
    // Release notes (project Kite) loses its group: it sits under the project's node. Old
    // spike loses its project too: it sits under `Loose`.
    reshape(&mut t, RELEASE_NOTES, |row| {
        row["group_path"] = serde_json::Value::Null;
    });
    reshape(&mut t, OLD_SPIKE, |row| {
        row["group_path"] = serde_json::Value::Null;
        row["project"] = serde_json::Value::Null;
        row["project_id"] = serde_json::Value::Null;
    });
    t.panel.screen(&t.data, &t.ctx, SIZE);
    for node in ["Kite", "Loose"] {
        assert!(t.panel.select(&group(node)), "{node} isn't listed");
        assert!(t.char('r').is_empty());
        assert_eq!(t.footer(), format!("{node} isn't a group"));
        assert!(!t.panel.typing(), "no prompt opens");
        assert!(t.char('D').is_empty());
        assert_eq!(t.footer(), format!("{node} isn't a group"));
    }
}

#[test]
fn the_footer_says_how_many_rows_it_couldnt_read() {
    let mut t = T::new();
    t.data
        .upsert(Topic::Sessions, vec![serde_json::json!({"key": "nope"})]);
    assert_eq!(t.footer(), "1 rows from moa couldn't be shown");
}

#[test]
fn a_long_prompt_keeps_its_end_and_a_cell_for_the_cursor() {
    let mut t = T::on(group("Private/Lantern"));
    t.char('n');
    t.typed(&"x".repeat(100));
    let footer = t.footer();
    assert_eq!(
        moa_view::text::width(&footer),
        76,
        "77 cells, one for the cursor"
    );
    assert!(footer.ends_with("xxx"));
}

#[test]
fn here_is_the_selected_rows_folder() {
    let t = T::on(on(FIX_LOGIN));
    assert_eq!(
        t.panel.here(&t.data),
        Some("/h/private/lantern".to_string())
    );
    let t = T::on(group("Private/Lantern"));
    assert_eq!(t.panel.here(&t.data), None);
}

/// L14: a panel you started quits on Ctrl-c; `q` doesn't quit the tree.
#[test]
fn ctrl_c_quits_a_panel_you_started() {
    let mut t = T::new();
    assert!(!t.panel.managed());
    assert!(t.char('q').is_empty());
    assert_eq!(t.key(Key::Ctrl('c')), vec![Out::Quit]);
    assert_eq!(t.panel.interrupt(), Some(Out::Quit));
}

/// L14: Ctrl-c cancels an open prompt or y/N first, in a panel moa manages or not; the next
/// one quits only a panel you started.
#[test]
fn ctrl_c_cancels_a_prompt_first() {
    for managed in [false, true] {
        let mut t = T::on(on(FIX_LOGIN));
        t.panel.follow(&panels_row("c7", View::Tree, managed), "c7");
        t.char('n');
        assert!(t.panel.typing(), "a prompt is open");
        assert!(t.key(Key::Ctrl('c')).is_empty(), "managed {managed}");
        assert!(!t.panel.typing());
        assert_eq!(t.footer(), "cancelled");

        t.char('x');
        assert!(t.panel.typing(), "a y/N is open");
        assert_eq!(t.panel.interrupt(), None, "managed {managed}");
        assert!(!t.panel.typing());
        assert_eq!(t.footer(), "cancelled");

        let quits = (!managed).then_some(Out::Quit);
        assert_eq!(t.panel.interrupt(), quits, "managed {managed}");
    }
}

/// L14: with nothing open, Ctrl-c leaves a panel moa manages where it is and says why: a
/// managed panel that quit would leave a dead spot in the layout.
#[test]
fn ctrl_c_on_a_bare_managed_panel_stays_and_says_so() {
    let mut t = T::new();
    t.panel.follow(&panels_row("c7", View::Tree, true), "c7");
    assert!(t.panel.managed());
    assert!(t.key(Key::Ctrl('c')).is_empty());
    assert_eq!(
        t.footer(),
        "this panel is part of moa's layout; Ctrl-a r repairs the layout"
    );
    assert_eq!(t.panel.interrupt(), None);
    // The line goes with the next key, as any message does.
    t.char('j');
    assert_eq!(t.footer(), t.hint());
}

#[test]
fn a_paste_lands_in_the_prompt() {
    let mut t = T::on(group("Private/Lantern"));
    t.panel.paste("ignored: no prompt");
    t.char('+');
    t.key(Key::Ctrl('u'));
    t.panel.paste("Work/\nKite");
    assert_eq!(t.footer(), "new group: Work/ Kite");
}

// ---------- hover (V11) ----------

#[test]
fn tree_hovered() {
    let mut t = T::new();
    t.mouse(Mouse::Move {
        x: 10,
        y: RELEASE_ROW,
    });
    let screen = t.panel.screen(&t.data, &t.ctx, SIZE);
    insta::assert_snapshot!("tree_hovered", debug_screen(&screen));
}

#[test]
fn motion_along_one_row_doesnt_redraw() {
    let mut t = T::new();
    let moved = |t: &mut T, x, y| t.mouse(Mouse::Move { x, y }).redraw;
    assert!(moved(&mut t, 10, RELEASE_ROW));
    assert!(!moved(&mut t, 40, RELEASE_ROW), "the same row");
    assert!(moved(&mut t, 40, RELEASE_ROW + 1), "the next row");
    // The heading on the body's second row (under moa's) hovers nothing.
    assert!(moved(&mut t, 40, 2), "off a row");
    assert!(!moved(&mut t, 50, 2), "still no row");
    // Outside the body: nothing either.
    assert!(!moved(&mut t, 0, 0));
    assert!(!moved(&mut t, 40, 14), "the footer");
}

#[test]
fn outside_the_console_a_drag_is_a_move_and_a_release_does_nothing() {
    let mut t = T::new();
    let before = t.panel.selected().cloned();
    let handled = t.mouse(Mouse::Drag {
        x: 10,
        y: RELEASE_ROW,
    });
    assert!(handled.redraw && handled.out.is_empty());
    assert!(t.marks().contains(&Mark::Hovered));
    let handled = t.mouse(Mouse::Release {
        x: 10,
        y: RELEASE_ROW,
    });
    assert!(!handled.redraw && handled.out.is_empty());
    assert_eq!(t.panel.selected().cloned(), before);
}

#[test]
fn a_click_acts_on_the_row_under_the_pointer() {
    let mut t = T::new();
    t.mouse(Mouse::Move {
        x: 10,
        y: RELEASE_ROW,
    });
    let handled = t.mouse(Mouse::Click {
        x: 10,
        y: RELEASE_ROW,
    });
    assert_eq!(
        handled.out,
        send(Op::SessionFocus {
            q: id(RELEASE_NOTES)
        })
    );
    assert!(handled.redraw);
    assert_eq!(t.panel.selected(), Some(&on(RELEASE_NOTES)));

    // A click on the heading or the footer does nothing.
    let handled = t.mouse(Mouse::Click { x: 10, y: 2 });
    assert!(handled.out.is_empty());
    let handled = t.mouse(Mouse::Click { x: 10, y: 14 });
    assert!(handled.out.is_empty());
    assert_eq!(t.panel.selected(), Some(&on(RELEASE_NOTES)));
}

#[test]
fn a_key_clears_the_hover_mark() {
    let mut t = T::new();
    t.mouse(Mouse::Move {
        x: 10,
        y: RELEASE_ROW,
    });
    assert!(t.marks().contains(&Mark::Hovered));
    t.char('j');
    assert!(!t.marks().contains(&Mark::Hovered));
}

#[test]
fn focus_out_clears_the_hover_mark() {
    let mut t = T::new();
    t.mouse(Mouse::Move {
        x: 10,
        y: RELEASE_ROW,
    });
    assert!(t.panel.blur(&t.data));
    assert!(!t.marks().contains(&Mark::Hovered));
    assert!(!t.panel.blur(&t.data));
}

#[test]
fn a_hovered_item_that_leaves_the_list_clears_the_mark() {
    let mut t = T::new();
    t.mouse(Mouse::Move {
        x: 10,
        y: RELEASE_ROW,
    });
    t.data.delete(Topic::Sessions, &[id(RELEASE_NOTES)]);
    assert!(!t.marks().contains(&Mark::Hovered));
}

#[test]
fn the_selection_wins_over_hover() {
    let mut t = T::new();
    // moa's row, the first item, is selected; it is on row 1.
    assert_eq!(t.panel.selected(), Some(&Item::Moa));
    t.mouse(Mouse::Move { x: 10, y: 1 });
    let marks = t.marks();
    assert_eq!(marks[0], Mark::Selected);
    assert!(!marks.contains(&Mark::Hovered));
}

#[test]
fn the_wheel_hovers_what_comes_under_the_pointer() {
    let mut t = T::new();
    t.mouse(Mouse::Move {
        x: 10,
        y: RELEASE_ROW,
    });
    assert!(t.mouse(Mouse::WheelDown).redraw);
    let screen = t.panel.screen(&t.data, &t.ctx, SIZE);
    let hovered: Vec<String> = screen
        .body
        .iter()
        .filter(|(_, m)| *m == Mark::Hovered)
        .map(|(l, _)| l.text())
        .collect();
    assert_eq!(hovered.len(), 1);
    assert!(hovered[0].contains("Harbor"), "{hovered:?}");
}

// ---------- geometry ----------

#[test]
fn a_framed_view_keeps_the_spikes_padding() {
    let g = geometry(View::Tree, true, SIZE);
    assert!(g.framed);
    assert_eq!(g.tabs, None);
    assert_eq!(g.strip, None);
    assert_eq!(
        g.body,
        Rect {
            x: 2,
            y: 1,
            w: 77,
            h: 12
        }
    );
    assert_eq!(
        g.footer,
        Rect {
            x: 2,
            y: 14,
            w: 77,
            h: 1
        }
    );
}

#[test]
fn the_picture_has_tabs_a_strip_and_a_footer() {
    let g = geometry(View::Picture, false, Size { w: 80, h: 24 });
    assert!(!g.framed);
    assert_eq!(
        g.tabs,
        Some(Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 1
        })
    );
    assert_eq!(
        g.body,
        Rect {
            x: 0,
            y: 1,
            w: 80,
            h: 14
        }
    );
    assert_eq!(
        g.strip,
        Some(Rect {
            x: 0,
            y: 16,
            w: 80,
            h: 7
        })
    );
    assert_eq!(
        g.footer,
        Rect {
            x: 0,
            y: 23,
            w: 80,
            h: 1
        }
    );
}

/// The console's head line, feed, input line and bar, however many rows the bar asks for:
/// one under the other, without overlap, filling what the feed had, the feed keeping a row
/// while it has one; the bar has the rows asked for while the feed has more to give.
fn console_parts_tile(g: moa_view::geometry::Geometry, view: View) {
    if view != View::Console {
        assert_eq!(g.with_bar_rows(3), g, "{view:?} has no bar");
        assert_eq!(g.with_palette_rows(3), g, "{view:?} has no palette");
        return;
    }
    let total = |g: &moa_view::geometry::Geometry| {
        [g.head, Some(g.body), g.input, g.bar]
            .iter()
            .map(|r| r.unwrap_or_default().h)
            .sum::<u16>()
    };
    for rows in 0..=4 {
        let grown = g.with_bar_rows(rows);
        assert_eq!(total(&grown), total(&g), "{rows} rows: {grown:?}");
        let bar = grown.bar.unwrap_or_default();
        let input = grown.input.unwrap_or_default();
        if bar.h > 0 {
            assert_eq!(bar.y, input.y + input.h, "{rows}: {grown:?}");
            if grown.body.h > 0 {
                assert_eq!(input.y, grown.body.y + grown.body.h, "{rows}: {grown:?}");
            }
            let want = rows
                .max(1)
                .min(g.bar.unwrap().h + g.body.h.saturating_sub(1));
            assert_eq!(bar.h, want, "{rows}: {grown:?}");
        }
        assert!(grown.body.h > 0 || g.body.h == 0, "{rows}: {grown:?}");
    }
    // The palette (F16) takes its rows from the feed, directly above the input line.
    let all = |g: &moa_view::geometry::Geometry| total(g) + g.palette.unwrap_or_default().h;
    for rows in 0..=10 {
        let open = g.with_bar_rows(2).with_palette_rows(rows);
        assert_eq!(
            all(&open),
            all(&g.with_bar_rows(2)),
            "{rows} rows: {open:?}"
        );
        assert!(open.body.h > 0 || g.body.h == 0, "{rows}: {open:?}");
        let p = open.palette.unwrap_or_default();
        assert!(p.h <= rows);
        if p.h > 0 {
            assert_eq!(p.y + p.h, open.input.unwrap().y, "{rows}: {open:?}");
            assert_eq!(open.body.y + open.body.h, p.y, "{rows}: {open:?}");
        }
    }
}

#[test]
fn any_size_lays_out_inside_itself() {
    let inside = |r: Rect, size: Size| {
        r == Rect::default()
            || (r.w > 0
                && r.h > 0
                && u32::from(r.x) + u32::from(r.w) <= u32::from(size.w)
                && u32::from(r.y) + u32::from(r.h) <= u32::from(size.h))
    };
    for view in [View::Tree, View::Picture, View::EmptySlot, View::Console] {
        for w in 0..12 {
            for h in 0..14 {
                let size = Size { w, h };
                let g = geometry(view, view.framed(), size);
                console_parts_tile(g, view);
                for r in [
                    Some(g.body),
                    Some(g.footer),
                    g.tabs,
                    g.strip,
                    g.head,
                    g.input,
                    g.bar,
                    g.palette,
                ]
                .into_iter()
                .flatten()
                {
                    assert!(inside(r, size), "{view:?} {size:?}: {r:?}");
                }
            }
        }
    }
    let (data, ctx) = lantern();
    let mut panel = Panel::new(View::Tree);
    for w in 0..12 {
        for h in 0..8 {
            let size = Size { w, h };
            panel.screen(&data, &ctx, size);
            panel.key(Key::Char('j'), &data, &ctx, size);
            panel.mouse(Mouse::Click { x: 3, y: 2 }, &data, &ctx, size);
            panel.mouse(Mouse::WheelDown, &data, &ctx, size);
        }
    }
}

// ---------- fix round 1 ----------

/// Session `n`'s row, changed by `f`, upserted.
fn reshape(t: &mut T, n: u8, f: impl FnOnce(&mut serde_json::Value)) {
    let mut row = serde_json::to_value(&t.data.sessions[&session(n)]).expect("a row");
    row["key"] = serde_json::json!(session(n).to_string());
    f(&mut row);
    t.data.upsert(Topic::Sessions, vec![row]);
}

#[test]
fn n_on_a_project_node_opens_at_the_top_level() {
    let mut t = T::new();
    // Release notes (project Kite) loses its group: it sits under the project's node.
    reshape(&mut t, RELEASE_NOTES, |row| {
        row["group_path"] = serde_json::Value::Null;
    });
    t.panel.screen(&t.data, &t.ctx, SIZE);
    assert!(t.panel.select(&group("Kite")));
    t.char('n');
    assert_eq!(
        t.footer(),
        "new session in top level · folder: ~/private/kite"
    );
    let out = t.keys(&[Key::Enter, Key::Enter, Key::Enter]);
    assert_eq!(
        out,
        send(Op::SessionOpen {
            path: PathBuf::from("/h/private/kite"),
            account: Some("acct-a".to_string()),
            title: None,
            group: None,
            prompt: None,
            bg: false,
        })
    );
    // `+` there starts from the top level too.
    t.char('+');
    assert_eq!(t.footer(), "new group: ");
}

#[test]
fn n_falls_back_to_the_brains_folder_when_the_session_has_none() {
    let mut t = T::new();
    reshape(&mut t, FIX_LOGIN, |row| {
        row["cwd"] = serde_json::Value::Null
    });
    t.panel.screen(&t.data, &t.ctx, SIZE);
    assert!(t.panel.select(&on(FIX_LOGIN)));
    t.char('n');
    assert_eq!(
        t.footer(),
        "new session in Private/Lantern · folder: ~/private"
    );
    // The same for the newest session under a group.
    t.key(Key::Esc);
    assert!(t.panel.select(&group("Private/Lantern")));
    t.char('n');
    assert_eq!(
        t.footer(),
        "new session in Private/Lantern · folder: ~/private"
    );
}

// ---------- review fixes ----------

#[test]
fn an_archived_sessions_old_group_doesnt_make_a_project_node_a_group() {
    let mut t = T::new();
    // Release notes (project Kite) sits under the project's node; an archived session still
    // names a group `Kite` whose row was removed.
    reshape(&mut t, RELEASE_NOTES, |row| {
        row["group_path"] = serde_json::Value::Null;
    });
    reshape(&mut t, OLD_SPIKE, |row| {
        row["group_path"] = serde_json::json!("Kite");
        row["display_state"] = serde_json::json!("archived");
    });
    assert_eq!(
        t.data.sessions[&session(OLD_SPIKE)].display_state,
        moa_core::live::DisplayState::Archived
    );
    t.panel.screen(&t.data, &t.ctx, SIZE);
    assert!(t.panel.select(&group("Kite")));
    t.char('n');
    let footer = t.footer();
    assert!(footer.starts_with("new session in top level"), "{footer}");
}

#[test]
fn renaming_a_group_to_its_own_name_with_a_slash_is_no_rename() {
    let mut t = T::on(group("Private/Lantern"));
    t.char('r');
    assert!(t.answer("Lantern/").is_empty());
    assert_eq!(t.footer(), "cancelled");
    t.char('r');
    assert_eq!(
        t.answer("Beacon/"),
        send(Op::GroupRename {
            old: "Private/Lantern".to_string(),
            new: "Private/Beacon".to_string(),
        })
    );
}

/// `data` with one `panels` row, `key`'s.
fn panels_row(key: &str, view: View, managed: bool) -> Data {
    let mut data = Data::default();
    data.panels.insert(
        key.to_string(),
        PanelRow {
            pane: Some("%3".into()),
            view,
            managed,
            sheet: None,
            spot: None,
        },
    );
    data
}

/// L8: a panel shows what its own row says, and whether moa manages it.
#[test]
fn a_panel_follows_its_row() {
    let mut p = Panel::new(View::Tree);
    assert!(!p.managed());
    // Another panel's row changes nothing.
    assert!(!p.follow(&panels_row("c8", View::Plan, true), "c7"));
    assert_eq!(p.view(), View::Tree);
    assert!(!p.managed());

    let data = panels_row("c7", View::Plan, true);
    assert!(p.follow(&data, "c7"));
    assert_eq!(p.view(), View::Plan);
    assert!(p.managed());
    // The same row again changes nothing.
    assert!(!p.follow(&data, "c7"));
    assert!(p.managed());

    // moa lets go of it: the view stays, and the panel is its own.
    assert!(!p.follow(&panels_row("c7", View::Plan, false), "c7"));
    assert_eq!(p.view(), View::Plan);
    assert!(!p.managed());
}

#[test]
fn unframed_views_share_the_empty_slots_layout() {
    let size = Size { w: 80, h: 24 };
    let picker = geometry(View::Picker, false, size);
    let slot = geometry(View::EmptySlot, false, size);
    assert!(!picker.framed);
    assert_eq!(picker.footer, slot.footer);
    // The picker's head is the first two lines of the slot's body; its list, the rest.
    let head = picker.head.expect("the picker has a head");
    assert_eq!((head.x, head.y, head.w, head.h), (2, 1, 78, 2));
    assert_eq!(picker.body.y, slot.body.y + 2);
    assert_eq!(picker.body.h, slot.body.h - 2);
    assert_eq!(slot.head, None);
}

/// S8, S11: a popup draws no frame of its own, since tmux frames the popup; it stays a
/// popup when its view changes.
#[test]
fn a_popup_draws_no_frame() {
    let (data, ctx) = lantern();
    let mut p = Panel::new(View::Picker);
    assert!(p.screen(&data, &ctx, SIZE).geometry.framed);
    p.set_popup(true);
    let screen = p.screen(&data, &ctx, SIZE);
    assert_eq!(screen.geometry, geometry(View::Picker, false, SIZE));
    p.set_view(View::Help);
    assert!(!p.screen(&data, &ctx, SIZE).geometry.framed);
}

#[test]
fn framed_follows_the_view() {
    for view in [View::Picker, View::Help, View::Setup] {
        assert!(view.framed(), "{view:?}");
    }
    for view in [View::EmptySlot, View::Picture] {
        assert!(!view.framed(), "{view:?}");
    }
}

#[test]
fn the_managed_line_fits_a_narrow_panel() {
    for (w, want) in [
        (40, "moa's layout · Ctrl-a r repairs"),
        (
            80,
            "this panel is part of moa's layout; Ctrl-a r repairs the layout",
        ),
    ] {
        let size = Size { w, h: 16 };
        let (data, ctx) = lantern();
        let mut panel = Panel::new(View::Tree);
        panel.follow(&panels_row("c7", View::Tree, true), "c7");
        panel.screen(&data, &ctx, size);
        panel.key(Key::Ctrl('c'), &data, &ctx, size);
        assert_eq!(panel.screen(&data, &ctx, size).footer.text, want, "{w}");
    }
}

#[test]
fn a_long_footer_message_ends_in_an_ellipsis() {
    let size = Size { w: 30, h: 16 };
    let (data, ctx) = lantern();
    let mut panel = Panel::new(View::Tree);
    panel.screen(&data, &ctx, size);
    panel.note(&"漢".repeat(50));
    let footer = panel.screen(&data, &ctx, size).footer.text;
    let room = usize::from(size.w) - 3;
    assert!(moa_view::text::width(&footer) <= room, "{footer}");
    assert!(footer.ends_with('…'), "{footer}");
    assert_eq!(footer, format!("{}…", "漢".repeat((room - 1) / 2)));
}

#[test]
fn a_footer_message_that_straddles_the_edge_stops_a_cell_short() {
    let size = Size { w: 31, h: 16 };
    let (data, ctx) = lantern();
    let mut panel = Panel::new(View::Tree);
    panel.screen(&data, &ctx, size);
    panel.note(&"漢".repeat(50));
    let footer = panel.screen(&data, &ctx, size).footer.text;
    assert_eq!(footer, format!("{}…", "漢".repeat(13)));
    assert_eq!(moa_view::text::width(&footer), 27, "one cell short of 28");
}

#[test]
fn a_long_question_keeps_its_y_n() {
    let size = Size { w: 30, h: 16 };
    let (mut data, ctx) = lantern();
    let id = data.sessions.keys().next().copied().unwrap();
    let row = data.sessions.get_mut(&id).unwrap();
    row.session.title = Some("a very long session name indeed".to_string());
    let mut panel = Panel::new(View::Tree);
    panel.screen(&data, &ctx, size);
    assert!(panel.select(&Item::Session(id)));
    panel.key(Key::Char('x'), &data, &ctx, size);
    let footer = panel.screen(&data, &ctx, size).footer.text;
    assert!(footer.ends_with("…? y/N"), "{footer}");
    assert!(footer.starts_with("close "), "{footer}");
    assert!(moa_view::text::width(&footer) <= 27, "{footer}");
}

#[test]
fn a_question_in_a_footer_no_wider_than_its_y_n_is_cut_whole() {
    for w in [3u16, 5] {
        let size = Size { w: w + 3, h: 16 };
        let (data, ctx) = lantern();
        let id = *data.sessions.keys().next().unwrap();
        let mut panel = Panel::new(View::Tree);
        panel.screen(&data, &ctx, size);
        assert!(panel.select(&Item::Session(id)));
        panel.key(Key::Char('x'), &data, &ctx, size);
        let footer = panel.screen(&data, &ctx, size).footer.text;
        assert!(footer.ends_with('…'), "{w}: {footer}");
        assert_eq!(moa_view::text::width(&footer), usize::from(w), "{w}");
    }
}

#[test]
fn the_unreadable_rows_message_fits_a_narrow_panel() {
    let size = Size { w: 23, h: 16 };
    let (mut data, ctx) = lantern();
    data.upsert(Topic::Sessions, vec![serde_json::json!({"key": "nope"})]);
    let mut panel = Panel::new(View::Tree);
    let footer = panel.screen(&data, &ctx, size).footer.text;
    assert!(footer.ends_with('…'), "{footer}");
    assert!(moa_view::text::width(&footer) <= 20, "{footer}");
}

#[test]
fn ctrl_a_dollar_from_a_terminal_row_uses_its_folder() {
    let mut t = T::new();
    t.data.upsert(
        Topic::Terms,
        vec![json!({"key": "%5", "name": "kite", "folder": "/h/private/kite", "command": "node"})],
    );
    t.panel = Panel::new(View::Picker);
    t.panel.screen(&t.data, &t.ctx, SIZE);
    let pane = Item::Term {
        pane: "%5".to_string(),
    };
    assert!(t.panel.select(&pane), "the terminal isn't listed");
    assert_eq!(t.panel.here(&t.data), Some("/h/private/kite".to_string()));
}

/// A click on a console button presses it, as `Op::ConsoleCommand`; a click beside it does
/// nothing.
#[test]
fn a_click_on_a_button_presses_it() {
    use moa_core::publish::FeedRow;
    let (mut data, ctx) = lantern();
    let row = FeedRow {
        id: 1,
        thread: "t".into(),
        at: 1_000,
        kind: "moa".into(),
        message_id: None,
        automatic: false,
        body: json!({"text": "go `/brief` now"}),
        state: None,
    };
    data.feed = [(1, row)].into_iter().collect();
    data.touch();
    let mut panel = Panel::new(View::Console);
    let screen = panel.screen(&data, &ctx, SIZE);
    // Find the button's cells on screen.
    let (row, text) = screen
        .body
        .iter()
        .enumerate()
        .map(|(i, (l, _))| (i, l.text()))
        .find(|(_, t)| t.contains("[/brief]"))
        .expect("the button is drawn");
    let col = text[..text.find('[').expect("[")].chars().count();
    let (x0, y) = (
        screen.geometry.body.x + u16::try_from(col).unwrap(),
        screen.geometry.body.y + u16::try_from(row).unwrap(),
    );
    for dx in [0, 3, 7] {
        let handled = panel.mouse(Mouse::Click { x: x0 + dx, y }, &data, &ctx, SIZE);
        assert_eq!(
            handled.out,
            send(Op::ConsoleCommand {
                line: "/brief".into()
            }),
            "dx {dx}"
        );
    }
    for x in [x0 - 1, x0 + 8, x0 + 30] {
        let handled = panel.mouse(Mouse::Click { x, y }, &data, &ctx, SIZE);
        assert!(handled.out.is_empty(), "x {x}");
    }
}

// ---------- The spot ----------

/// Puts a `panels` row for `key` (its tab `pane`) saying `spot` is in its window's agent
/// spot into the tree's data.
fn spot_row(t: &mut T, key: &str, pane: &str, spot: Option<u8>) {
    t.data.panels.insert(
        key.to_string(),
        PanelRow {
            pane: Some(pane.into()),
            view: View::Tree,
            managed: true,
            sheet: None,
            spot: spot.map(session),
        },
    );
    t.data.touch();
}

/// The tree panel `c7` (in tab `%3`) with `item` selected, its row saying `spot` is in its
/// window's agent spot.
fn spotted(item: Item, spot: Option<u8>) -> T {
    let mut t = T::on(item);
    spot_row(&mut t, "c7", "%3", spot);
    t.panel.follow(&t.data, "c7");
    t.panel.screen(&t.data, &t.ctx, SIZE);
    t
}

/// The body lines that carry the spot's bar.
fn bars(t: &mut T) -> Vec<(String, Mark)> {
    let screen = t.panel.screen(&t.data, &t.ctx, SIZE);
    screen
        .body
        .into_iter()
        .filter(|(l, _)| l.spans.first().is_some_and(|s| s.text == "▌"))
        .map(|(l, m)| (l.text(), m))
        .collect()
}

#[test]
fn the_spot_session_is_marked_whatever_the_cursor() {
    let mut t = spotted(on(FIX_LOGIN), Some(RELEASE_NOTES));
    assert_eq!(t.panel.spot(), Some(session(RELEASE_NOTES)));
    let got = bars(&mut t);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].0.contains("Release notes"));
    assert_eq!(got[0].1, Mark::Plain, "the cursor is elsewhere");
    assert_eq!(t.panel.selected(), Some(&on(FIX_LOGIN)));
    // The cursor walks onto it and past it: the bar stays where it is.
    t.char('j');
    t.char('j');
    t.char('j');
    t.char('j');
    let got = bars(&mut t);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].0.contains("Release notes"));
}

#[test]
fn a_spot_in_a_collapsed_group_marks_the_group() {
    let mut t = spotted(on(FIX_LOGIN), Some(RELEASE_NOTES));
    t.data.brain.as_mut().expect("a brain row").folded = vec!["Private/Kite".to_string()];
    t.data.touch();
    let got = bars(&mut t);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].0.starts_with("▌─ ▸ Kite"), "{got:?}");
    // Leaving puts the cursor on the group.
    assert!(t.panel.blur(&t.data));
    assert_eq!(t.panel.selected(), Some(&group("Private/Kite")));
}

#[test]
fn leaving_the_tree_puts_the_cursor_on_the_spot() {
    let mut t = spotted(on(FIX_LOGIN), Some(RELEASE_NOTES));
    assert!(t.panel.blur(&t.data), "the cursor moved");
    assert_eq!(t.panel.selected(), Some(&on(RELEASE_NOTES)));
    let got = bars(&mut t);
    assert_eq!(got[0].1, Mark::Selected);
    // Already there: nothing changes.
    assert!(!t.panel.blur(&t.data));
    // The cursor walks away, and the spot moves on: the next leave follows it.
    t.char('g');
    spot_row(&mut t, "c7", "%3", Some(OLD_SPIKE));
    t.panel.follow(&t.data, "c7");
    t.panel.screen(&t.data, &t.ctx, SIZE);
    assert!(t.panel.blur(&t.data));
    assert_eq!(t.panel.selected(), Some(&on(OLD_SPIKE)));
}

/// The cursor is already on the spot but its row is off screen (the wheel stopped the view
/// following the cursor, then the panel shrank): leaving scrolls it back into view.
#[test]
fn leaving_brings_an_off_screen_spot_into_view() {
    let tall = Size { w: 80, h: 30 };
    let short = Size { w: 80, h: 10 };
    let mut t = spotted(on(FIX_LOGIN), Some(OLD_SPIKE));
    t.panel.screen(&t.data, &t.ctx, tall);
    assert!(t.panel.blur(&t.data));
    assert_eq!(t.panel.selected(), Some(&on(OLD_SPIKE)));
    // Everything fits: the wheel scrolls nothing, but the view stops following.
    t.panel.mouse(Mouse::WheelUp, &t.data, &t.ctx, tall);
    assert_eq!(t.panel.selected(), Some(&on(OLD_SPIKE)));
    let shown = |t: &mut T| {
        let screen = t.panel.screen(&t.data, &t.ctx, short);
        screen
            .body
            .iter()
            .any(|(l, _)| l.text().contains("Old spike"))
    };
    assert!(!shown(&mut t), "the spot's row is off screen");
    assert!(t.panel.blur(&t.data), "leaving scrolls");
    assert_eq!(t.panel.selected(), Some(&on(OLD_SPIKE)));
    assert!(shown(&mut t), "the spot's row is back on screen");
    assert!(!t.panel.blur(&t.data), "nothing more to do");
}

#[test]
fn leaving_with_an_empty_spot_keeps_the_cursor() {
    let mut t = spotted(on(FIX_LOGIN), None);
    assert_eq!(t.panel.spot(), None);
    assert!(bars(&mut t).is_empty());
    assert!(!t.panel.blur(&t.data));
    assert_eq!(t.panel.selected(), Some(&on(FIX_LOGIN)));
    // A hover still goes.
    t.mouse(Mouse::Move {
        x: 10,
        y: RELEASE_ROW,
    });
    assert!(t.panel.blur(&t.data));
    assert_eq!(t.panel.selected(), Some(&on(FIX_LOGIN)));
}

#[test]
fn leaving_with_a_prompt_open_keeps_the_cursor() {
    // A prompt (`n`) and a y/N question (`x`) both keep the cursor where they asked it.
    for k in ['n', 'x'] {
        let mut t = spotted(on(FIX_LOGIN), Some(RELEASE_NOTES));
        t.char(k);
        assert!(t.panel.typing(), "{k} opens a prompt or a question");
        assert!(!t.panel.blur(&t.data), "{k}");
        assert_eq!(t.panel.selected(), Some(&on(FIX_LOGIN)), "{k}");
        assert!(t.panel.typing(), "{k} is still open");
    }
}

#[test]
fn another_panels_spot_is_not_ours() {
    let mut t = T::on(on(FIX_LOGIN));
    spot_row(&mut t, "c7", "%3", None);
    spot_row(&mut t, "c8", "%4", Some(RELEASE_NOTES));
    t.panel.follow(&t.data, "c7");
    assert_eq!(t.panel.spot(), None);
    assert!(bars(&mut t).is_empty());
    assert!(!t.panel.blur(&t.data));
    assert_eq!(t.panel.selected(), Some(&on(FIX_LOGIN)));
}

/// Enter swaps another session in and focuses it in one chain: the tree loses focus (its
/// cursor back on the old spot) before the row names the new spot. The cursor follows it.
#[test]
fn a_cursor_on_the_old_spot_follows_the_new_one() {
    let mut t = spotted(on(OLD_SPIKE), Some(RELEASE_NOTES));
    assert!(t.panel.blur(&t.data));
    assert_eq!(t.panel.selected(), Some(&on(RELEASE_NOTES)));
    spot_row(&mut t, "c7", "%3", Some(OLD_SPIKE));
    t.panel.follow(&t.data, "c7");
    assert_eq!(t.panel.selected(), Some(&on(OLD_SPIKE)));
    // A cursor elsewhere stays where it is.
    t.char('g');
    let top = t.panel.selected().cloned();
    spot_row(&mut t, "c7", "%3", Some(RELEASE_NOTES));
    t.panel.follow(&t.data, "c7");
    assert_eq!(t.panel.selected().cloned(), top);
}

/// Another view and back: the spot the row last said stays.
#[test]
fn the_spot_stays_across_a_view_change() {
    let mut t = spotted(on(FIX_LOGIN), Some(RELEASE_NOTES));
    t.panel.set_view(View::Plan);
    t.panel.set_view(View::Tree);
    assert_eq!(t.panel.spot(), Some(session(RELEASE_NOTES)));
}
