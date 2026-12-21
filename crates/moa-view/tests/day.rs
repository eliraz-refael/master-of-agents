//! The day popup on the Lantern fixture: what a draft, an accepted plan and a change show,
//! the swaps and the parked offer that stay in the popup until Enter, the one request Enter
//! sends and what its reply does, and the states with no draft.

use jiff::ToSpan;
use moa_core::day::{DayRow, DayState};
use moa_core::model::{Draft, TaskId, TaskStatus};
use moa_core::op::{Done, Op};
use moa_core::panel::View;
use moa_core::publish::Topic;
use moa_view::ctx::Ctx;
use moa_view::data::Data;
use moa_view::fixture::{accepted, drafted, lantern};
use moa_view::geometry::Size;
use moa_view::keys::Key;
use moa_view::line::{Line, Tone};
use moa_view::panel::{Out, Panel, Screen};
use moa_view::text;
use serde_json::{Value, json};

const SIZE: Size = Size { w: 80, h: 24 };

const DRAFT_HINT: &str = "↵ start the day · 1-3 swap · a parked · n no plan today · esc later";
const ACCEPTED_HINT: &str = "↵ apply · 1-3 swap · a parked · esc close";
const ASK_HINT: &str = "↵ ask moa for one · esc close";
const CLOSE_ONLY: &str = "esc close";
const REDRAFTED: &str = "moa redrafted the plan; your swaps were dropped";
const PARKED_ASK: &str = "Room for one parked thing?";

struct T {
    panel: Panel,
    data: Data,
    ctx: Ctx,
    size: Size,
    /// The tag the last op sent went out under.
    tag: u64,
}

impl T {
    /// The popup over today's draft.
    fn new() -> T {
        let (mut data, ctx) = lantern();
        drafted(&mut data, &ctx);
        T::with(data, ctx)
    }

    /// The popup over an accepted plan.
    fn accepted() -> T {
        let (mut data, ctx) = lantern();
        accepted(&mut data, &ctx);
        T::with(data, ctx)
    }

    /// The popup with no draft: the row says `state`, with no plan.
    fn none(state: DayState) -> T {
        let (mut data, ctx) = lantern();
        data.day = Some(DayRow {
            day: ctx.today,
            state,
            change: false,
            plan: None,
        });
        data.touch();
        T::with(data, ctx)
    }

    /// The popup as `moa panel day --once` draws it.
    fn with(data: Data, ctx: Ctx) -> T {
        let mut panel = Panel::new(View::Day);
        panel.set_popup(true);
        panel.screen(&data, &ctx, SIZE);
        T {
            panel,
            data,
            ctx,
            size: SIZE,
            tag: 0,
        }
    }

    fn key(&mut self, k: Key) -> Vec<Out> {
        let outs = self.panel.key(k, &self.data, &self.ctx, self.size);
        for _ in outs.iter().filter(|o| matches!(o, Out::Send(_))) {
            self.tag += 1;
            self.panel.sent(self.tag);
        }
        outs
    }

    fn press(&mut self, c: char) {
        assert_eq!(self.key(Key::Char(c)), Vec::new(), "{c:?}");
    }

    /// The request Enter sends now, if it sends one.
    fn sent(&mut self) -> Option<Op> {
        match self.key(Key::Enter).as_slice() {
            [Out::Send(op)] => Some(op.clone()),
            [] => None,
            other => panic!("one request or none, got {other:?}"),
        }
    }

    fn replied(&mut self, result: Result<Done, String>) -> Option<Out> {
        self.panel.replied(self.tag, result)
    }

    fn ok(&mut self) -> Option<Out> {
        self.replied(Ok(Done {
            text: String::new(),
            data: Value::Null,
        }))
    }

    fn screen(&mut self) -> Screen {
        self.panel.screen(&self.data, &self.ctx, self.size)
    }

    fn lines(&mut self) -> Vec<Line> {
        self.screen().body.into_iter().map(|(l, _)| l).collect()
    }

    fn body(&mut self) -> Vec<String> {
        self.lines().iter().map(Line::text).collect()
    }

    fn footer(&mut self) -> String {
        self.screen().footer.text
    }

    /// The chip on the line holding `words`.
    fn chip(&mut self, words: &str) -> Option<String> {
        let line = self
            .lines()
            .into_iter()
            .find(|l| l.text().contains(words))?;
        line.chip.map(|c| c.text)
    }

    /// The row, changed by `f`, as a snapshot or a patch brings it.
    fn row(&mut self, f: impl FnOnce(&mut DayRow)) {
        f(self.data.day.as_mut().expect("a day row"));
        self.data.touch();
    }

    /// The draft the row holds (its change, once accepted).
    fn draft(&mut self, f: impl FnOnce(&mut Draft)) {
        self.row(|r| f(r.plan.as_mut().unwrap().draft.as_mut().unwrap()));
    }

    /// Task `id`, closed as the daemon would publish it.
    fn close(&mut self, id: i64) {
        let mut row = serde_json::to_value(&self.data.tasks[&TaskId(id)]).unwrap();
        row["key"] = json!(id.to_string());
        row["status"] = json!("done");
        self.data.upsert(Topic::Tasks, vec![row]);
    }
}

fn texts(lines: &[Line]) -> Vec<String> {
    lines.iter().map(Line::text).collect()
}

#[test]
fn a_draft_shows_its_lines_reasons_and_the_parked_offer() {
    let mut t = T::new();
    assert_eq!(
        t.body(),
        [
            "moa's draft:",
            " 1 Fix the login loop  it loops on login",
            " 2 Pick a cover        the printer needs it",
            " 3 Write the README    the agent is on it",
            "",
            PARKED_ASK,
            "   Kite: 20 min, ask for the print quote",
        ]
    );
    assert_eq!(t.chip("Kite: 20 min"), Some("a add".to_string()));
    assert_eq!(t.footer(), DRAFT_HINT);
    // The heading is bold in the head tone; the reasons are dim.
    let lines = t.lines();
    assert_eq!(lines[0].spans[0].tone, Tone::Head);
    assert!(lines[0].spans[0].bold);
    let reason = lines[1].spans.last().unwrap();
    assert_eq!(
        (reason.text.as_str(), reason.tone),
        ("it loops on login", Tone::Dim)
    );
}

#[test]
fn digits_swap_through_the_spares_then_nothing_then_back() {
    let mut t = T::new();
    t.press('2');
    assert!(
        t.body()[2].starts_with(" 2 Write the back-cover text"),
        "{:?}",
        t.body()
    );
    t.press('2');
    assert!(
        t.body()[2].starts_with(" 2 Wait for review"),
        "{:?}",
        t.body()
    );
    t.press('2');
    assert_eq!(t.body()[2], " 2 —");
    assert_eq!(t.lines()[2].spans[0].tone, Tone::Dim);
    t.press('2');
    assert!(t.body()[2].starts_with(" 2 Pick a cover"), "{:?}", t.body());
    // Slot 1 and 3 never changed.
    assert!(t.body()[1].starts_with(" 1 Fix the login loop"));
    assert!(t.body()[3].starts_with(" 3 Write the README"));
}

#[test]
fn a_spare_shown_elsewhere_is_skipped() {
    let mut t = T::new();
    t.press('1');
    assert!(
        t.body()[1].starts_with(" 1 Write the back-cover text"),
        "{:?}",
        t.body()
    );
    t.press('2');
    assert!(
        t.body()[2].starts_with(" 2 Wait for review"),
        "{:?}",
        t.body()
    );
}

#[test]
fn a_digit_past_the_lines_does_nothing() {
    let (mut data, ctx) = lantern();
    drafted(&mut data, &ctx);
    data.day
        .as_mut()
        .unwrap()
        .plan
        .as_mut()
        .unwrap()
        .draft
        .as_mut()
        .unwrap()
        .lines
        .truncate(1);
    data.touch();
    let mut t = T::with(data, ctx);
    let before = t.body();
    t.press('3');
    t.press('2');
    assert_eq!(t.body(), before);
}

#[test]
fn a_adds_the_offer_and_takes_it_back() {
    let mut t = T::new();
    t.press('a');
    assert_eq!(t.chip("Kite: 20 min"), Some("a take off".to_string()));
    assert_eq!(t.body()[6], "   ✓ Kite: 20 min, ask for the print quote");
    t.press('a');
    assert_eq!(t.chip("Kite: 20 min"), Some("a add".to_string()));
    assert_eq!(t.body()[6], "   Kite: 20 min, ask for the print quote");
}

#[test]
fn a_does_nothing_when_there_is_no_offer() {
    let mut t = T::new();
    t.draft(|d| d.offer = None);
    assert_eq!(t.body().len(), 4, "{:?}", t.body());
    assert_eq!(
        t.footer(),
        "↵ start the day · 1-3 swap · n no plan today · esc later"
    );
    t.press('a');
    t.press('2');
    assert_eq!(t.sent(), Some(op_accept(&t, &[1, 6, 2], false)));
}

fn op_accept(t: &T, lines: &[i64], offer: bool) -> Op {
    let seen = match &t.data.day.as_ref().unwrap().plan.as_ref().unwrap().draft {
        Some(d) => d.at.0,
        None => panic!("a draft"),
    };
    Op::PlanAccept {
        day: "2026-11-13".into(),
        seen,
        lines: lines.to_vec(),
        offer,
    }
}

#[test]
fn enter_sends_one_request_with_the_lines_as_shown() {
    let mut t = T::new();
    t.press('2');
    t.press('a');
    let want = Op::PlanAccept {
        day: "2026-11-13".into(),
        seen: t.ctx.now.0,
        lines: vec![1, 6, 2],
        offer: true,
    };
    assert_eq!(t.sent(), Some(want));
    // The request waits: another Enter, a swap or `n` send nothing, and only Esc closes.
    assert_eq!(t.sent(), None);
    t.press('2');
    t.press('n');
    assert_eq!(t.footer(), CLOSE_ONLY);
    assert_eq!(t.key(Key::Ctrl('g')), Vec::new());
    assert_eq!(t.ok(), Some(Out::Close));
}

#[test]
fn a_request_still_out_can_be_closed_with_esc() {
    let mut t = T::new();
    assert!(t.sent().is_some());
    assert_eq!(t.key(Key::Esc), vec![Out::Close]);
}

#[test]
fn a_reconnect_frees_a_waiting_popup() {
    let mut t = T::new();
    assert!(t.sent().is_some());
    // Waiting: only Esc does anything.
    assert_eq!(t.footer(), CLOSE_ONLY);
    assert!(t.key(Key::Enter).is_empty());
    // The link drops and comes back: no reply will come, and the popup takes keys again.
    t.panel.forget_replies();
    assert_eq!(t.footer(), DRAFT_HINT);
    assert!(t.sent().is_some());
}

#[test]
fn a_reply_to_slash_plan_leaves_the_popup_open() {
    let mut t = T::none(DayState::NoDraft);
    assert_eq!(
        t.key(Key::Enter),
        vec![Out::Send(Op::ConsoleCommand {
            line: "/plan".into()
        })]
    );
    // Asking moa is not the request that closes the popup: its `Ok` leaves it open.
    assert_eq!(t.ok(), None);
    assert_eq!(t.footer(), ASK_HINT);
    assert_eq!(t.body(), ["moa hasn't drafted today's plan yet."]);
}

#[test]
fn a_refusal_stays_open_says_why_and_takes_the_row_as_it_is() {
    let mut t = T::new();
    t.press('2');
    assert!(t.sent().is_some());
    let why = "moa changed the plan while it was open; look again";
    assert_eq!(t.replied(Err(why.to_string())), None);
    // The plan moa drafted since: the swaps are gone, the refusal stays, and Enter asks
    // again about the new draft.
    t.draft(|d| {
        d.at.0 += 1000;
        d.lines.reverse();
    });
    let body = t.body();
    assert_eq!(body[1], " 1 Write the README    the agent is on it");
    assert_eq!(body[2], " 2 Pick a cover        the printer needs it");
    assert_eq!(body[body.len() - 2..], ["", why]);
    assert_eq!(t.lines().last().unwrap().spans[0].tone, Tone::Warn);
    let want = Op::PlanAccept {
        day: "2026-11-13".into(),
        seen: t.ctx.now.0 + 1000,
        lines: vec![2, 4, 1],
        offer: false,
    };
    assert_eq!(t.sent(), Some(want));
}

#[test]
fn a_swap_clears_what_was_said() {
    let mut t = T::new();
    assert!(t.sent().is_some());
    assert_eq!(t.replied(Err("a plan has at most 3 lines".into())), None);
    assert!(t.body().last().unwrap().contains("at most 3"));
    t.press('1');
    assert!(
        !t.body().iter().any(|l| l.contains("at most 3")),
        "{:?}",
        t.body()
    );
}

#[test]
fn n_says_no_plan_today_and_ok_closes() {
    let mut t = T::new();
    t.press('2');
    assert_eq!(
        t.key(Key::Char('n')),
        vec![Out::Send(Op::PlanNone {
            day: "2026-11-13".into()
        })]
    );
    assert_eq!(t.sent(), None);
    assert_eq!(t.ok(), Some(Out::Close));
}

#[test]
fn an_accepted_plan_has_no_n() {
    let mut t = T::accepted();
    assert_eq!(t.key(Key::Char('n')), Vec::new());
    assert_eq!(t.footer(), ACCEPTED_HINT);
}

#[test]
fn esc_closes_and_sends_nothing() {
    for k in [Key::Esc, Key::Ctrl('g')] {
        let mut t = T::new();
        t.press('2');
        assert_eq!(t.key(k), vec![Out::Close]);
        assert!(t.panel.quits(k));
    }
    assert!(!T::new().panel.quits(Key::Char('q')));
}

#[test]
fn with_no_draft_or_none_today_enter_asks_moa() {
    for state in [DayState::NoDraft, DayState::NoneToday] {
        let mut t = T::none(state);
        assert_eq!(t.footer(), ASK_HINT, "{state:?}");
        let ask = Op::ConsoleCommand {
            line: "/plan".into(),
        };
        assert_eq!(t.key(Key::Enter), vec![Out::Send(ask.clone())], "{state:?}");
        // The popup stays; asking again asks again.
        assert_eq!(t.key(Key::Enter), vec![Out::Send(ask)], "{state:?}");
        assert_eq!(t.key(Key::Char('n')), Vec::new(), "{state:?}");
    }
    let mut t = T::none(DayState::NoDraft);
    assert_eq!(t.body(), ["moa hasn't drafted today's plan yet."]);
    let mut t = T::none(DayState::NoneToday);
    assert_eq!(t.body(), ["You said no plan today."]);
}

#[test]
fn drafting_says_so_and_enter_does_nothing() {
    let mut t = T::none(DayState::Drafting);
    assert_eq!(t.body(), ["moa is drafting your day…"]);
    assert_eq!(t.lines()[0].spans[0].tone, Tone::Dim);
    assert_eq!(t.footer(), CLOSE_ONLY);
    assert_eq!(t.sent(), None);
    assert_eq!(t.key(Key::Esc), vec![Out::Close]);
}

#[test]
fn no_row_yet_draws_nothing_and_enter_does_nothing() {
    let (data, ctx) = lantern();
    let mut t = T::with(data, ctx);
    assert_eq!(t.body(), Vec::<String>::new());
    assert_eq!(t.footer(), CLOSE_ONLY);
    assert_eq!(t.sent(), None);
}

#[test]
fn an_accepted_plan_shows_its_progress_and_a_change_is_headed_as_one() {
    let mut t = T::accepted();
    assert_eq!(
        t.body(),
        [
            "today:",
            " 1 Fix the login loop  it loops on login",
            " 2 Write the README    the agent is on it",
            " 3 —",
            "",
            PARKED_ASK,
            "   ✓ Kite: 20 min, ask for the print quote",
        ]
    );
    assert_eq!(t.chip("Kite: 20 min"), Some("a take off".to_string()));
    // Once task 1 is done it is ticked, and dim.
    t.close(1);
    let lines = t.lines();
    assert_eq!(lines[1].text(), " ✓ Fix the login loop");
    assert!(lines[1].spans.iter().all(|s| s.tone == Tone::Dim));

    // A change moa drafted since: its lines, headed as a change; Enter answers it.
    let mut t = T::accepted();
    let at = t.ctx.now.0 + 5000;
    t.row(|r| {
        r.change = true;
        let plan = r.plan.as_mut().unwrap();
        let mut change = plan.accepted.as_ref().unwrap().drafted.clone();
        change.at.0 = at;
        change.lines.truncate(2);
        change.lines.reverse();
        change.offer = None;
        plan.draft = Some(change);
    });
    let body = t.body();
    assert_eq!(
        body,
        [
            "moa's change:",
            " 1 Pick a cover        the printer needs it",
            " 2 Fix the login loop  it loops on login",
        ]
    );
    assert_eq!(t.footer(), "↵ apply · 1-3 swap · esc close");
    let want = Op::PlanAccept {
        day: "2026-11-13".into(),
        seen: at,
        lines: vec![4, 1],
        offer: false,
    };
    assert_eq!(t.sent(), Some(want));
}

#[test]
fn a_redraft_while_open_drops_the_swaps_and_says_so() {
    let mut t = T::new();
    t.press('2');
    t.draft(|d| {
        d.at.0 += 1000;
        d.lines.truncate(2);
    });
    let body = t.body();
    assert_eq!(body[2], " 2 Pick a cover        the printer needs it");
    assert_eq!(body[body.len() - 2..], ["", REDRAFTED]);
    assert_eq!(t.lines().last().unwrap().spans[0].tone, Tone::Warn);
    // The next swap clears it.
    t.press('2');
    assert!(!t.body().iter().any(|l| l == REDRAFTED), "a key clears it");
}

#[test]
fn a_redraft_with_no_swaps_says_nothing() {
    let mut t = T::new();
    t.draft(|d| {
        d.at.0 += 1000;
        d.lines.truncate(2);
    });
    let body = t.body();
    assert_eq!(body.len(), 6, "{body:?}");
    assert!(!body.iter().any(|l| l == REDRAFTED));
    assert_eq!(t.footer(), DRAFT_HINT);
}

#[test]
fn the_same_row_again_keeps_the_swaps() {
    let mut t = T::new();
    t.press('2');
    t.press('a');
    let before = t.body();
    // A reconnect's snapshot replaces the topic with the same row.
    t.data.day = t.data.day.clone();
    t.data.touch();
    assert_eq!(t.body(), before);
    assert_eq!(t.sent(), Some(op_accept(&t, &[1, 6, 2], true)));
}

#[test]
fn a_row_from_yesterday_is_no_draft() {
    let mut t = T::new();
    t.row(|r| r.day = r.day.checked_sub(1.day()).unwrap());
    assert_eq!(t.body(), ["moa hasn't drafted today's plan yet."]);
    assert_eq!(t.footer(), ASK_HINT);
    assert_eq!(
        t.key(Key::Enter),
        vec![Out::Send(Op::ConsoleCommand {
            line: "/plan".into()
        })]
    );
}

#[test]
fn a_closed_or_missing_task_shows_ticked() {
    let mut t = T::new();
    t.close(4);
    t.draft(|d| {
        d.at.0 += 1;
        d.lines[2].task = TaskId(99);
    });
    let lines = t.lines();
    assert_eq!(lines[2].text(), " ✓ Pick a cover");
    assert_eq!(lines[3].text(), " ✓ #99");
    for line in &lines[2..4] {
        assert!(line.spans.iter().all(|s| s.tone == Tone::Dim), "{line:?}");
    }
    // They still go in the request as shown.
    assert_eq!(t.sent(), Some(op_accept(&t, &[1, 4, 99], false)));
}

/// Lines of the popup at a body `cells` wide, with a CJK title and reason.
fn at_width(cells: u16) -> (T, Vec<Line>) {
    let (mut data, ctx) = lantern();
    drafted(&mut data, &ctx);
    let mut row = serde_json::to_value(&data.tasks[&TaskId(1)]).unwrap();
    row["key"] = json!("1");
    row["title"] = json!("設計レビューを終わらせる設計レビューを終わらせる");
    data.upsert(Topic::Tasks, vec![row]);
    let mut t = T::with(data, ctx);
    t.draft(|d| d.lines[0].reason = "設計レビューの前に直す設計レビューの前に直す".into());
    t.row(|r| {
        r.plan
            .as_mut()
            .unwrap()
            .draft
            .as_mut()
            .unwrap()
            .offer
            .as_mut()
            .unwrap()
            .step = "設計レビューの前に電話する設計レビュー".into()
    });
    t.press('a');
    t.size = Size {
        w: cells + 2,
        h: 40,
    };
    let screen = t.screen();
    assert_eq!(screen.geometry.body.w, cells);
    let lines = screen.body.into_iter().map(|(l, _)| l).collect();
    (t, lines)
}

#[test]
fn nothing_is_cut_or_red_at_narrow_widths() {
    for cells in [20u16, 40] {
        let (_, lines) = at_width(cells);
        assert!(lines.len() >= 6, "{:?}", texts(&lines));
        for line in &lines {
            let w = text::width(&line.text());
            assert!(
                w <= usize::from(cells),
                "{cells}: {w} cells: {:?}",
                line.text()
            );
            for span in line.spans.iter().chain(&line.chip) {
                assert!(
                    !matches!(span.tone, Tone::Fail | Tone::P0 | Tone::Late),
                    "{span:?}"
                );
            }
        }
    }
    // Under 40 cells a reason goes on lines of its own, indented four, whole.
    let (_, lines) = at_width(20);
    let body = texts(&lines);
    assert!(body[1].starts_with(" 1 設計レビュー"), "{body:?}");
    let reason: String = body[2..]
        .iter()
        .take_while(|l| l.starts_with("    "))
        .map(|l| l.trim())
        .collect();
    assert_eq!(reason, "設計レビューの前に直す設計レビューの前に直す");
}

/// Where the reason on `line` starts, in display cells; `None` for a line with no reason.
fn reason_column(line: &Line) -> Option<usize> {
    let at = line
        .spans
        .iter()
        .position(|s| s.tone == Tone::Dim && !s.text.trim().is_empty())?;
    Some(text::spans_width(&line.spans[..at]))
}

#[test]
fn the_reasons_line_up_in_a_column() {
    // At 80 cells every reason starts in one column, after the widest head and two spaces.
    let mut t = T::new();
    let lines = t.lines();
    let cols: Vec<_> = lines[1..4].iter().map(reason_column).collect();
    assert_eq!(cols, [Some(21 + 2); 3], "{:?}", texts(&lines));
    for line in &lines[1..4] {
        let reason = line.spans.last().unwrap();
        assert_eq!(text::width(&line.text()) - text::width(&reason.text), 23);
    }

    // One much longer title is cut at the cap (half the 78-cell body), and the reasons keep 16.
    let (mut data, ctx) = lantern();
    drafted(&mut data, &ctx);
    let mut row = serde_json::to_value(&data.tasks[&TaskId(4)]).unwrap();
    row["key"] = json!("4");
    row["title"] = json!("Pick a cover for the paperback and a second one for the e-book edition");
    data.upsert(Topic::Tasks, vec![row]);
    let mut t = T::with(data, ctx);
    let lines = t.lines();
    let cols: Vec<_> = lines[1..4].iter().map(reason_column).collect();
    assert_eq!(cols, [Some(41); 3], "{:?}", texts(&lines));
    for line in &lines[1..4] {
        let reason = line.spans.last().unwrap();
        assert!(text::width(&reason.text) >= 16, "{reason:?}");
    }
    assert!(
        lines[2]
            .text()
            .starts_with(" 2 Pick a cover for the paperback")
    );

    // A CJK title counts double: the column still lines up by display width.
    let (mut data, ctx) = lantern();
    drafted(&mut data, &ctx);
    let mut row = serde_json::to_value(&data.tasks[&TaskId(1)]).unwrap();
    row["key"] = json!("1");
    row["title"] = json!("設計レビューを終わらせる");
    data.upsert(Topic::Tasks, vec![row]);
    let mut t = T::with(data, ctx);
    let lines = t.lines();
    // ` 1 ` is 3 cells and the title 24.
    let cols: Vec<_> = lines[1..4].iter().map(reason_column).collect();
    assert_eq!(cols, [Some(27 + 2); 3], "{:?}", texts(&lines));
}

// ---------- a change that keeps the offer, lines taken off, and tasks that arrive late ----------

/// The accepted popup's data with task `id` no longer marked for today (the plan panel's `o`).
fn unmark(data: &mut Data, id: i64) {
    data.tasks.get_mut(&TaskId(id)).expect("a task").today = None;
    data.touch();
}

/// What Enter sends over the accepted plan the fixture made (its draft's moment is `now`).
fn op_apply(t: &T, lines: &[i64], offer: bool) -> Op {
    Op::PlanAccept {
        day: "2026-11-13".into(),
        seen: t.ctx.now.0,
        lines: lines.to_vec(),
        offer,
    }
}

#[test]
fn a_change_that_keeps_the_offer_starts_it_ticked() {
    let change = |t: &mut T, offer: Option<(i64, &str)>| {
        let at = t.ctx.now.0 + 5000;
        t.row(|r| {
            r.change = true;
            let plan = r.plan.as_mut().unwrap();
            let mut change = plan.accepted.as_ref().unwrap().drafted.clone();
            change.at.0 = at;
            change.lines.truncate(2);
            change.offer = offer.map(|(task, step)| moa_core::model::Offer {
                task: TaskId(task),
                step: step.into(),
            });
            plan.draft = Some(change);
        });
    };
    // The same task offered again: it stays added, with no `a`.
    let mut t = T::accepted();
    change(&mut t, Some((5, "ask for the print quote, again")));
    assert_eq!(t.chip("print quote, again"), Some("a take off".to_string()));
    assert_eq!(t.sent(), Some(op_accept(&t, &[1, 4], true)));

    // Another task offered: a different thing, not added until the user says so.
    let mut t = T::accepted();
    change(&mut t, Some((3, "check the review")));
    assert_eq!(t.chip("check the review"), Some("a add".to_string()));
    assert_eq!(t.sent(), Some(op_accept(&t, &[1, 4], false)));

    // No offer in the change: nothing to add.
    let mut t = T::accepted();
    change(&mut t, None);
    assert_eq!(t.sent(), Some(op_accept(&t, &[1, 4], false)));
}

#[test]
fn a_line_taken_off_today_stays_off() {
    // Task 2 was taken off today since the plan was accepted: its slot is empty.
    let (mut data, ctx) = lantern();
    accepted(&mut data, &ctx);
    unmark(&mut data, 2);
    let mut t = T::with(data, ctx);
    assert_eq!(t.body()[2], " 2 —");
    assert_eq!(t.body()[1], " 1 Fix the login loop  it loops on login");
    assert_eq!(t.sent(), Some(op_apply(&t, &[1], true)));

    // A line whose task is closed still shows ticked and is still sent.
    let (mut data, ctx) = lantern();
    accepted(&mut data, &ctx);
    data.tasks.get_mut(&TaskId(2)).unwrap().status = TaskStatus::Done;
    unmark(&mut data, 2);
    let mut t = T::with(data, ctx);
    assert_eq!(t.body()[2], " ✓ Write the README");
    assert_eq!(t.sent(), Some(op_apply(&t, &[1, 2], true)));

    // The parked step taken off: the offer starts unticked.
    let (mut data, ctx) = lantern();
    accepted(&mut data, &ctx);
    unmark(&mut data, 9);
    let mut t = T::with(data, ctx);
    assert_eq!(t.chip("Kite: 20 min"), Some("a add".to_string()));
    assert_eq!(t.sent(), Some(op_apply(&t, &[1, 2], false)));
}

#[test]
fn slots_follow_tasks_that_arrive_after_the_row() {
    let (mut data, ctx) = lantern();
    accepted(&mut data, &ctx);
    let mut tasks = std::mem::take(&mut data.tasks);
    data.touch();
    let mut t = T::with(data, ctx);
    // The row came first: the slots are the plan's lines, with no tasks to say otherwise.
    assert_eq!(t.sent(), Some(op_apply(&t, &[1, 2], true)));
    t.panel.forget_replies();

    // The tasks arrive, task 2 and the parked step no longer marked today.
    for id in [2, 9] {
        tasks.get_mut(&TaskId(id)).unwrap().today = None;
    }
    t.data.tasks = tasks;
    t.data.touch();
    assert_eq!(t.body()[2], " 2 —");
    assert_eq!(t.chip("Kite: 20 min"), Some("a add".to_string()));
    assert_eq!(t.sent(), Some(op_apply(&t, &[1], false)));
}
