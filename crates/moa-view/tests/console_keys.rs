//! The console panel's keys, clicks and frame (B7–B10): typing to moa, the history, Esc,
//! Tab over the buttons, scrolling and paging back, the errors it shows, and `/quit` (F10).

use moa_core::UtcMs;
use moa_core::caffeinate::CaffeinateView;
use moa_core::central::NOT_OFFERED;
use moa_core::live::DisplayState;
use moa_core::op::{Done, NoParams, Op};
use moa_core::panel::View;
use moa_core::publish::{BarRow, FeedRow, LayoutRow, MoaRow};
use moa_view::ctx::Ctx;
use moa_view::data::Data;
use moa_view::fixture::{lantern, session};
use moa_view::geometry::Size;
use moa_view::keys::Key;
use moa_view::line::Line;
use moa_view::panel::{CONSOLE_MANAGED, Mark, Mouse, Out, PAGE, Panel, STILL_WAITING, Screen};
use serde_json::json;

/// 9 lines of feed between the head line and the input line.
const SIZE: Size = Size { w: 80, h: 16 };
/// Tall enough for every line the tests make.
const TALL: Size = Size { w: 80, h: 400 };
const THREAD: &str = "0193b4f0-aaaa-7000-8000-000000000001";

fn row(id: i64, kind: &str, text: &str) -> FeedRow {
    FeedRow {
        id,
        thread: THREAD.into(),
        at: 1_000 * id,
        kind: kind.into(),
        message_id: None,
        automatic: false,
        body: json!({ "text": text }),
        state: None,
    }
}

/// `· row N` lines, ids `ids`.
fn notes(ids: impl IntoIterator<Item = i64>) -> Vec<FeedRow> {
    ids.into_iter()
        .map(|id| row(id, "system", &format!("row {id}")))
        .collect()
}

fn done(text: &str) -> Done {
    Done {
        text: text.into(),
        data: json!(null),
    }
}

fn text(line: &Line) -> String {
    line.text()
}

struct C {
    panel: Panel,
    data: Data,
    ctx: Ctx,
    size: Size,
    tag: u64,
}

impl C {
    /// The console on the fixture, `rows` in its feed, moa ready on [`THREAD`], no bar.
    fn new(rows: Vec<FeedRow>, size: Size) -> C {
        let (mut data, ctx) = lantern();
        data.feed = rows.into_iter().map(|r| (r.id, r)).collect();
        data.moa = Some(MoaRow {
            phase: "ready".into(),
            thread: Some(THREAD.into()),
            why: None,
            queued: 0,
            asking: Vec::new(),
            auto: true,
            unread: 0,
        });
        data.touch();
        let mut c = C {
            panel: Panel::new(View::Console),
            data,
            ctx,
            size,
            tag: 0,
        };
        c.screen();
        c
    }

    fn phase(&mut self, phase: &str) {
        self.data.moa.as_mut().unwrap().phase = phase.into();
        self.data.touch();
    }

    fn add(&mut self, rows: Vec<FeedRow>) {
        self.data.feed.extend(rows.into_iter().map(|r| (r.id, r)));
        self.data.touch();
    }

    fn bar(&mut self, commands: &[&str]) {
        self.data.bar = Some(BarRow {
            commands: commands.iter().map(|c| c.to_string()).collect(),
            by: "you".into(),
        });
        self.data.touch();
    }

    fn key(&mut self, k: Key) -> Vec<Out> {
        self.panel.key(k, &self.data, &self.ctx, self.size)
    }

    fn typed(&mut self, s: &str) -> Vec<Out> {
        s.chars().flat_map(|c| self.key(Key::Char(c))).collect()
    }

    fn screen(&mut self) -> Screen {
        self.panel.screen(&self.data, &self.ctx, self.size)
    }

    fn input(&mut self) -> String {
        self.screen().input.as_ref().map(text).unwrap_or_default()
    }

    fn body(&mut self) -> Vec<String> {
        self.screen().body.iter().map(|(l, _)| text(l)).collect()
    }

    fn head(&mut self) -> String {
        self.screen().head.iter().map(text).collect()
    }

    fn footer(&mut self) -> String {
        self.screen().footer.text
    }

    /// The one op `outs` sends, sent: its tag and the op.
    fn send(&mut self, outs: Vec<Out>) -> (u64, Op) {
        let [Out::Send(op)] = &outs[..] else {
            panic!("not one op sent: {outs:?}");
        };
        self.tag += 1;
        self.panel.sent(self.tag);
        (self.tag, op.clone())
    }

    fn reply(&mut self, tag: u64, result: Result<Done, String>) {
        assert_eq!(self.panel.replied(tag, result), None);
    }

    /// The focused button's text, and whether it is in the bar.
    fn focused(&mut self) -> Option<(String, bool)> {
        let screen = self.screen();
        let body = screen.body.iter().map(|(l, _)| (l, false));
        let bar = screen.bar.iter().map(|l| (l, true));
        let mut found = body.chain(bar).flat_map(|(l, in_bar)| {
            l.spans
                .iter()
                .filter(|s| s.reversed)
                .map(move |s| (s.text.clone(), in_bar))
        });
        let first = found.next();
        assert_eq!(found.next(), None, "one button is focused");
        first
    }
}

/// B7: Enter sends a prompt, or a command for a line starting with `/`; nothing for a blank
/// line. The draft stays until the send is accepted; a command's reply is a card.
#[test]
fn enter_sends_a_prompt_or_a_command() {
    let mut c = C::new(Vec::new(), SIZE);
    assert_eq!(c.input(), "› ask moa, or / for commands");
    assert!(c.key(Key::Enter).is_empty(), "nothing to send");
    assert!(c.typed("   ").is_empty());
    assert!(c.key(Key::Enter).is_empty(), "a blank line sends nothing");
    c.key(Key::Ctrl('u'));

    assert!(c.typed("hello moa").is_empty());
    let outs = c.key(Key::Enter);
    let (tag, op) = c.send(outs);
    assert_eq!(
        op,
        Op::ConsolePrompt {
            text: "hello moa".into(),
            wait: false
        }
    );
    assert_eq!(c.input(), "› hello moa", "the draft stays until moa has it");
    c.reply(tag, Ok(done("moa has it")));
    assert_eq!(c.input(), "› ask moa, or / for commands");
    assert_eq!(c.footer(), "moa has it");

    c.typed("/ls");
    let outs = c.key(Key::Enter);
    let (tag, op) = c.send(outs);
    assert_eq!(op, Op::ConsoleCommand { line: "/ls".into() });
    c.reply(tag, Ok(done("2 sessions need you")));
    assert_eq!(c.input(), "› ask moa, or / for commands");
    let body = c.body();
    assert!(body.contains(&"▸ /ls".to_string()), "{body:#?}");
    assert!(
        body.contains(&"┊ 2 sessions need you".to_string()),
        "{body:#?}"
    );

    // A paste's line breaks become spaces.
    c.panel.paste("one\ntwo");
    assert_eq!(c.input(), "› one two");
}

/// B8: in the console every letter is typed, `j`, `k`, `g`, `G`, space and `q` among them;
/// none moves the feed, and Home and End move the cursor, not the feed.
#[test]
fn letters_never_move_the_list() {
    let mut c = C::new(notes(1..=40), SIZE);
    let before = c.body();
    assert!(c.typed("jkgG q").is_empty());
    c.key(Key::Home);
    c.key(Key::End);
    assert_eq!(c.input(), "› jkgG q");
    assert_eq!(c.body(), before);
}

/// B7: Up and Down walk your prompts from the rows (moa's own left out, F20), then the lines
/// sent here whose rows haven't come; Down past the newest brings the draft back.
#[test]
fn up_and_down_walk_the_history() {
    let mut morning = row(3, "you", "Morning brief");
    morning.automatic = true;
    let mut c = C::new(
        vec![
            row(1, "you", "first"),
            row(2, "moa", "ok"),
            morning,
            row(4, "you", "second"),
        ],
        SIZE,
    );
    c.typed("draft");
    for want in ["second", "first", "first"] {
        assert!(c.key(Key::Up).is_empty());
        assert_eq!(c.input(), format!("› {want}"));
    }
    for want in ["second", "draft"] {
        c.key(Key::Down);
        assert_eq!(c.input(), format!("› {want}"));
    }

    // A line sent here is in the history before its row comes, and once after.
    c.key(Key::Esc);
    c.typed("third");
    let outs = c.key(Key::Enter);
    let (tag, _) = c.send(outs);
    c.reply(tag, Ok(done("moa has it")));
    c.key(Key::Up);
    assert_eq!(c.input(), "› third");
    c.key(Key::Esc);
    c.add(vec![row(5, "you", "third")]);
    for want in ["third", "second"] {
        c.key(Key::Up);
        assert_eq!(c.input(), format!("› {want}"));
    }
}

/// B7: the history is in the order things were sent: a command typed before a prompt is older
/// than the prompt once its row comes. A pressed prompt button is none of yours: it never
/// joins the history, and Enter still sends while it waits.
#[test]
fn the_history_keeps_the_order_sent() {
    let mut c = C::new(Vec::new(), SIZE);
    c.typed("/brief");
    let outs = c.key(Key::Enter);
    let (tag, _) = c.send(outs);
    c.reply(tag, Ok(done("the brief")));
    let mut hello = row(1, "you", "hello");
    hello.at = c.ctx.now.0 + 1_000;
    c.add(vec![hello]);
    for want in ["hello", "/brief"] {
        c.key(Key::Up);
        assert_eq!(c.input(), format!("› {want}"));
    }
    c.key(Key::Esc);

    c.bar(&["say hi"]);
    c.screen();
    c.key(Key::Tab);
    let outs = c.key(Key::Enter);
    let (tag, op) = c.send(outs);
    assert!(matches!(op, Op::ConsolePrompt { .. }), "{op:?}");
    c.typed("next");
    let outs = c.key(Key::Enter);
    assert!(matches!(outs[..], [Out::Send(_)]), "{outs:?}");
    c.reply(tag, Ok(done("ok")));
    c.key(Key::Up);
    assert_ne!(c.input(), "› say hi");
}

/// B8: Esc while moa thinks cancels its turn, the draft kept; the head line says so.
#[test]
fn esc_cancels_while_thinking() {
    let mut c = C::new(vec![row(1, "you", "go")], SIZE);
    c.phase("thinking");
    assert!(c.head().ends_with("thinking… Esc cancels"), "{}", c.head());
    c.typed("next");
    assert_eq!(
        c.key(Key::Esc),
        vec![Out::Send(Op::ConsoleCancel(NoParams))]
    );
    assert_eq!(c.input(), "› next");
}

/// B8: Esc with moa idle clears the input.
#[test]
fn esc_clears_when_idle() {
    let mut c = C::new(Vec::new(), SIZE);
    c.typed("abc");
    assert!(c.key(Key::Esc).is_empty());
    assert_eq!(c.input(), "› ask moa, or / for commands");
}

/// B7: a refused prompt keeps the draft, the refusal in the footer, and Enter can send it
/// again.
#[test]
fn a_refused_prompt_keeps_the_draft() {
    let mut c = C::new(Vec::new(), SIZE);
    c.typed("hello");
    let outs = c.key(Key::Enter);
    let (tag, _) = c.send(outs);
    assert!(c.key(Key::Enter).is_empty(), "one line at a time");
    assert_eq!(c.footer(), STILL_WAITING);
    c.reply(tag, Err("moa is still answering".into()));
    assert_eq!(c.input(), "› hello");
    assert_eq!(c.footer(), "moa is still answering");
    let outs = c.key(Key::Enter);
    c.send(outs);
}

/// B8, F15: scrolled up, the feed stays where it is as rows come below (the head line counts
/// them) and as a page comes above.
#[test]
fn scrolled_up_stays_put() {
    let mut c = C::new(notes(101..=140), SIZE);
    c.key(Key::PageUp);
    let up = c.body();
    assert!(up[0].starts_with("↑ "), "{up:#?}");
    assert!(!c.head().contains("new"));
    c.add(notes(141..=143));
    assert_eq!(c.body(), up);
    assert!(c.head().ends_with(" · ↓ 3 new"), "{}", c.head());

    // Up to the top, where PgUp asks for a page; it comes, and the view stays.
    let page = loop {
        let outs = c.key(Key::PageUp);
        if !outs.is_empty() {
            break outs;
        }
    };
    let (tag, op) = c.send(page);
    assert_eq!(
        op,
        Op::ConsolePage {
            before: 101,
            n: PAGE
        }
    );
    let top = c.body();
    let rows: Vec<FeedRow> = notes(1..=100);
    c.reply(
        tag,
        Ok(Done {
            text: "100 older rows".into(),
            data: json!({ "rows": rows }),
        }),
    );
    let after = c.body();
    assert!(after[0].starts_with("↑ "), "{after:#?}");
    assert_eq!(after[1..], top[1..], "the view stays where it was");
}

/// B8: at the bottom the feed follows what comes; PgDn back to the bottom follows again.
#[test]
fn at_the_bottom_it_follows() {
    let mut c = C::new(notes(1..=40), SIZE);
    assert!(c.body().last().unwrap().ends_with("· row 40"));
    c.add(notes(41..=43));
    assert!(c.body().last().unwrap().ends_with("· row 43"));
    c.key(Key::PageUp);
    c.key(Key::PageDown);
    c.add(notes(44..=44));
    assert!(c.body().last().unwrap().ends_with("· row 44"));
    assert!(!c.head().contains("new"));
}

/// B2: a page that overlaps the topic's rows shows each row once.
#[test]
fn paging_never_duplicates() {
    let mut c = C::new(notes(101..=200), TALL);
    let outs = c.key(Key::PageUp);
    let (tag, op) = c.send(outs);
    assert_eq!(
        op,
        Op::ConsolePage {
            before: 101,
            n: PAGE
        }
    );
    let rows = notes(50..=149);
    c.reply(
        tag,
        Ok(Done {
            text: "100 older rows".into(),
            data: json!({ "rows": rows }),
        }),
    );
    let body = c.body();
    for id in 50..=200 {
        let end = format!(" row {id}");
        let n = body.iter().filter(|l| l.ends_with(&end)).count();
        assert_eq!(n, 1, "row {id} shows {n} times");
    }
    assert_eq!(body.iter().filter(|l| l.contains("row ")).count(), 151);

    // The topic's tail moves on: the rows that leave it stay, with no gap.
    let tail: Vec<FeedRow> = notes(111..=210);
    c.data.feed = tail.into_iter().map(|r| (r.id, r)).collect();
    c.data.touch();
    let body = c.body();
    assert_eq!(body.iter().filter(|l| l.contains("row ")).count(), 161);
}

/// B2: a page that comes back short has reached the first row: PgUp asks no more.
#[test]
fn the_first_row_stops_paging() {
    let mut c = C::new(notes(21..=40), TALL);
    let outs = c.key(Key::PageUp);
    let (tag, op) = c.send(outs);
    assert_eq!(
        op,
        Op::ConsolePage {
            before: 21,
            n: PAGE
        }
    );
    let rows = notes(1..=20);
    c.reply(
        tag,
        Ok(Done {
            text: "20 older rows".into(),
            data: json!({ "rows": rows }),
        }),
    );
    assert!(c.body().iter().any(|l| l.ends_with(" row 1")));
    assert!(c.key(Key::PageUp).is_empty());
    assert!(c.key(Key::PageUp).is_empty());
}

/// B8: no second page is asked for while one is out; one that couldn't be sent, or whose
/// connection ended, is asked for again.
#[test]
fn one_page_request_at_a_time() {
    let mut c = C::new(notes(201..=240), TALL);
    let outs = c.key(Key::PageUp);
    let (tag, _) = c.send(outs);
    assert!(c.key(Key::PageUp).is_empty(), "one is out");
    let rows = notes(101..=200);
    c.reply(
        tag,
        Ok(Done {
            text: "100 older rows".into(),
            data: json!({ "rows": rows }),
        }),
    );
    let outs = c.key(Key::PageUp);
    assert_eq!(
        outs,
        vec![Out::Send(Op::ConsolePage {
            before: 101,
            n: PAGE
        })]
    );
    // That send never went: the panel forgets it, and asks again.
    c.panel.forget_replies();
    let outs = c.key(Key::PageUp);
    assert_eq!(
        outs,
        vec![Out::Send(Op::ConsolePage {
            before: 101,
            n: PAGE
        })]
    );
}

/// B10: an error is a `✗` line in the feed, the same text at most once in 30 s; the footer
/// shows it every time.
#[test]
fn an_error_shows_once_per_30_s() {
    let mut c = C::new(Vec::new(), SIZE);
    let now = c.ctx.now.0;
    let errors = |c: &mut C, what: &str| c.body().iter().filter(|l| *l == what).count();
    c.panel.error("moa's agent couldn't start", UtcMs(now));
    assert_eq!(errors(&mut c, "✗ moa's agent couldn't start"), 1);
    c.panel
        .error("moa's agent couldn't start", UtcMs(now + 29_000));
    assert_eq!(c.footer(), "moa's agent couldn't start");
    assert_eq!(errors(&mut c, "✗ moa's agent couldn't start"), 1);
    c.panel.error("another", UtcMs(now + 29_000));
    assert_eq!(errors(&mut c, "✗ another"), 1);
    c.panel
        .error("moa's agent couldn't start", UtcMs(now + 30_000));
    assert_eq!(errors(&mut c, "✗ moa's agent couldn't start"), 2);

    // Only the newest 50 error lines are kept.
    let mut c = C::new(Vec::new(), TALL);
    for n in 0..60 {
        c.panel.error(&format!("error {n}"), UtcMs(now + n));
    }
    let body = c.body();
    assert_eq!(
        body.iter().filter(|l| l.starts_with("✗ error ")).count(),
        50
    );
    assert!(body.contains(&"✗ error 59".to_string()));
    assert!(!body.contains(&"✗ error 9".to_string()));

    // Any other view keeps its footer only.
    let mut tree = Panel::new(View::Tree);
    tree.error("boom", UtcMs(now));
    let screen = tree.screen(&c.data, &c.ctx, SIZE);
    assert_eq!(screen.footer.text, "boom");
}

/// The two lines with buttons the Tab tests use: `/ls` and `/brief` on the first, `/attention`
/// on the second.
fn buttons() -> Vec<FeedRow> {
    vec![
        row(10, "moa", "try `/ls` or `/brief`"),
        row(11, "moa", "or `/attention`"),
    ]
}

/// F12, F26: with the input empty, Tab and BTab move the focus in reading order (the text's
/// buttons, then the bar's), wrapping; the first Tab takes the newest text button; Enter
/// presses the focused one. Once something is typed, Enter sends the draft.
#[test]
fn tab_hops_and_enter_presses() {
    let mut c = C::new(buttons(), SIZE);
    c.bar(&["/help", "/ls"]);
    assert_eq!(c.focused(), None);
    let walk = [
        ("[/attention]", false),
        ("[/help]", true),
        ("[/ls]", true),
        ("[/ls]", false),
        ("[/brief]", false),
        ("[/attention]", false),
    ];
    for (label, in_bar) in walk {
        assert!(c.key(Key::Tab).is_empty());
        assert_eq!(c.focused(), Some((label.to_string(), in_bar)));
    }
    c.key(Key::BackTab);
    assert_eq!(c.focused(), Some(("[/brief]".to_string(), false)));
    for _ in 0..2 {
        c.key(Key::BackTab);
    }
    assert_eq!(c.focused(), Some(("[/ls]".to_string(), true)), "wraps back");
    for _ in 0..2 {
        c.key(Key::BackTab);
    }
    assert_eq!(c.focused(), Some(("[/attention]".to_string(), false)));
    let outs = c.key(Key::Enter);
    let (tag, op) = c.send(outs);
    assert_eq!(
        op,
        Op::ConsoleCommand {
            line: "/attention".into()
        }
    );
    c.reply(tag, Ok(done("nothing needs you")));
    assert!(c.body().contains(&"▸ /attention".to_string()));

    // Typing drops the focus: Enter sends what is typed.
    c.typed("hi");
    assert_eq!(c.focused(), None);
    let outs = c.key(Key::Enter);
    let (_, op) = c.send(outs);
    assert_eq!(
        op,
        Op::ConsolePrompt {
            text: "hi".into(),
            wait: false
        }
    );

    // With no text button in sight, the first Tab takes the bar's first.
    let mut c = C::new(Vec::new(), SIZE);
    c.bar(&["/help", "/ls"]);
    c.key(Key::Tab);
    assert_eq!(c.focused(), Some(("[/help]".to_string(), true)));
}

/// The focused button stays focused when the feed is rebuilt: a row comes below it, and rows
/// come above it (which shifts every button's number).
#[test]
fn focus_stays_on_its_button() {
    let mut c = C::new(buttons(), SIZE);
    c.key(Key::Tab);
    c.key(Key::BackTab);
    assert_eq!(c.focused(), Some(("[/brief]".to_string(), false)));
    c.add(vec![row(12, "moa", "and `/brief` again, `/help`")]);
    assert_eq!(c.focused(), Some(("[/brief]".to_string(), false)));
    c.add(vec![row(5, "moa", "earlier: `/ls` and `/brief`")]);
    assert_eq!(c.focused(), Some(("[/brief]".to_string(), false)));
    // Still the one on its own line: Tab goes on to `/attention`, just below it.
    c.key(Key::Tab);
    assert_eq!(c.focused(), Some(("[/attention]".to_string(), false)));
}

/// B5: the bar is drawn under the input line, and a click on its button presses it.
#[test]
fn a_click_on_the_bar_presses_it() {
    let mut c = C::new(Vec::new(), SIZE);
    c.bar(&["/brief", "/help"]);
    let screen = c.screen();
    let bar = screen.geometry.bar.unwrap();
    let input = screen.geometry.input.unwrap();
    assert_eq!(bar.y, input.y + 1, "under the input line");
    let line = text(&screen.bar[0]);
    assert_eq!(line, "[/brief] [/help]");
    let x = bar.x + u16::try_from(line.find("[/help]").unwrap()).unwrap();
    let handled = c
        .panel
        .mouse(Mouse::Click { x, y: bar.y }, &c.data, &c.ctx, SIZE);
    assert_eq!(
        handled.out,
        vec![Out::Send(Op::ConsoleCommand {
            line: "/help".into()
        })]
    );
    let handled = c
        .panel
        .mouse(Mouse::Click { x: x - 1, y: bar.y }, &c.data, &c.ctx, SIZE);
    assert!(handled.out.is_empty(), "between the buttons");
}

/// F10: `/quit`, typed or pressed, is the console's own and never sent: one you started
/// quits; one in moa's layout says why it stays.
#[test]
fn quit_is_the_consoles_own() {
    for managed in [false, true] {
        let mut c = C::new(vec![row(1, "moa", "or `/quit`")], SIZE);
        c.panel.set_managed(managed);
        c.typed("/quit");
        let typed = c.key(Key::Enter);
        if managed {
            assert_eq!(c.footer(), CONSOLE_MANAGED, "the typed line says why");
        }
        let screen = c.screen();
        let (y, line) = screen
            .body
            .iter()
            .enumerate()
            .find(|(_, (l, _))| text(l).contains("[/quit]"))
            .map(|(y, (l, _))| (y, text(l)))
            .expect("the button is drawn");
        let col = line[..line.find('[').unwrap()].chars().count();
        let g = screen.geometry.body;
        let (x, y) = (
            g.x + u16::try_from(col).unwrap(),
            g.y + u16::try_from(y).unwrap(),
        );
        let pressed = c
            .panel
            .mouse(Mouse::Click { x, y }, &c.data, &c.ctx, SIZE)
            .out;
        if managed {
            assert!(typed.is_empty() && pressed.is_empty());
            assert_eq!(c.footer(), CONSOLE_MANAGED);
        } else {
            assert_eq!((typed, pressed), (vec![Out::Quit], vec![Out::Quit]));
        }
    }
}

/// B9: the frame is `◆ moa · <brain>`; the head line names the thread and moa's state, and
/// it alone makes the screen tick while moa thinks.
#[test]
fn the_frame_names_the_brain_and_the_thread() {
    let mut c = C::new(vec![row(1, "you", "go")], SIZE);
    let screen = c.screen();
    assert_eq!(screen.title.as_deref(), Some("◆ moa · default"));
    assert_eq!(c.head(), "thread 0193b4f0 · ● ready");
    assert!(!c.screen().animate);
    c.phase("thinking");
    assert!(c.screen().animate, "the spinner in the head line ticks");
    c.panel.set_link_up(false);
    assert_eq!(c.head(), "connecting…");
    assert!(!c.screen().animate);
}

/// The focus goes when its button scrolls out of sight: Enter then presses nothing.
#[test]
fn a_focus_out_of_sight_goes() {
    let mut rows = notes(1..=20);
    rows.push(row(30, "moa", "try `/ls`"));
    let mut c = C::new(rows, SIZE);
    c.key(Key::Tab);
    assert_eq!(c.focused(), Some(("[/ls]".to_string(), false)));
    c.add(notes(31..=50));
    assert_eq!(c.focused(), None);
    assert!(c.key(Key::Enter).is_empty(), "nothing in sight to press");

    // Scrolled away by a key, too.
    let mut rows = vec![row(1, "moa", "try `/ls`")];
    rows.extend(notes(2..=40));
    let mut c = C::new(rows, SIZE);
    while !c.body().iter().any(|l| l.contains("[/ls]")) {
        c.key(Key::PageUp);
    }
    c.key(Key::Tab);
    assert_eq!(c.focused(), Some(("[/ls]".to_string(), false)));
    c.key(Key::PageDown);
    assert_eq!(c.focused(), None);
    assert!(c.key(Key::Enter).is_empty());
}

/// F15: a page that changes what is drawn above a row (a thread separator added, or the
/// row's turn header gone into an earlier turn) doesn't move a view anchored inside that
/// row, even one taller than the view.
#[test]
fn a_page_above_a_tall_row_keeps_the_view() {
    let items: Vec<String> = (1..=30).map(|i| format!("- item {i}")).collect();
    let tall = row(101, "moa", &items.join("\n"));
    let other = |mut r: FeedRow| {
        r.thread = "0193aaaa-bbbb-7000-8000-000000000002".into();
        r
    };
    let pages: [(&str, Vec<FeedRow>); 2] = [
        (
            "another thread: a separator",
            vec![
                other(row(50, "you", "earlier")),
                other(row(51, "moa", "yes")),
            ],
        ),
        (
            "the same turn: no header",
            vec![row(50, "you", "go on"), row(51, "moa", "first part")],
        ),
    ];
    for (what, page) in pages {
        let mut c = C::new(vec![tall.clone(), row(102, "system", "end")], SIZE);
        let outs = loop {
            let outs = c.key(Key::PageUp);
            if !outs.is_empty() {
                break outs;
            }
        };
        let (tag, _) = c.send(outs);
        let before = c.body();
        assert!(before.iter().any(|l| l.ends_with("item 5")), "{before:#?}");
        c.reply(
            tag,
            Ok(Done {
                text: "2 older rows".into(),
                data: json!({ "rows": page }),
            }),
        );
        let after = c.body();
        assert!(after[0].starts_with("↑ "), "{what}: {after:#?}");
        assert_eq!(after[1..], before[1..], "{what}: the view stays");
    }
}

/// B5: a bar too long for one row wraps onto up to 3; the third ends in `…` when buttons are
/// left out. Only the drawn buttons are in the Tab order and can be clicked.
#[test]
fn a_long_bar_wraps_onto_three_rows() {
    const NARROW: Size = Size { w: 40, h: 16 };
    let mut c = C::new(Vec::new(), NARROW);
    c.bar(&[
        "/brief",
        "/attention",
        "/ls",
        "/help",
        "/resume lantern-rust-scaffold",
        "/focus kite-release-notes",
        "/layout apply cockpit-wide",
        "/suggestions",
    ]);
    let screen = c.screen();
    let g = screen.geometry;
    let bar = g.bar.unwrap();
    assert_eq!(bar.h, 3);
    assert_eq!(bar.y, g.input.unwrap().y + 1, "under the input line");
    assert_eq!(
        g.body.y + g.body.h,
        g.input.unwrap().y,
        "the feed gave the rows"
    );
    let rows: Vec<String> = screen.bar.iter().map(text).collect();
    assert_eq!(
        rows,
        [
            "[/brief] [/attention] [/ls] [/help]",
            "[/resume lantern-rust-scaffold]",
            "[/focus kite-release-notes] …",
        ]
    );
    // Tab walks the six drawn buttons and wraps.
    let mut seen = Vec::new();
    for _ in 0..7 {
        c.key(Key::Tab);
        seen.push(c.focused().unwrap().0);
    }
    assert_eq!(seen[6], seen[0], "{seen:?}");
    assert!(!seen.iter().any(|b| b.contains("layout")), "{seen:?}");
    // The third row's button is pressed by a click.
    let x = bar.x + 3;
    let handled = c
        .panel
        .mouse(Mouse::Click { x, y: bar.y + 2 }, &c.data, &c.ctx, NARROW);
    assert_eq!(
        handled.out,
        vec![Out::Send(Op::ConsoleCommand {
            line: "/focus kite-release-notes".into()
        })]
    );
}

/// The palette's lines, as text, the chosen one marked with `*`.
fn palette(c: &mut C) -> Vec<String> {
    let screen = c.screen();
    screen
        .palette
        .iter()
        .map(|l| {
            let star = l.spans.iter().any(|s| s.reversed);
            format!("{}{}", if star { "*" } else { "" }, text(l).trim())
        })
        .collect()
}

fn layouts(c: &mut C, names: &[&str]) {
    c.data.layouts.clear();
    for (index, name) in names.iter().enumerate() {
        c.data.layouts.insert(
            name.to_string(),
            LayoutRow {
                name: name.to_string(),
                index,
                leaves: Vec::new(),
                current: index == 0,
                error: None,
            },
        );
    }
    c.data.touch();
}

/// The id of the live session titled `title`.
fn id_of(c: &C, title: &str) -> String {
    let row = c
        .data
        .sessions
        .values()
        .find(|r| r.session.title.as_deref() == Some(title))
        .unwrap();
    row.session.id.to_string()
}

/// B11: `/` shows the commands (not the hidden ones), at most 8 lines, directly above the
/// input line; `/re` narrows them to `/resume`.
#[test]
fn slash_opens_the_palette() {
    let mut c = C::new(notes(1..=20), SIZE);
    assert!(palette(&mut c).is_empty());
    c.typed("/");
    let lines = palette(&mut c);
    assert_eq!(lines.len(), 8, "{lines:#?}");
    assert!(lines[0].starts_with("*/attention"), "{lines:#?}");
    let g = c.screen().geometry;
    let (p, input) = (g.palette.unwrap(), g.input.unwrap());
    assert_eq!((p.h, p.y + p.h), (8, input.y), "right above the input");
    // The hidden command is in no list, even typed in full.
    c.typed("sugg");
    let lines = palette(&mut c);
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert!(lines[0].contains("/suggestions"), "{lines:#?}");
    c.key(Key::Ctrl('u'));
    c.typed("/re");
    let lines = palette(&mut c);
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert!(lines[0].starts_with("*/resume"), "{lines:#?}");
    // A line that isn't a command opens nothing.
    c.key(Key::Ctrl('u'));
    c.typed("re");
    assert!(palette(&mut c).is_empty());
}

/// The palette completes the last word, so it shows only with the cursor at the end.
#[test]
fn the_palette_waits_for_the_cursor_at_the_end() {
    let mut c = C::new(Vec::new(), SIZE);
    c.typed("/re");
    assert_eq!(palette(&mut c).len(), 1);
    c.key(Key::Left);
    assert!(palette(&mut c).is_empty());
    c.key(Key::Tab);
    assert_eq!(
        c.input(),
        "› /re",
        "Tab completes nothing away from the end"
    );
    c.key(Key::End);
    assert_eq!(palette(&mut c).len(), 1);
}

/// B11, F9: `/resume ` lists the live sessions' titles, narrowed by what is typed; layout
/// names come after `/layout apply ` and `/layout show `, not after a bare `/layout `.
#[test]
fn after_resume_it_lists_sessions() {
    let mut c = C::new(Vec::new(), SIZE);
    layouts(&mut c, &["Work", "Review"]);
    c.typed("/resume ");
    let lines = palette(&mut c);
    assert_eq!(lines.len(), 8, "{lines:#?}");
    assert!(
        lines.iter().all(|l| !l.contains("Gone")),
        "archived: {lines:#?}"
    );
    c.typed("rel");
    let lines = palette(&mut c);
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert!(lines[0].contains("Release notes"), "{lines:#?}");
    // Only the first argument of /resume is a session.
    c.key(Key::Ctrl('u'));
    c.typed("/resume x rel");
    assert!(palette(&mut c).is_empty());
    // /archive takes several.
    c.key(Key::Ctrl('u'));
    c.typed("/archive x rel");
    assert_eq!(palette(&mut c).len(), 1);

    for open in ["/layout apply ", "/layout show "] {
        c.key(Key::Ctrl('u'));
        c.typed(open);
        let lines = palette(&mut c);
        assert_eq!(lines.len(), 2, "{open}: {lines:#?}");
        assert!(lines[0].contains("Work") && lines[1].contains("Review"));
    }
    c.typed("rev");
    let lines = palette(&mut c);
    assert_eq!(lines.len(), 1, "{lines:#?}");
    for bare in ["/layout ", "/layout list ", "/layout set "] {
        c.key(Key::Ctrl('u'));
        c.typed(bare);
        assert!(palette(&mut c).is_empty(), "{bare}");
    }
}

/// B11: Tab puts the chosen entry in the word's place, Up and Down choose; for a session the
/// text is its id, quoted only if needed.
#[test]
fn tab_completes_and_up_down_choose() {
    let mut c = C::new(Vec::new(), SIZE);
    layouts(&mut c, &["Work", "my layout"]);
    c.typed("/re");
    assert!(c.key(Key::Tab).is_empty());
    assert_eq!(c.input(), "› /resume ", "a name leads on to its argument");
    assert_eq!(palette(&mut c).len(), 8, "now the sessions");

    c.typed("release");
    assert!(c.key(Key::Tab).is_empty());
    let id = id_of(&c, "Release notes");
    assert_eq!(c.input(), format!("› /resume {id}"));
    assert!(palette(&mut c).is_empty(), "a finished word closes it");

    // Down and Up choose, and wrap.
    c.key(Key::Ctrl('u'));
    c.typed("/layout apply ");
    assert_eq!(palette(&mut c), ["*Work  current", "my layout"]);
    c.key(Key::Down);
    assert_eq!(palette(&mut c), ["Work  current", "*my layout"]);
    c.key(Key::Down);
    assert!(palette(&mut c)[0].starts_with('*'), "wraps");
    c.key(Key::Up);
    assert!(palette(&mut c)[1].starts_with('*'), "wraps back");
    assert!(c.key(Key::Tab).is_empty());
    assert_eq!(
        c.input(),
        "› /layout apply 'my layout'",
        "quoted: it has a space"
    );

    // Up and Down walk the history again once it is closed.
    assert!(palette(&mut c).is_empty());
    c.key(Key::Ctrl('u'));
    c.typed("/ls");
    let outs = c.key(Key::Enter);
    let (tag, _) = c.send(outs);
    c.reply(tag, Ok(done("ok")));
    c.key(Key::Up);
    assert_eq!(c.input(), "› /ls");
    assert!(palette(&mut c).is_empty(), "a recalled line opens none");
}

/// B11: Esc closes the palette first, then does what it did before (clears the draft); typing
/// opens it again.
#[test]
fn esc_closes_the_palette_first() {
    let mut c = C::new(Vec::new(), SIZE);
    c.typed("/re");
    assert_eq!(palette(&mut c).len(), 1);
    assert!(c.key(Key::Esc).is_empty());
    assert!(palette(&mut c).is_empty());
    assert_eq!(c.input(), "› /re", "the draft stays");
    // While closed, Tab and Up leave the palette alone.
    c.key(Key::Esc);
    assert_eq!(
        c.input(),
        "› ask moa, or / for commands",
        "the second Esc clears"
    );
    c.typed("/re");
    assert_eq!(palette(&mut c).len(), 1, "reopens");
    c.key(Key::Esc);
    c.typed("s");
    assert_eq!(palette(&mut c).len(), 1, "typing opens it again");

    // While moa thinks, the open palette still takes Esc before the cancel.
    c.phase("thinking");
    assert!(c.key(Key::Esc).is_empty());
    assert_eq!(
        c.key(Key::Esc),
        vec![Out::Send(Op::ConsoleCancel(NoParams))]
    );
}

/// F16: the palette takes rows from the feed, and the feed keeps one.
#[test]
fn the_palette_leaves_the_feed_a_row() {
    let mut c = C::new(notes(1..=20), Size { w: 80, h: 11 });
    c.typed("/");
    let g = c.screen().geometry;
    assert!(g.body.h >= 1, "{g:?}");
    let p = g.palette.unwrap();
    assert_eq!(p.y + p.h, g.input.unwrap().y);
    assert_eq!(palette(&mut c).len(), usize::from(p.h));
    // Down to the last of the commands: the chosen line is always drawn.
    for _ in 0..4 {
        c.key(Key::Down);
    }
    assert!(palette(&mut c).iter().any(|l| l.starts_with('*')));
}

/// Once Esc closed the palette on a `/` draft, Tab and BackTab are Task 8's: they type or do
/// nothing to the draft, and never complete or choose.
#[test]
fn a_closed_palette_leaves_tab_alone() {
    let mut c = C::new(Vec::new(), SIZE);
    c.bar(&["/brief", "/ls"]);
    c.screen();
    c.typed("/re");
    c.key(Key::Esc);
    assert!(palette(&mut c).is_empty());
    c.key(Key::Tab);
    c.key(Key::BackTab);
    assert_eq!(c.input(), "› /re", "no completion");
    // Deleting back and retyping reopens it.
    c.key(Key::Backspace);
    c.typed("e");
    assert_eq!(palette(&mut c).len(), 1);
    // With the draft cleared, Tab moves button focus as before.
    c.key(Key::Ctrl('u'));
    c.key(Key::Tab);
    assert!(c.focused().is_some());
}

/// A `permission` row, `pending`, offering `kinds`.
fn asking(id: i64, title: &str, kinds: &[&str]) -> FeedRow {
    let options: Vec<_> = kinds
        .iter()
        .map(|k| json!({ "kind": k, "name": format!("{k} name") }))
        .collect();
    FeedRow {
        kind: "permission".into(),
        body: json!({ "title": title, "options": options }),
        state: Some("pending".into()),
        ..row(id, "permission", "")
    }
}

const ALL: [&str; 4] = ["allow_once", "allow_always", "reject_once", "reject_always"];

impl C {
    /// moa thinking, with requests `ids` waiting for an answer, oldest first.
    fn asking(&mut self, ids: &[i64]) {
        let moa = self.data.moa.as_mut().unwrap();
        moa.phase = "thinking".into();
        moa.asking = ids.to_vec();
        self.data.touch();
    }
}

/// No line of the feed is an answer's reply card.
fn no_answer_card(c: &mut C) {
    let body = c.body();
    assert!(
        !body.iter().any(|l| l.contains("▸ /permission")),
        "{body:#?}"
    );
}

/// K12: with the input empty, y, a and n press the oldest waiting card's button of that
/// kind; the newer card waits its turn. An answer's reply makes no card: a refusal goes to
/// the footer, and the request can be answered again.
#[test]
fn y_a_and_n_press_the_oldest_card() {
    let rows = vec![
        row(1, "you", "tidy the Harbor"),
        asking(2, "Write note.txt", &ALL),
        asking(3, "Edit Cargo.toml", &ALL),
    ];
    let mut c = C::new(rows, SIZE);
    c.asking(&[2, 3]);
    for (key, answer) in [('y', "once"), ('a', "always")] {
        let outs = c.key(Key::Char(key));
        let (tag, op) = c.send(outs);
        let line = format!("/permission 2 {answer}");
        assert_eq!(op, Op::ConsoleCommand { line });
        assert_eq!(c.input(), "› ask moa, or / for commands", "nothing typed");
        c.reply(tag, Err("moa can't save right now".into()));
        assert_eq!(c.footer(), "moa can't save right now");
        no_answer_card(&mut c);
    }
    let outs = c.key(Key::Char('n'));
    let (tag, op) = c.send(outs);
    assert_eq!(
        op,
        Op::ConsoleCommand {
            line: "/permission 2 no".into()
        }
    );
    c.reply(tag, Ok(done("refused")));
    no_answer_card(&mut c);
    // The core answered 2: y now answers 3. `n` falls back to `reject_always`.
    c.asking(&[3]);
    let outs = c.key(Key::Char('y'));
    let (_, op) = c.send(outs);
    assert_eq!(
        op,
        Op::ConsoleCommand {
            line: "/permission 3 once".into()
        }
    );
    c.add(vec![asking(4, "Fetch", &["allow_once", "reject_always"])]);
    c.asking(&[4]);
    let outs = c.key(Key::Char('n'));
    let (_, op) = c.send(outs);
    assert_eq!(
        op,
        Op::ConsoleCommand {
            line: "/permission 4 no".into()
        }
    );
}

/// A second y pressed before moa's state drops the first answer's request answers the next
/// one; with every waiting request answered from here, y does nothing (and types nothing)
/// until moa's state comes, or an answer is refused.
#[test]
fn a_quick_second_y_answers_the_next() {
    let rows = vec![
        asking(2, "Write note.txt", &ALL),
        asking(3, "Edit Cargo.toml", &ALL),
    ];
    let mut c = C::new(rows, SIZE);
    c.asking(&[2, 3]);
    let line = |id: i64| Op::ConsoleCommand {
        line: format!("/permission {id} once"),
    };
    let outs = c.key(Key::Char('y'));
    let (first, op) = c.send(outs);
    assert_eq!(op, line(2));
    let outs = c.key(Key::Char('y'));
    let (second, op) = c.send(outs);
    assert_eq!(op, line(3));
    assert!(c.key(Key::Char('y')).is_empty());
    assert_eq!(c.input(), "› ask moa, or / for commands", "nothing typed");
    c.reply(first, Ok(done("allowed once")));
    c.asking(&[3]);
    assert!(c.key(Key::Char('y')).is_empty(), "3's answer is on its way");
    c.reply(second, Err("moa can't save right now".into()));
    let outs = c.key(Key::Char('y'));
    let (_, op) = c.send(outs);
    assert_eq!(op, line(3), "refused, so it is answered again");
}

/// The head line names the keys of the request y, a and n will answer: after y on 9, and
/// before moa's state drops 9, that is 10, which offers only y and n.
#[test]
fn the_head_follows_the_keys() {
    let rows = vec![
        asking(9, "Write RELEASE.md", &ALL),
        asking(10, "cargo publish", &["allow_once", "reject_once"]),
    ];
    let mut c = C::new(rows, SIZE);
    c.asking(&[9, 10]);
    assert!(c.head().contains("⚠ answer y/a/n"), "{}", c.head());
    let outs = c.key(Key::Char('y'));
    let (_, op) = c.send(outs);
    assert_eq!(
        op,
        Op::ConsoleCommand {
            line: "/permission 9 once".into()
        }
    );
    let head = c.head();
    assert!(
        head.contains("⚠ answer y/n") && !head.contains("y/a/n"),
        "{head}"
    );
    // As the head says, `a` isn't offered.
    assert!(c.key(Key::Char('a')).is_empty());
    assert_eq!(c.footer(), NOT_OFFERED);
}

/// While the link is down, moa's state may be stale: no card has buttons, and y is text, as
/// while nothing waits. Once it is up again, y answers.
#[test]
fn nothing_waits_while_the_link_is_down() {
    let mut c = C::new(vec![asking(2, "Write note.txt", &ALL)], SIZE);
    c.asking(&[2]);
    c.panel.set_link_up(false);
    let body = c.body();
    assert!(!body.iter().any(|l| l.contains("[y once]")), "{body:#?}");
    assert!(
        c.screen()
            .body
            .iter()
            .all(|(l, _)| l.spans.iter().all(|s| s.button.is_none()))
    );
    assert!(c.typed("y").is_empty());
    assert_eq!(c.input(), "› y");
    c.key(Key::Backspace);
    c.panel.set_link_up(true);
    let outs = c.key(Key::Char('y'));
    let (_, op) = c.send(outs);
    assert_eq!(
        op,
        Op::ConsoleCommand {
            line: "/permission 2 once".into()
        }
    );
}

/// A `y` typed into a draft that isn't empty is text, as is one while nothing waits; `Y` is
/// always text.
#[test]
fn y_in_a_draft_is_text() {
    let mut c = C::new(vec![asking(2, "Write note.txt", &ALL)], SIZE);
    c.asking(&[2]);
    assert!(c.typed("ok y").is_empty());
    assert_eq!(c.input(), "› ok y");
    for _ in 0..4 {
        c.key(Key::Backspace);
    }
    c.asking(&[]);
    assert!(c.typed("y").is_empty());
    assert_eq!(c.input(), "› y");
    c.key(Key::Backspace);
    c.asking(&[2]);
    assert!(c.typed("Yes").is_empty());
    assert_eq!(c.input(), "› Yes");
}

/// K12: `a` on a card that offers no `allow_always` sends nothing and says so in the footer;
/// nothing is typed.
#[test]
fn a_kind_not_offered_says_so() {
    let mut c = C::new(
        vec![asking(2, "cargo publish", &["allow_once", "reject_once"])],
        SIZE,
    );
    c.asking(&[2]);
    assert!(c.key(Key::Char('a')).is_empty());
    assert_eq!(c.footer(), NOT_OFFERED);
    assert_eq!(c.input(), "› ask moa, or / for commands");
    assert_eq!(NOT_OFFERED, "moa's agent didn't offer that answer");
}

/// A click on a card's `[y once]` presses it; its reply makes no card, and a refusal goes to
/// the footer.
#[test]
fn a_click_on_y_answers() {
    let mut c = C::new(vec![asking(2, "Write note.txt", &ALL)], SIZE);
    c.asking(&[2]);
    let screen = c.screen();
    let (y, line) = screen
        .body
        .iter()
        .enumerate()
        .find(|(_, (l, _))| l.text().contains("[y once]"))
        .map(|(y, (l, _))| (y, l.text()))
        .expect("the card's buttons are drawn");
    let col = line[..line.find("[y once]").unwrap()].chars().count();
    let b = screen.geometry.body;
    let at = Mouse::Click {
        x: b.x + u16::try_from(col).unwrap(),
        y: b.y + u16::try_from(y).unwrap(),
    };
    let once = Op::ConsoleCommand {
        line: "/permission 2 once".into(),
    };
    let handled = c.panel.mouse(at, &c.data, &c.ctx, SIZE);
    assert_eq!(handled.out, vec![Out::Send(once.clone())]);
    let (tag, _) = c.send(handled.out);
    c.reply(tag, Ok(done("allowed once")));
    no_answer_card(&mut c);
    let handled = c.panel.mouse(at, &c.data, &c.ctx, SIZE);
    assert_eq!(handled.out, vec![Out::Send(once)]);
    let (tag, _) = c.send(handled.out);
    c.reply(tag, Err("that request isn't waiting any more".into()));
    assert_eq!(c.footer(), "that request isn't waiting any more");
    no_answer_card(&mut c);
}

/// D7: a suggestion card's buttons are pressed as any button is: the first Tab takes its
/// `[yes]`, the next `[later]`, and Enter sends `/suggestion later 12`. Once pressed, the
/// card's buttons go until the suggestions topic shows the answer, so a quick second press
/// sends nothing; a refused answer brings them back. Its reply makes no card.
#[test]
fn the_card_buttons_answer() {
    use moa_core::model::{Suggestion, SuggestionId, SuggestionStatus};
    let text = "Set Kite's due date";
    let card = FeedRow {
        kind: "suggestion".into(),
        body: json!({ "id": 12, "text": text }),
        ..row(1, "suggestion", "")
    };
    let mut c = C::new(vec![card], SIZE);
    c.data.suggestions.insert(
        SuggestionId(12),
        Suggestion {
            id: SuggestionId(12),
            text: text.into(),
            status: SuggestionStatus::Open,
            actions: Vec::new(),
            actions_raw: None,
            actions_invalid: None,
            result: None,
            created_at: UtcMs(1_000),
            resolved_at: None,
            task_id: None,
            choices: Vec::new(),
            chosen: None,
        },
    );
    c.data.touch();
    let buttons = |c: &mut C| c.body().iter().any(|l| l.contains("[yes]"));
    let no_reply_card = |c: &mut C| {
        let body = c.body();
        assert!(
            !body.iter().any(|l| l.contains("▸ /suggestion")),
            "{body:#?}"
        );
    };
    c.key(Key::Tab);
    assert_eq!(c.focused(), Some(("[yes]".to_string(), false)));
    c.key(Key::Tab);
    assert_eq!(c.focused(), Some(("[later]".to_string(), false)));
    let outs = c.key(Key::Enter);
    let (tag, op) = c.send(outs);
    assert_eq!(
        op,
        Op::ConsoleCommand {
            line: "/suggestion later 12".into()
        }
    );
    // Pressed: the buttons go, and a second press has nothing to press.
    assert!(!buttons(&mut c), "{:#?}", c.body());
    assert!(c.key(Key::Enter).is_empty());
    assert!(c.key(Key::Tab).is_empty());
    assert_eq!(c.focused(), None);
    // Its reply makes no card, as a permission answer's doesn't: the card says it. The
    // buttons stay away until the topic shows the answer.
    c.reply(tag, Ok(done("later")));
    no_reply_card(&mut c);
    assert!(!buttons(&mut c));
    let s = c.data.suggestions.get_mut(&SuggestionId(12)).unwrap();
    s.status = SuggestionStatus::Later;
    s.resolved_at = Some(UtcMs(2_000));
    c.data.touch();
    assert!(buttons(&mut c), "later: the card asks again");
    // A refused one says why in the footer, and its buttons come back.
    c.key(Key::Tab);
    assert_eq!(c.focused(), Some(("[yes]".to_string(), false)));
    let outs = c.key(Key::Enter);
    let (tag, _) = c.send(outs);
    assert!(!buttons(&mut c));
    c.reply(tag, Err("suggestion #12 is already accepted".into()));
    assert_eq!(c.footer(), "suggestion #12 is already accepted");
    assert!(buttons(&mut c));
    no_reply_card(&mut c);
    // Typed by hand, its reply is a card as any command's is.
    c.typed("/suggestion yes 12");
    let outs = c.key(Key::Enter);
    let (tag, _) = c.send(outs);
    c.reply(tag, Ok(done("yes; moa acts on it when it's free")));
    let body = c.body();
    assert!(
        body.contains(&"▸ /suggestion yes 12".to_string()),
        "{body:#?}"
    );
}

/// The console with a choice card, #12 for task #5, its three choices, after `rows`.
fn choosing(rows: Vec<FeedRow>) -> C {
    choosing_at(rows, SIZE)
}

/// [`choosing`] on a screen of `size`.
fn choosing_at(rows: Vec<FeedRow>, size: Size) -> C {
    use moa_core::model::{Choice, Suggestion, SuggestionId, SuggestionStatus, TaskId};
    let text = "Kite's copies are due: order them now?";
    let card = FeedRow {
        kind: "suggestion".into(),
        body: json!({ "id": 12, "text": text }),
        ..row(50, "suggestion", "")
    };
    let mut all = rows;
    all.push(card);
    let mut c = C::new(all, size);
    let choice = |label: &str| Choice {
        label: label.into(),
        actions: Vec::new(),
    };
    c.data.suggestions.insert(
        SuggestionId(12),
        Suggestion {
            id: SuggestionId(12),
            text: text.into(),
            status: SuggestionStatus::Open,
            actions: Vec::new(),
            actions_raw: None,
            actions_invalid: None,
            result: None,
            created_at: UtcMs(1_000),
            resolved_at: None,
            task_id: Some(TaskId(5)),
            choices: vec![choice("do that"), choice("help me buy it"), choice("wait")],
            chosen: None,
        },
    );
    c.data.touch();
    c
}

fn answer(key: &str) -> Op {
    Op::ConsoleCommand {
        line: format!("/suggestion answer 12 {key}"),
    }
}

/// Whether the card draws its buttons.
fn choice_buttons(c: &mut C) -> bool {
    c.body().iter().any(|l| l.contains("[n not now]"))
}

/// Coach 3: Tab lands on the card's first button; then a digit answers the card with that
/// choice, whichever of its buttons has the focus. A digit past its choices sends nothing.
#[test]
fn tab_then_a_digit_answers_the_focused_card() {
    let mut c = choosing(Vec::new());
    c.key(Key::Tab);
    assert_eq!(c.focused(), Some(("[1 do that]".to_string(), false)));
    assert!(c.key(Key::Char('7')).is_empty(), "no seventh choice");
    assert_eq!(c.input(), "› ask moa, or / for commands", "nothing typed");
    c.key(Key::Tab);
    assert_eq!(c.focused(), Some(("[2 help me buy it]".to_string(), false)));
    let outs = c.key(Key::Char('3'));
    let (_, op) = c.send(outs);
    assert_eq!(op, answer("3"));
    assert!(!choice_buttons(&mut c), "pressed: {:#?}", c.body());
}

/// Coach 3: with one of the card's buttons focused, n is not now.
#[test]
fn n_with_a_card_focused_is_not_now() {
    let mut c = choosing(Vec::new());
    c.key(Key::Tab);
    assert_eq!(c.focused(), Some(("[1 do that]".to_string(), false)));
    let outs = c.key(Key::Char('n'));
    let (_, op) = c.send(outs);
    assert_eq!(op, answer("n"));
}

/// Coach 3: a request waiting for moa's agent comes first: with a card's button focused, n
/// answers the request, not the card; a digit still answers the card.
#[test]
fn a_waiting_request_takes_n_before_a_focused_card() {
    let mut c = choosing(vec![asking(2, "Write note.txt", &ALL)]);
    c.asking(&[2]);
    c.key(Key::Tab);
    assert_eq!(c.focused(), Some(("[1 do that]".to_string(), false)));
    let outs = c.key(Key::Char('n'));
    let (_, op) = c.send(outs);
    assert_eq!(
        op,
        Op::ConsoleCommand {
            line: "/permission 2 no".into()
        }
    );
    // The focus stays on the card: a digit answers it.
    assert_eq!(c.focused(), Some(("[1 do that]".to_string(), false)));
    let outs = c.key(Key::Char('2'));
    let (_, op) = c.send(outs);
    assert_eq!(op, answer("2"));
}

/// Coach 3: when a card's buttons wrap onto more lines, the first Tab still takes its first
/// choice, never the `[n not now]` on its last line: Tab then Enter chooses 1.
#[test]
fn tab_lands_on_the_first_choice_when_the_buttons_wrap() {
    let mut c = choosing_at(Vec::new(), Size { w: 40, h: 16 });
    let body = c.body();
    let rows = body.iter().filter(|l| l.contains('[')).count();
    assert!(rows > 1, "the buttons wrap: {body:#?}");
    c.key(Key::Tab);
    assert_eq!(c.focused(), Some(("[1 do that]".to_string(), false)));
    let outs = c.key(Key::Enter);
    let (_, op) = c.send(outs);
    assert_eq!(op, answer("1"));
}

/// Coach 3: with no button focused, a digit or n is typed: a message may start with either.
/// The same with a plain card's or the bar's button focused.
#[test]
fn a_digit_without_focus_is_typed() {
    let mut c = choosing(Vec::new());
    assert!(c.typed("2 more").is_empty());
    assert_eq!(c.input(), "› 2 more");
    c.key(Key::Esc);
    assert!(c.typed("n").is_empty());
    assert_eq!(c.input(), "› n");
    c.key(Key::Esc);
    c.bar(&["/brief"]);
    c.key(Key::Tab);
    c.key(Key::BackTab);
    assert_eq!(c.focused(), Some(("[/brief]".to_string(), true)));
    assert!(c.key(Key::Char('1')).is_empty());
    assert_eq!(c.input(), "› 1");
}

/// Review focus 5: once a card is pressed, its buttons go until the topic shows the answer,
/// so a second key sends nothing; nor does a key on a card answered elsewhere meanwhile.
#[test]
fn a_key_on_a_pressed_card_sends_nothing() {
    use moa_core::model::{SuggestionId, SuggestionStatus};
    let mut c = choosing(Vec::new());
    c.key(Key::Tab);
    let outs = c.key(Key::Char('1'));
    let (tag, op) = c.send(outs);
    assert_eq!(op, answer("1"));
    assert!(c.key(Key::Char('2')).is_empty());
    assert!(c.key(Key::Char('n')).is_empty());
    // Refused: the buttons come back, and the card can be answered again.
    c.reply(tag, Err("suggestion #12 is already closed".into()));
    c.key(Key::Esc);
    assert!(choice_buttons(&mut c));
    c.key(Key::Tab);
    assert!(c.focused().is_some());
    // Answered in another panel meanwhile: the focus goes with the buttons.
    let s = c.data.suggestions.get_mut(&SuggestionId(12)).unwrap();
    s.status = SuggestionStatus::Closed;
    s.result = Some("not now".into());
    c.data.touch();
    assert!(c.key(Key::Char('2')).is_empty());
    assert!(!choice_buttons(&mut c));
}

/// Coach 3: a click on a choice's button sends its line; its reply makes no card, as a
/// plain card's yes doesn't.
#[test]
fn a_click_on_a_choice_sends_its_line() {
    let mut c = choosing(Vec::new());
    let screen = c.screen();
    let (y, line) = screen
        .body
        .iter()
        .enumerate()
        .find(|(_, (l, _))| l.text().contains("[2 help me buy it]"))
        .map(|(y, (l, _))| (y, l.text()))
        .expect("the card's buttons are drawn");
    let col = line[..line.find("[2 help").unwrap()].chars().count();
    let b = screen.geometry.body;
    let at = Mouse::Click {
        x: b.x + u16::try_from(col).unwrap(),
        y: b.y + u16::try_from(y).unwrap(),
    };
    let handled = c.panel.mouse(at, &c.data, &c.ctx, SIZE);
    let (tag, op) = c.send(handled.out);
    assert_eq!(op, answer("2"));
    c.reply(tag, Ok(done("chose help me buy it")));
    let body = c.body();
    assert!(
        !body.iter().any(|l| l.contains("▸ /suggestion")),
        "{body:#?}"
    );
    assert!(!choice_buttons(&mut c), "{body:#?}");
}

// ---------- copying: a drag over rows, and /copy ----------

/// moa's reply with `lines`, one row each (Markdown hard breaks).
fn reply(id: i64, lines: &[&str]) -> FeedRow {
    row(id, "moa", &lines.join("\\\n"))
}

impl C {
    fn mouse(&mut self, m: Mouse) -> Vec<Out> {
        self.panel.mouse(m, &self.data, &self.ctx, self.size).out
    }

    /// The screen cell where `needle` starts in the feed.
    fn cell(&mut self, needle: &str) -> (u16, u16) {
        let screen = self.screen();
        let (y, line) = screen
            .body
            .iter()
            .enumerate()
            .find(|(_, (l, _))| l.text().contains(needle))
            .map(|(y, (l, _))| (y, l.text()))
            .unwrap_or_else(|| panic!("{needle} isn't drawn"));
        let col = line[..line.find(needle).unwrap()].chars().count();
        let b = screen.geometry.body;
        (
            b.x + u16::try_from(col).unwrap(),
            b.y + u16::try_from(y).unwrap(),
        )
    }

    /// A press on `from`'s row, a drag over each of `over`'s rows, and the release on the
    /// last: what all of it emitted.
    fn drag(&mut self, from: &str, over: &[&str]) -> Vec<Out> {
        let (x, y) = self.cell(from);
        let mut outs = self.mouse(Mouse::Click { x, y });
        let mut at = (x, y);
        for to in over {
            at = self.cell(to);
            outs.extend(self.mouse(Mouse::Drag { x: at.0, y: at.1 }));
        }
        outs.extend(self.mouse(Mouse::Release { x: at.0, y: at.1 }));
        outs
    }

    /// The feed's marked rows, as text.
    fn marked(&mut self) -> Vec<String> {
        let screen = self.screen();
        screen
            .body
            .iter()
            .filter(|(_, m)| *m == Mark::Selected)
            .map(|(l, _)| text(l))
            .collect()
    }
}

/// A press, a drag and a release over three rows mark them and copy their text, once; the
/// footer says how many lines went. Back onto the first row, one line goes.
#[test]
fn a_drag_copies_the_rows_it_marks() {
    let mut c = C::new(vec![reply(1, &["row1", "row2", "row3"])], SIZE);
    let outs = c.drag("row1", &["row2", "row3"]);
    assert_eq!(outs, vec![Out::Copy("row1\nrow2\nrow3".into())]);
    assert_eq!(c.footer(), "copied 3 lines");
    assert_eq!(c.marked(), ["│ row1", "│ row2", "│ row3"]);

    let outs = c.drag("row1", &["row2", "row1"]);
    assert_eq!(outs, vec![Out::Copy("row1".into())]);
    assert_eq!(c.footer(), "copied 1 line");
    assert_eq!(c.marked(), ["│ row1"]);
}

/// A press and a release on one row, with no drag, is a plain click: nothing is copied or
/// marked.
#[test]
fn a_click_without_a_drag_copies_nothing() {
    let mut c = C::new(vec![reply(1, &["row1", "row2", "row3"])], SIZE);
    assert!(c.drag("row2", &[]).is_empty());
    assert!(c.marked().is_empty());
    assert!(!c.footer().starts_with("copied"));
}

/// A press on a button presses it, as before, and the drag after it selects nothing.
#[test]
fn a_press_on_a_button_selects_nothing() {
    let mut c = C::new(vec![reply(1, &["go `/brief` now", "row2", "row3"])], SIZE);
    let outs = c.drag("[/brief]", &["row2", "row3"]);
    let pressed = Op::ConsoleCommand {
        line: "/brief".into(),
    };
    assert_eq!(outs, vec![Out::Send(pressed)]);
    assert!(c.marked().is_empty());
}

/// A drag up copies the same text as the same rows dragged down.
#[test]
fn an_upward_drag_copies_the_same_rows() {
    let mut c = C::new(vec![reply(1, &["row1", "row2", "row3"])], SIZE);
    let outs = c.drag("row3", &["row2", "row1"]);
    assert_eq!(outs, vec![Out::Copy("row1\nrow2\nrow3".into())]);
    assert_eq!(c.marked(), ["│ row1", "│ row2", "│ row3"]);
}

/// A long line's wrapped rows join it with one space, never a newline.
#[test]
fn a_wrapped_row_joins_with_one_space() {
    let long = "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima \
                mike november oscar";
    let mut c = C::new(vec![reply(1, &["row1", long, "row3"])], SIZE);
    let (_, alpha) = c.cell("alpha");
    let (_, oscar) = c.cell("oscar");
    assert!(oscar > alpha, "the line wraps");
    let outs = c.drag("row1", &["row3"]);
    assert_eq!(outs, vec![Out::Copy(format!("row1\n{long}\nrow3"))]);
    assert_eq!(c.footer(), "copied 3 lines");
}

/// A row of buttons only is left out of the copy, though it is marked.
#[test]
fn a_row_of_buttons_is_left_out() {
    let mut c = C::new(vec![reply(1, &["row1", "`/brief` `/ls`", "row3"])], SIZE);
    let outs = c.drag("row1", &["[/brief]", "row3"]);
    assert_eq!(outs, vec![Out::Copy("row1\nrow3".into())]);
    assert_eq!(c.footer(), "copied 2 lines");
    assert_eq!(c.marked().len(), 3);
}

/// The marking stays after the copy, until a key, a click or the wheel.
#[test]
fn a_key_a_click_or_the_wheel_clears_the_marking() {
    let mut c = C::new(vec![reply(1, &["row1", "row2", "row3"])], SIZE);
    c.drag("row1", &["row3"]);
    assert_eq!(c.marked().len(), 3);
    c.key(Key::Right);
    assert!(c.marked().is_empty(), "a key");

    c.drag("row1", &["row3"]);
    let (x, y) = c.cell("row2");
    assert!(c.mouse(Mouse::Click { x, y }).is_empty());
    assert!(c.marked().is_empty(), "a click");
    assert!(c.mouse(Mouse::Release { x, y }).is_empty());

    c.drag("row1", &["row3"]);
    c.mouse(Mouse::WheelUp);
    assert!(c.marked().is_empty(), "the wheel");
}

/// The selection is held by row on screen: rows that arrive during the drag move the text
/// under it, and the copy is what is marked when the button comes up. Rows that go leave
/// nothing to copy, and nothing panics.
#[test]
fn a_selection_is_held_by_screen_row() {
    let mut c = C::new(notes(1..=12), SIZE);
    let (x, from) = c.cell("row 11");
    let (_, to) = c.cell("row 12");
    c.mouse(Mouse::Click { x, y: from });
    c.mouse(Mouse::Drag { x, y: to });
    c.add(notes(13..=14));
    let outs = c.mouse(Mouse::Release { x, y: to });
    assert_eq!(outs, vec![Out::Copy("· row 13\n· row 14".into())]);
    assert_eq!(c.marked(), ["│ · row 13", "│ · row 14"]);

    c.mouse(Mouse::Click { x, y: from });
    c.mouse(Mouse::Drag { x, y: to });
    c.data.feed.clear();
    c.data.touch();
    assert!(c.mouse(Mouse::Release { x, y: to }).is_empty());
    assert!(c.marked().is_empty());
}

/// `/copy` copies moa's last reply as moa wrote it, Markdown and all, and sends nothing;
/// `/copy 2` the one before. With no such reply, nothing is copied.
#[test]
fn copy_copies_moas_reply() {
    let first = "just **one**";
    let last = "two `/brief`\n\n- a";
    let rows = vec![
        row(1, "you", "hi"),
        row(2, "moa", first),
        row(3, "you", "again"),
        row(4, "moa", last),
        row(5, "system", "a note"),
    ];
    let mut c = C::new(rows, SIZE);
    c.typed("/copy");
    assert_eq!(c.key(Key::Enter), vec![Out::Copy(last.into())]);
    assert_eq!(c.footer(), "copied moa's reply (3 lines)");
    assert_eq!(c.input(), "› ask moa, or / for commands");

    c.typed("/copy 2");
    assert_eq!(c.key(Key::Enter), vec![Out::Copy(first.into())]);
    assert_eq!(c.footer(), "copied moa's reply (1 line)");

    c.typed("/copy 3");
    assert!(c.key(Key::Enter).is_empty());
    assert_eq!(c.footer(), "no reply to copy");

    let mut c = C::new(Vec::new(), SIZE);
    c.typed("/copy");
    assert!(c.key(Key::Enter).is_empty());
    assert_eq!(c.footer(), "no reply to copy");
}

/// While a request waits for y, a or n, `/copy` is typed, not an answer; Enter runs it here.
#[test]
fn copy_while_a_request_waits() {
    let mut c = C::new(
        vec![
            row(1, "moa", "the reply"),
            asking(2, "Write note.txt", &ALL),
        ],
        SIZE,
    );
    c.asking(&[2]);
    assert!(c.typed("/copy").is_empty());
    assert_eq!(c.input(), "› /copy");
    assert_eq!(c.key(Key::Enter), vec![Out::Copy("the reply".into())]);
}

/// A word wider than the line, broken mid-word to wrap, copies whole: no space where it
/// broke.
#[test]
fn a_broken_word_copies_whole() {
    let url = "https://example.com/a/very/long/path/that/goes/on/and/on/past/the/edge/of/the/\
               console/feed/index.html";
    let mut c = C::new(vec![reply(1, &["row1", url, "row3"])], SIZE);
    let (_, start) = c.cell("https://");
    let (_, end) = c.cell("index.html");
    assert!(end > start, "the word breaks");
    let outs = c.drag("row1", &["row3"]);
    assert_eq!(outs, vec![Out::Copy(format!("row1\n{url}\nrow3"))]);
    assert_eq!(c.footer(), "copied 3 lines");
}

/// A drag over rows with no text copies nothing and leaves no marking, not even one that
/// rows arriving later would light up.
#[test]
fn a_drag_that_copies_nothing_leaves_no_marking() {
    let mut c = C::new(vec![reply(1, &["row1"])], SIZE);
    let b = c.screen().geometry.body;
    let (x, y) = (b.x + 4, b.y + b.h - 3);
    assert!(c.mouse(Mouse::Click { x, y }).is_empty());
    assert!(c.mouse(Mouse::Drag { x, y: y + 2 }).is_empty());
    assert!(c.mouse(Mouse::Release { x, y: y + 2 }).is_empty());
    assert!(c.marked().is_empty());
    c.add(notes(2..=12));
    assert!(c.marked().is_empty());
}

/// Once the button is up, the marking goes when the feed scrolls, rows arriving at its
/// bottom included.
#[test]
fn the_marking_goes_when_the_feed_scrolls() {
    let mut c = C::new(notes(1..=12), SIZE);
    let outs = c.drag("row 11", &["row 12"]);
    assert_eq!(outs, vec![Out::Copy("· row 11\n· row 12".into())]);
    assert_eq!(c.marked().len(), 2);
    c.add(notes(13..=14));
    assert!(c.marked().is_empty());
}

/// One turn of moa's writes several rows (a text, a tool call, more text): `/copy` takes all
/// its text, joined as the turn's reply joins it; `/copy 2` the turn before. A turn whose
/// text is empty is no reply.
#[test]
fn copy_takes_a_whole_turns_reply() {
    let rows = vec![
        row(1, "you", "look"),
        row(2, "moa", "Looking."),
        row(3, "tool", "ls"),
        row(4, "moa", "Found it."),
        row(5, "you", "and?"),
        row(6, "moa", "a"),
        row(7, "tool", "ls"),
        row(8, "moa", "b"),
    ];
    let mut c = C::new(rows, SIZE);
    c.typed("/copy");
    assert_eq!(c.key(Key::Enter), vec![Out::Copy("a\n\nb".into())]);
    assert_eq!(c.footer(), "copied moa's reply (3 lines)");
    c.typed("/copy 2");
    assert_eq!(
        c.key(Key::Enter),
        vec![Out::Copy("Looking.\n\nFound it.".into())]
    );

    let mut c = C::new(vec![row(1, "you", "hi"), row(2, "moa", "")], SIZE);
    c.typed("/copy");
    assert!(c.key(Key::Enter).is_empty());
    assert_eq!(c.footer(), "no reply to copy");
}

/// Tall enough for moa's inbox: its strip, the head line and some feed.
const INBOX: Size = Size { w: 80, h: 24 };

impl C {
    /// The console as moa's inbox draws it: in a popup (`--once`), every session idle but
    /// `waiting`'s, which wait on you, and `asking`'s, which ask you something.
    fn inbox(rows: Vec<FeedRow>, waiting: &[u8], asking: &[u8]) -> C {
        let mut c = C::new(rows, INBOX);
        c.panel.set_popup(true);
        for (id, row) in c.data.sessions.iter_mut() {
            let n = (1..=11)
                .find(|n| session(*n) == *id)
                .expect("a fixture session");
            row.display_state = if waiting.contains(&n) {
                DisplayState::Waiting
            } else if asking.contains(&n) {
                DisplayState::Question
            } else {
                DisplayState::Idle
            };
        }
        c.data.touch();
        c.screen();
        c
    }

    fn heads(&mut self) -> Vec<String> {
        self.screen().head.iter().map(text).collect()
    }
}

/// Review focus 5: in moa's inbox Esc closes, even while moa thinks, and sends no cancel; a
/// draft is cleared by the first Esc, which keeps it open. Ctrl-c closes it too. The head
/// line says `/stop` cancels there. In the cockpit's console Esc while moa thinks still
/// cancels its turn.
#[test]
fn esc_closes_the_inbox_even_while_thinking() {
    let mut c = C::inbox(vec![row(1, "you", "go")], &[], &[]);
    c.phase("thinking");
    assert!(
        c.head().ends_with("thinking… /stop cancels"),
        "{}",
        c.head()
    );
    assert_eq!(c.key(Key::Esc), vec![Out::Close]);
    c.typed("next");
    assert!(c.key(Key::Esc).is_empty(), "the first Esc clears the draft");
    assert_eq!(c.input(), "› ask moa, or / for commands");
    assert_eq!(c.key(Key::Esc), vec![Out::Close]);
    assert_eq!(c.key(Key::Ctrl('c')), vec![Out::Close]);

    let mut cockpit = C::new(vec![row(1, "you", "go")], SIZE);
    cockpit.phase("thinking");
    assert!(cockpit.head().ends_with("thinking… Esc cancels"));
    assert_eq!(
        cockpit.key(Key::Esc),
        vec![Out::Send(Op::ConsoleCancel(NoParams))]
    );
}

/// moa's inbox draws, above its head line, a dim `needs you`, then a line for each session
/// waiting on you or asking you something, most urgent first, at most 5, then `N more`.
#[test]
fn the_inbox_strip_lists_what_needs_you() {
    let mut c = C::inbox(Vec::new(), &[1, 2, 3, 4, 5, 6, 7], &[]);
    let heads = c.heads();
    assert_eq!(heads[0], "needs you");
    let lines: Vec<&String> = heads.iter().filter(|l| l.contains("[↩ answer]")).collect();
    assert_eq!(lines.len(), 5, "{heads:#?}");
    assert_eq!(heads[6], "2 more");
    assert!(
        heads[7].starts_with("thread "),
        "the head line after it: {heads:#?}"
    );
    let head = &c.screen().head[0];
    assert_eq!(head.spans[0].tone, moa_view::line::Tone::Dim);

    // None waiting: no strip.
    let mut c = C::inbox(Vec::new(), &[], &[]);
    assert_eq!(c.heads().len(), 1, "{:#?}", c.heads());
    assert!(!c.head().contains("needs you"));

    // Only the popup: the cockpit's console has the tree beside it.
    let mut c = C::new(Vec::new(), INBOX);
    assert_eq!(c.heads().len(), 1);
}

/// A strip button jumps to its session: a click on the first (the most urgent: waiting
/// comes before asking) or Tab and Enter send its `/focus`, and the inbox closes once moa
/// says it went. A refused one keeps the inbox open, the refusal in its footer.
#[test]
fn a_strip_button_focuses_its_session_and_closes() {
    let focus = |n: u8| {
        Out::Send(Op::ConsoleCommand {
            line: format!("/focus {}", session(n)),
        })
    };
    let mut c = C::inbox(Vec::new(), &[5], &[3]);
    let screen = c.screen();
    let heads: Vec<String> = screen.head.iter().map(text).collect();
    assert!(heads[1].contains("[↩ answer]"), "{heads:#?}");
    let col = moa_view::text::width(&heads[1][..heads[1].find("[↩ answer]").unwrap()]);
    let head = screen.geometry.head.unwrap();
    let x = head.x + u16::try_from(col).unwrap();
    let outs = c.mouse(Mouse::Click { x, y: head.y + 1 });
    assert_eq!(outs, vec![focus(5)]);
    let (tag, _) = c.send(outs);
    assert_eq!(
        c.panel.replied(tag, Ok(done("went to it"))),
        Some(Out::Close)
    );

    let mut c = C::inbox(Vec::new(), &[5], &[3]);
    assert!(c.key(Key::Tab).is_empty());
    assert_eq!(c.key(Key::Enter), vec![focus(5)]);

    let mut c = C::inbox(Vec::new(), &[5], &[3]);
    assert!(c.key(Key::Tab).is_empty());
    assert!(c.key(Key::Tab).is_empty());
    let outs = c.key(Key::Enter);
    assert_eq!(outs, vec![focus(3)]);
    let (tag, _) = c.send(outs);
    let refused = Err("no session matches".to_string());
    assert_eq!(c.panel.replied(tag, refused), None, "it stays open");
    assert_eq!(c.footer(), "no session matches");
}

/// Any `/focus` sent from moa's inbox closes it once it went, a feed's or one typed as well
/// as the strip's; in the cockpit's console it closes nothing.
#[test]
fn any_focus_from_the_inbox_closes_it() {
    for popup in [true, false] {
        let mut c = C::inbox(Vec::new(), &[], &[]);
        c.panel.set_popup(popup);
        c.typed("/focus Kite");
        let outs = c.key(Key::Enter);
        let (tag, op) = c.send(outs);
        assert_eq!(
            op,
            Op::ConsoleCommand {
                line: "/focus Kite".into()
            }
        );
        let closes = c.panel.replied(tag, Ok(done("went to Kite")));
        assert_eq!(closes, popup.then_some(Out::Close), "popup: {popup}");
    }
}

impl C {
    /// The keep-awake switch asks (the status topic's `caffeinate` row).
    fn ask_caffeinate(&mut self) {
        self.data.caffeinate = CaffeinateView {
            on: false,
            asking: true,
            available: true,
        };
        self.data.touch();
    }
}

const ASKS: &str = "keep the machine awake while agents work? [☕ keep awake] [not now]";

fn command(line: &str) -> Out {
    Out::Send(Op::ConsoleCommand { line: line.into() })
}

/// While the keep-awake switch asks, moa's inbox's strip starts with the question and its
/// two buttons, above the sessions: Tab reaches them first, and each sends its command, as
/// a click does.
#[test]
fn the_strip_asks_while_asking() {
    let mut c = C::inbox(Vec::new(), &[5], &[]);
    c.ask_caffeinate();
    let heads = c.heads();
    assert_eq!(heads[0], ASKS, "{heads:#?}");
    assert_eq!(heads[1], "needs you");
    assert!(heads[2].contains("[↩ answer]"), "{heads:#?}");

    let focus = format!("/focus {}", session(5));
    for (tabs, line) in [
        (1, "/caffeinate on"),
        (2, "/caffeinate no"),
        (3, &focus[..]),
    ] {
        let mut c = C::inbox(Vec::new(), &[5], &[]);
        c.ask_caffeinate();
        for _ in 0..tabs {
            assert!(c.key(Key::Tab).is_empty());
        }
        assert_eq!(c.key(Key::Enter), vec![command(line)], "{tabs} tabs");
    }

    let mut c = C::inbox(Vec::new(), &[5], &[]);
    c.ask_caffeinate();
    let screen = c.screen();
    let head = screen.geometry.head.unwrap();
    for (label, line) in [
        ("[☕ keep awake]", "/caffeinate on"),
        ("[not now]", "/caffeinate no"),
    ] {
        let col = moa_view::text::width(&ASKS[..ASKS.find(label).unwrap()]);
        let x = head.x + u16::try_from(col).unwrap();
        assert_eq!(c.mouse(Mouse::Click { x, y: head.y }), vec![command(line)]);
    }
}

/// The question shows with no session waiting on you, alone above the head line.
#[test]
fn the_strip_shows_the_question_with_no_session_waiting() {
    let mut c = C::inbox(Vec::new(), &[], &[]);
    c.ask_caffeinate();
    let heads = c.heads();
    assert_eq!(heads.len(), 2, "{heads:#?}");
    assert_eq!(heads[0], ASKS);
    assert!(!heads.iter().any(|h| h == "needs you"), "{heads:#?}");
    assert!(heads[1].starts_with("thread "), "{heads:#?}");
}

/// No question while the switch doesn't ask: on, off or unavailable; nor in the cockpit's
/// console, which isn't the inbox.
#[test]
fn no_question_when_not_asking() {
    for view in [
        CaffeinateView {
            on: true,
            asking: false,
            available: true,
        },
        CaffeinateView::default(),
    ] {
        let mut c = C::inbox(Vec::new(), &[], &[]);
        c.data.caffeinate = view.clone();
        c.data.touch();
        assert_eq!(c.heads().len(), 1, "{:#?}", c.heads());
        let mut c = C::inbox(Vec::new(), &[5], &[]);
        c.data.caffeinate = view;
        c.data.touch();
        assert_eq!(c.heads()[0], "needs you");
    }
    let mut c = C::new(Vec::new(), INBOX);
    c.ask_caffeinate();
    assert_eq!(c.heads().len(), 1, "{:#?}", c.heads());
}

/// In a narrow popup the question's text gives way to its buttons, which stay whole; no
/// width panics.
#[test]
fn the_question_fits_a_narrow_popup() {
    let mut c = C::inbox(Vec::new(), &[5], &[]);
    c.size = Size { w: 30, h: 24 };
    c.ask_caffeinate();
    let heads = c.heads();
    let first = &heads[0];
    assert!(moa_view::text::width(first) <= 30, "{first}");
    assert!(first.ends_with(" [☕ keep awake] [not now]"), "{first}");
    assert!(first.starts_with("k…"), "the text gives way: {first}");
    assert!(c.key(Key::Tab).is_empty());
    assert_eq!(c.key(Key::Enter), vec![command("/caffeinate on")]);

    let (mut data, ctx) = lantern();
    data.caffeinate.asking = true;
    for w in 0..=30 {
        let mut buttons = Vec::new();
        let lines = moa_view::views::console::strip(&data, &ctx, &mut buttons, w);
        for line in &lines {
            assert!(moa_view::text::width(&line.text()) <= usize::from(w), "{w}");
        }
    }
}
