//! The plan panel's day face on the Lantern fixture: at most three driven lines, the parked
//! one, the dim pile, the state lines, the keys on them, and Tab to the big picture.

use moa_core::day::{DayRow, DayState};
use moa_core::model::{TaskId, TaskStatus};
use moa_core::op::{Op, TaskSet};
use moa_core::panel::View;
use moa_view::ctx::Ctx;
use moa_view::data::Data;
use moa_view::fixture::{accepted, drafted, lantern, session};
use moa_view::geometry::Size;
use moa_view::keys::{Key, hint};
use moa_view::line::{Item, Line, Tone, debug_lines};
use moa_view::panel::{Out, Panel};
use moa_view::text;
use moa_view::views::{Face, ViewUi, today};

const SIZE: Size = Size { w: 80, h: 30 };

const DAY_HINT: &str = "⏎ go · d done · o off today · p plan · n/N new · tab big picture";

fn build(data: &Data, ctx: &Ctx, width: u16) -> Vec<Line> {
    today::build(data, ctx, &ViewUi::default(), width)
}

fn texts(lines: &[Line]) -> Vec<String> {
    lines.iter().map(Line::text).collect()
}

fn tone(line: &Line) -> (Tone, bool) {
    (line.spans[0].tone, line.spans[0].bold)
}

fn accepted_fixture() -> (Data, Ctx) {
    let (mut data, ctx) = lantern();
    accepted(&mut data, &ctx);
    (data, ctx)
}

/// The day row says `state`, with no plan.
fn row(data: &mut Data, ctx: &Ctx, state: DayState) {
    data.day = Some(DayRow {
        day: ctx.today,
        state,
        change: false,
        plan: None,
    });
    data.touch();
}

fn mark_today(data: &mut Data, ctx: &Ctx, ids: &[i64]) {
    for id in ids {
        data.tasks.get_mut(&TaskId(*id)).expect("a task").today = Some(ctx.today);
    }
    data.touch();
}

fn title(data: &Data, ctx: &Ctx) -> String {
    today::title(data, ctx)
}

struct T {
    panel: Panel,
    data: Data,
    ctx: Ctx,
}

impl T {
    fn new(data: Data, ctx: Ctx) -> T {
        let mut panel = Panel::new(View::Plan);
        panel.screen(&data, &ctx, SIZE);
        T { panel, data, ctx }
    }

    fn on(data: Data, ctx: Ctx, item: Item) -> T {
        let mut t = T::new(data, ctx);
        assert!(t.panel.select(&item), "{item:?} isn't listed");
        t
    }

    fn key(&mut self, k: Key) -> Vec<Out> {
        self.panel.key(k, &self.data, &self.ctx, SIZE)
    }

    fn char(&mut self, c: char) -> Vec<Out> {
        self.key(Key::Char(c))
    }

    fn footer(&mut self) -> String {
        self.panel.screen(&self.data, &self.ctx, SIZE).footer.text
    }

    fn title(&mut self) -> Option<String> {
        self.panel.screen(&self.data, &self.ctx, SIZE).title
    }

    fn body(&mut self) -> Vec<Line> {
        let screen = self.panel.screen(&self.data, &self.ctx, SIZE);
        screen.body.into_iter().map(|(l, _)| l).collect()
    }
}

fn send(op: Op) -> Vec<Out> {
    vec![Out::Send(op)]
}

fn focus(n: u8) -> Vec<Out> {
    send(Op::SessionFocus {
        q: session(n).to_string(),
    })
}

fn popup() -> Vec<Out> {
    vec![Out::Popup {
        view: View::Day,
        project: None,
    }]
}

#[test]
fn day_model() {
    let (data, ctx) = accepted_fixture();
    insta::assert_snapshot!("day_model", debug_lines(&build(&data, &ctx, 80)));
}

#[test]
fn an_accepted_day_lists_its_lines_the_parked_step_and_the_pile() {
    let (data, ctx) = accepted_fixture();
    let lines = build(&data, &ctx, 80);
    assert_eq!(
        texts(&lines),
        [
            "▸ Fix the login loop",
            "  Fix login · needs you",
            "◦ Write the README",
            "  Rust scaffold · working",
            "◦ ask for the print quote",
            "  Kite",
            "parked 4",
        ]
    );
    // The glyph of a line whose session needs you is a warning; the title is plain text.
    assert_eq!(
        (lines[0].spans[0].tone, lines[0].spans[1].tone),
        (Tone::Warn, Tone::Text)
    );
    assert_eq!(lines[2].spans[0].tone, Tone::Text);
    assert_eq!(tone(&lines[1]), (Tone::Dim, false));
    assert_eq!(tone(&lines[6]), (Tone::Dim, false));
    // The lines select; their second line and the pile don't.
    assert_eq!(lines[0].item, Some(Item::Task(TaskId(1))));
    assert_eq!(lines[4].item, Some(Item::Task(TaskId(9))));
    assert!(lines[1].more && !lines[1].selectable());
    assert!(lines[6].item.is_none());
    // Two lines and the parked one.
    assert_eq!(title(&data, &ctx), "☀ today · Fri 13 Nov · 0/3");
    // Which day is today changes at midnight.
    let midnight = moa_core::time::start_of_next_day(ctx.today, &ctx.tz);
    assert!(lines.iter().all(|l| l.changes_at == Some(midnight)));

    // With task 1 unlinked its second line is its project.
    let (mut data, ctx) = accepted_fixture();
    data.tasks.get_mut(&TaskId(1)).unwrap().session_id = None;
    data.touch();
    let lines = build(&data, &ctx, 80);
    assert_eq!(texts(&lines)[..2], ["◦ Fix the login loop", "  Lantern"]);
}

#[test]
fn each_state_says_so() {
    let (data, ctx) = lantern();
    // No row at all, and a row with no draft: no plan yet, with task 1 marked by hand below.
    let says_none = [
        "no plan yet",
        "⏎ asks moa for one",
        "◦ Fix the login loop",
        "  Lantern",
        "parked 6",
    ];
    let lines = build(&data, &ctx, 80);
    assert_eq!(texts(&lines), says_none);
    assert_eq!(tone(&lines[0]), (Tone::Text, false));
    assert_eq!(tone(&lines[1]), (Tone::Dim, false));
    assert_eq!(lines[0].item, Some(Item::Day));
    assert_eq!(title(&data, &ctx), "☀ today · Fri 13 Nov");
    let mut with_row = data.clone();
    row(&mut with_row, &ctx, DayState::NoDraft);
    assert_eq!(texts(&build(&with_row, &ctx, 80)), says_none);

    let mut drafting = data.clone();
    row(&mut drafting, &ctx, DayState::Drafting);
    let lines = build(&drafting, &ctx, 80);
    assert_eq!(lines[0].text(), "moa is drafting your day…");
    assert_eq!(tone(&lines[0]), (Tone::Dim, false));
    assert_eq!(lines[0].item, Some(Item::Day));
    assert_eq!(lines[1].text(), "◦ Fix the login loop");

    // Ready: the draft's own lines aren't listed, the one task marked by hand is.
    let mut ready = data.clone();
    drafted(&mut ready, &ctx);
    let lines = build(&ready, &ctx, 80);
    assert_eq!(
        texts(&lines)[..3],
        [
            "☀ moa drafted your day",
            "⏎ or p opens it",
            "◦ Fix the login loop"
        ]
    );
    assert_eq!(tone(&lines[0]), (Tone::Ok, true));
    assert_eq!(tone(&lines[1]), (Tone::Dim, false));
    assert_eq!(lines[0].item, Some(Item::Day));
    assert!(lines[1].more);
    assert_eq!(title(&ready, &ctx), "☀ today · Fri 13 Nov");

    let mut none = data.clone();
    row(&mut none, &ctx, DayState::NoneToday);
    let lines = build(&none, &ctx, 80);
    assert_eq!(lines[0].text(), "no plan today");
    assert_eq!(tone(&lines[0]), (Tone::Dim, false));
    assert_eq!(lines[0].item, Some(Item::Day));

    // A change ready comes after the lines.
    let (mut changed, ctx) = accepted_fixture();
    changed.day.as_mut().unwrap().change = true;
    changed.touch();
    let lines = build(&changed, &ctx, 80);
    assert_eq!(
        texts(&lines)[5..],
        [
            "  Kite",
            "☀ moa has a change ready",
            "⏎ or p opens it",
            "parked 4"
        ]
    );
    assert_eq!(tone(&lines[6]), (Tone::Ok, true));
    assert_eq!(tone(&lines[7]), (Tone::Dim, false));
    assert_eq!(lines[6].item, Some(Item::Day));

    // An accepted plan with nothing on it.
    let (mut empty, ctx) = accepted_fixture();
    empty.tasks.clear();
    empty.touch();
    let lines = build(&empty, &ctx, 80);
    assert_eq!(texts(&lines), ["nothing on today's plan"]);
    assert_eq!(tone(&lines[0]), (Tone::Dim, false));
    assert_eq!(lines[0].item, Some(Item::Day));
    assert_eq!(title(&empty, &ctx), "☀ today · Fri 13 Nov · 0/0");
}

#[test]
fn more_than_three_marked_by_hand_is_three_and_more() {
    let (mut data, ctx) = lantern();
    mark_today(&mut data, &ctx, &[2, 3, 4, 5, 6]);
    let lines = build(&data, &ctx, 80);
    let tasks: Vec<_> = lines.iter().filter_map(|l| l.item.clone()).collect();
    assert_eq!(
        tasks,
        [
            Item::Day,
            Item::Task(TaskId(1)),
            Item::Task(TaskId(2)),
            Item::Task(TaskId(3))
        ]
    );
    let more = lines.iter().find(|l| l.text() == "+3 more").expect("more");
    assert_eq!(tone(more), (Tone::Dim, false));
    assert!(more.item.is_none());
    // Task 8 is the only open one left out.
    assert_eq!(lines.last().unwrap().text(), "parked 1");
    // Marked by hand, no plan: no tally in the title.
    assert_eq!(title(&data, &ctx), "☀ today · Fri 13 Nov");

    // On an accepted plan, the tally counts the lines behind `+N more` too.
    let (mut data, ctx) = accepted_fixture();
    mark_today(&mut data, &ctx, &[3, 4]);
    let lines = build(&data, &ctx, 80);
    let items = lines.iter().filter(|l| l.selectable()).count();
    assert_eq!(items, 4, "three driven lines and the parked one");
    assert!(lines.iter().any(|l| l.text() == "+1 more"));
    assert_eq!(title(&data, &ctx), "☀ today · Fri 13 Nov · 0/5");
}

#[test]
fn a_brain_with_no_tasks_says_no_plan_yet_and_no_pile() {
    let (_, ctx) = lantern();
    let lines = build(&Data::default(), &ctx, 80);
    assert_eq!(texts(&lines), ["no plan yet", "⏎ asks moa for one"]);
    let mut data = lantern().0;
    data.tasks.clear();
    data.touch();
    assert_eq!(texts(&build(&data, &ctx, 80)), texts(&lines));
}

#[test]
fn a_closed_line_stays_ticked_and_dim() {
    let (mut data, ctx) = accepted_fixture();
    {
        let t = data.tasks.get_mut(&TaskId(1)).unwrap();
        t.status = TaskStatus::Done;
        // Closed lines stay whether or not they are still marked today.
        t.today = None;
    }
    data.tasks.get_mut(&TaskId(2)).unwrap().status = TaskStatus::Dropped;
    data.touch();
    let lines = build(&data, &ctx, 80);
    assert_eq!(
        texts(&lines)[..4],
        [
            "✓ Fix the login loop",
            "  Fix login · needs you",
            "✓ Write the README",
            "  Rust scaffold · working"
        ]
    );
    for line in &lines[..4] {
        assert!(
            line.spans.iter().all(|s| s.tone == Tone::Dim),
            "{}",
            debug_lines(&lines)
        );
    }
    assert_eq!(title(&data, &ctx), "☀ today · Fri 13 Nov · 2/3");
    // A plan line whose task isn't marked today any more, and is open, drops out.
    let (mut data, ctx) = accepted_fixture();
    data.tasks.get_mut(&TaskId(2)).unwrap().today = None;
    data.touch();
    assert_eq!(title(&data, &ctx), "☀ today · Fri 13 Nov · 0/2");
}

#[test]
fn enter_goes_to_the_tasks_session_or_its_projects_or_says_none() {
    let (data, ctx) = accepted_fixture();
    // Linked: its own session.
    let mut t = T::on(data.clone(), ctx.clone(), Item::Task(TaskId(1)));
    assert_eq!(t.key(Key::Enter), focus(1));
    let mut t = T::on(data.clone(), ctx.clone(), Item::Task(TaskId(2)));
    assert_eq!(t.key(Key::Enter), focus(2));
    // Not linked: its project's live session seen last (Kite's newest is session 3).
    let mut t = T::on(data.clone(), ctx.clone(), Item::Task(TaskId(9)));
    assert_eq!(t.key(Key::Enter), focus(3));
    // Linked to a session that isn't live: the project's.
    let mut ended = data.clone();
    ended.tasks.get_mut(&TaskId(2)).unwrap().session_id = Some(session(9));
    ended.touch();
    let mut t = T::on(ended, ctx.clone(), Item::Task(TaskId(2)));
    assert_eq!(t.key(Key::Enter), focus(1));

    // No live session in the project: it says so, and that `n` opens one.
    let mut kite = data.clone();
    kite.sessions
        .retain(|id, _| *id != session(3) && *id != session(4));
    kite.touch();
    let mut t = T::on(kite, ctx.clone(), Item::Task(TaskId(9)));
    assert!(t.key(Key::Enter).is_empty());
    assert_eq!(t.footer(), "no live session for Kite · n opens one");
    // A task with no project.
    let mut loose = data.clone();
    mark_today(&mut loose, &ctx, &[8]);
    let mut t = T::on(loose, ctx.clone(), Item::Task(TaskId(8)));
    assert!(t.key(Key::Enter).is_empty());
    assert_eq!(t.footer(), "no live session for this task");

    // The helpers say the same.
    let task = &data.tasks[&TaskId(9)];
    assert_eq!(today::session_for(&data, task), Some(session(3)));
    assert_eq!(
        today::no_session(&data, task),
        "no live session for Kite · n opens one"
    );
    assert_eq!(
        today::no_session(&data, &data.tasks[&TaskId(8)]),
        "no live session for this task"
    );
    assert_eq!(today::session_for(&data, &data.tasks[&TaskId(8)]), None);
}

#[test]
fn enter_on_the_state_line_opens_the_popup_or_asks_moa() {
    let ask = send(Op::ConsoleCommand {
        line: "/plan".into(),
    });
    // No draft: it asks moa.
    let (data, ctx) = lantern();
    let mut t = T::on(data.clone(), ctx.clone(), Item::Day);
    assert_eq!(t.key(Key::Enter), ask);
    // A draft, none today, a change on an accepted plan: the popup.
    let mut ready = data.clone();
    drafted(&mut ready, &ctx);
    let mut t = T::on(ready, ctx.clone(), Item::Day);
    assert_eq!(t.key(Key::Enter), popup());
    let mut none = data.clone();
    row(&mut none, &ctx, DayState::NoneToday);
    let mut t = T::on(none, ctx.clone(), Item::Day);
    assert_eq!(t.key(Key::Enter), popup());
    let (mut changed, ctx) = accepted_fixture();
    changed.day.as_mut().unwrap().change = true;
    changed.touch();
    let mut t = T::on(changed, ctx.clone(), Item::Day);
    assert_eq!(t.key(Key::Enter), popup());
    // Drafting: nothing.
    let mut drafting = data;
    row(&mut drafting, &ctx, DayState::Drafting);
    let mut t = T::on(drafting, ctx, Item::Day);
    assert!(t.key(Key::Enter).is_empty());
}

#[test]
fn d_toggles_done_o_takes_off_today_p_opens_the_popup() {
    let (data, ctx) = accepted_fixture();
    let mut t = T::on(data.clone(), ctx.clone(), Item::Task(TaskId(1)));
    let set = |status: Option<&str>, not_today: bool| {
        send(Op::TaskSet(TaskSet {
            id: 1,
            status: status.map(str::to_string),
            not_today,
            ..TaskSet::default()
        }))
    };
    assert_eq!(t.char('d'), set(Some("done"), false));
    assert_eq!(t.char('o'), set(None, true));
    assert_eq!(t.char('p'), popup());

    // A done task is a todo again.
    let mut done = data.clone();
    done.tasks.get_mut(&TaskId(1)).unwrap().status = TaskStatus::Done;
    done.touch();
    let mut t = T::on(done, ctx.clone(), Item::Task(TaskId(1)));
    assert_eq!(t.char('d'), set(Some("todo"), false));

    // `p` opens the popup from the state line too, and `d` and `o` need a task.
    let (lone, ctx) = lantern();
    let mut t = T::on(lone, ctx, Item::Day);
    assert_eq!(t.char('p'), popup());
    assert!(t.char('d').is_empty());
    assert!(t.char('o').is_empty());
    // The keys that went: no suggestion, close or archive here.
    for c in ['y', 'x', 'a'] {
        assert!(t.char(c).is_empty(), "{c}");
    }
}

#[test]
fn n_opens_a_session_for_the_lines_project() {
    let (data, ctx) = accepted_fixture();
    let mut t = T::on(data, ctx, Item::Task(TaskId(9)));
    let out = t.char('n');
    assert!(
        matches!(out.as_slice(), [Out::Send(Op::SessionOpen { path, .. })] if path.ends_with("kite")),
        "{out:?}"
    );
}

#[test]
fn tab_flips_to_the_big_picture_and_back() {
    let (data, ctx) = accepted_fixture();
    let mut t = T::new(data.clone(), ctx.clone());
    assert_eq!(t.title().as_deref(), Some("☀ today · Fri 13 Nov · 0/3"));
    assert_eq!(t.footer(), DAY_HINT);
    t.panel.select(&Item::Task(TaskId(9)));
    assert!(t.key(Key::Tab).is_empty());
    assert_eq!(t.title().as_deref(), Some("◷ big picture"));
    let drawn = texts(&t.body());
    assert!(drawn.iter().any(|l| l.contains("Lantern")), "{drawn:?}");
    assert!(!drawn.iter().any(|l| l.contains("▸ Fix the login loop")));
    assert_eq!(t.footer(), hint(View::Plan, false));
    assert!(t.footer().ends_with(" · tab today"));
    // Back, the list at its top.
    t.key(Key::Tab);
    assert_eq!(t.title().as_deref(), Some("☀ today · Fri 13 Nov · 0/3"));
    assert_eq!(t.panel.selected(), Some(&Item::Task(TaskId(1))));

    // The today panel is the same: its day face flips too.
    let mut p = Panel::new(View::Today);
    p.screen(&data, &ctx, SIZE);
    assert_eq!(p.key(Key::Tab, &data, &ctx, SIZE), Vec::new());
    assert_eq!(
        p.screen(&data, &ctx, SIZE).title.as_deref(),
        Some("◷ big picture")
    );

    // In the picture Tab still switches tabs.
    let mut p = Panel::new(View::Picture);
    p.screen(&data, &ctx, SIZE);
    p.key(Key::Tab, &data, &ctx, SIZE);
    let screen = p.screen(&data, &ctx, SIZE);
    assert_eq!(screen.tabs.map(|(_, shown)| shown), Some(1));
    // Its Today tab draws the day face, with the day's keys.
    assert_eq!(
        screen.footer.text,
        "1-6/tab · ⏎ go · d done · o off today · p plan · n/N new · q quit"
    );
    let body: Vec<String> = screen.body.iter().map(|(l, _)| l.text()).collect();
    assert_eq!(body[0], "▸ Fix the login loop");
}

#[test]
fn the_panels_face_follows_the_ui() {
    let mut p = Panel::new(View::Plan);
    assert_eq!(p.ui_mut().face, Face::Day);
}

#[test]
fn nothing_is_red_and_nothing_overflows() {
    let (mut hand, ctx) = lantern();
    mark_today(&mut hand, &ctx, &[2, 3, 4, 5, 6, 8]);
    hand.tasks.get_mut(&TaskId(1)).unwrap().title = "the\ntask\u{1b} 👨‍👩‍👧 with a long title".into();
    let (mut changed, _) = accepted_fixture();
    changed.day.as_mut().unwrap().change = true;
    changed.tasks.get_mut(&TaskId(2)).unwrap().status = TaskStatus::Done;
    changed.touch();
    let mut ready = hand.clone();
    drafted(&mut ready, &ctx);
    for data in [accepted_fixture().0, changed, hand, ready] {
        for width in [0, 1, 5, 20, 40, 80] {
            for line in build(&data, &ctx, width) {
                let all: Vec<_> = line.spans.iter().chain(&line.chip).collect();
                assert!(
                    text::width(&line.text()) <= usize::from(width),
                    "{width}: {line:?}"
                );
                assert!(!line.text().chars().any(char::is_control), "{line:?}");
                for span in all {
                    assert!(
                        !matches!(span.tone, Tone::Fail | Tone::P0 | Tone::Late),
                        "{line:?}"
                    );
                }
            }
        }
        // And the whole panel, in any size.
        for (w, h) in [(20, 6), (30, 12), (40, 3), (80, 30)] {
            let mut panel = Panel::new(View::Plan);
            let size = Size { w, h };
            let screen = panel.screen(&data, &ctx, size);
            for (line, _) in &screen.body {
                assert!(text::width(&line.text()) <= usize::from(w), "{w}x{h}");
            }
        }
    }
}
