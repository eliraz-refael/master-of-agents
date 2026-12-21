//! The day face of the plan panel (and the picture's Today tab): at most three driven lines,
//! the one parked line, a dim count of what is parked, and the state lines that say where
//! today's plan stands. Nothing here is red, counts days or lists what wasn't done.

use moa_core::day::DayState;
use moa_core::live::DisplayState;
use moa_core::model::{SessionId, Task};
use moa_core::panel::View;
use moa_core::time::start_of_next_day;

use crate::ctx::Ctx;
use crate::data::Data;
use crate::line::{Item, Line, Span, Tone};
use crate::text::{clean, cut, cut_spans, spans_width};
use crate::views::day::{state_of, today_row};
use crate::views::{ViewUi, by_newest, label, live};

/// The driven lines drawn; the rest are `+{N} more`.
const SHOWN: usize = 3;

/// The lines the day lists, from the data and the day's plan.
struct Day<'a> {
    /// The driven lines, in order, those behind `+{N} more` included.
    driven: Vec<&'a Task>,
    /// The accepted parked step, when it is a line.
    parked: Option<&'a Task>,
    /// Open tasks with no parent that aren't on the day.
    pile: usize,
    accepted: bool,
}

impl Day<'_> {
    /// The lines and the parked one that count in the title: `(done, all)`.
    fn tally(&self) -> (usize, usize) {
        let all = self.driven.iter().chain(&self.parked);
        (
            all.clone().filter(|t| !t.status.is_open()).count(),
            all.count(),
        )
    }
}

fn day<'a>(data: &'a Data, ctx: &Ctx) -> Day<'a> {
    let row = today_row(data, ctx.today);
    let accepted = state_of(data, ctx.today) == DayState::Accepted;
    let record = row
        .filter(|_| accepted)
        .and_then(|r| r.plan.as_ref()?.accepted.as_ref());
    // A task is a line when it is marked today or closed.
    let listed = |t: &&Task| t.today == Some(ctx.today) || !t.status.is_open();
    let task = |id| data.tasks.get(id).filter(listed);
    let step = record.and_then(|a| a.step);
    let mut driven: Vec<&Task> = record
        .map(|a| a.lines.iter().filter_map(task).collect())
        .unwrap_or_default();
    let by_hand = data
        .tasks
        .values()
        .filter(|t| t.today == Some(ctx.today) && Some(t.id) != step)
        .filter(|t| !driven.iter().any(|d| d.id == t.id))
        .collect::<Vec<_>>();
    driven.extend(by_hand);
    let offered = record
        .filter(|a| a.offer_added)
        .and_then(|a| a.step.as_ref());
    let parked = offered.and_then(task);
    let parent = offered
        .and_then(|id| data.tasks.get(id))
        .and_then(|t| t.parent_id);
    let pile = data
        .tasks
        .values()
        .filter(|t| t.status.is_open() && t.parent_id.is_none())
        .filter(|t| Some(t.id) != parent && !driven.iter().any(|d| d.id == t.id))
        .count();
    Day {
        driven,
        parked,
        pile,
        accepted,
    }
}

/// The panel's title on this face: `☀ today · Fri 18 Dec`, and once a plan is accepted the
/// ticked lines of all of them, the parked one included.
pub fn title(data: &Data, ctx: &Ctx) -> String {
    let head = format!(
        "{} · {}",
        View::Today.label(),
        ctx.today.strftime("%a %d %b")
    );
    let day = day(data, ctx);
    if !day.accepted {
        return head;
    }
    let (done, all) = day.tally();
    format!("{head} · {done}/{all}")
}

/// The task's session when it is live, else its project's live session seen last.
pub fn session_for(data: &Data, task: &Task) -> Option<SessionId> {
    let own = task
        .session_id
        .and_then(|id| data.sessions.get(&id))
        .filter(|r| live(r.display_state));
    let project = task.project_id;
    let seen = || {
        data.sessions
            .values()
            .filter(|r| project.is_some() && r.session.project_id == project)
            .filter(|r| live(r.display_state))
            .min_by(|a, b| by_newest(a, b))
    };
    own.or_else(seen).map(|r| r.session.id)
}

/// What Enter says on a task with no live session to go to.
pub fn no_session(data: &Data, task: &Task) -> String {
    match task.project_id.and_then(|id| data.projects.get(&id)) {
        Some(p) => format!("no live session for {} · n opens one", clean(&p.name)),
        None => "no live session for this task".to_string(),
    }
}

/// What a session's state says, in words for you.
fn word(state: DisplayState) -> &'static str {
    match state {
        DisplayState::Waiting => "needs you",
        DisplayState::Question => "asks you something",
        DisplayState::Failed => "stopped",
        DisplayState::Done => "finished",
        DisplayState::Working => "working",
        DisplayState::Quiet => "quiet",
        _ => state.word(),
    }
}

/// A line of `spans`, cut to `w` cells.
fn fitted(spans: Vec<Span>, w: usize) -> Line {
    let spans = if spans_width(&spans) > w {
        cut_spans(spans, w)
    } else {
        spans
    };
    Line::new(spans)
}

fn dim(text: &str, w: usize) -> Line {
    Line::plain(cut(text, w), Tone::Dim)
}

/// A task's line, and under it, indented two, its session and what it says, else its project.
fn task_lines(data: &Data, task: &Task, w: usize) -> Vec<Line> {
    let closed = !task.status.is_open();
    let row = task
        .session_id
        .and_then(|id| data.sessions.get(&id))
        .filter(|r| live(r.display_state));
    let needs = row.is_some_and(|r| {
        matches!(
            r.display_state,
            DisplayState::Waiting | DisplayState::Question
        )
    });
    let (glyph, tone) = match (closed, needs) {
        (true, _) => ("✓ ", Tone::Dim),
        (false, true) => ("▸ ", Tone::Warn),
        (false, false) => ("◦ ", Tone::Text),
    };
    let title = if closed { Tone::Dim } else { Tone::Text };
    let spans = vec![Span::new(glyph, tone), Span::new(clean(&task.title), title)];
    let mut lines = vec![fitted(spans, w).with_item(Item::Task(task.id))];
    let under = match row {
        Some(r) => Some(format!("{} · {}", label(r), word(r.display_state))),
        None => task
            .project_id
            .and_then(|id| data.projects.get(&id))
            .map(|p| clean(&p.name)),
    };
    if let Some(under) = under {
        lines.push(Line::wrapped(dim(&format!("  {under}"), w).spans));
    }
    lines
}

/// The state lines for a day with no plan accepted.
fn state_lines(state: DayState, w: usize) -> Vec<Line> {
    let item = |line: Line| line.with_item(Item::Day);
    let then = |text: &str| Line::wrapped(dim(text, w).spans);
    match state {
        DayState::Drafting => vec![item(dim("moa is drafting your day…", w))],
        DayState::Ready => vec![
            item(fitted(
                vec![Span::bold("☀ moa drafted your day", Tone::Ok)],
                w,
            )),
            then("⏎ or p opens it"),
        ],
        DayState::NoDraft => vec![
            item(Line::plain(cut("no plan yet", w), Tone::Text)),
            then("⏎ asks moa for one"),
        ],
        DayState::NoneToday => vec![item(dim("no plan today", w))],
        DayState::Accepted => Vec::new(),
    }
}

/// The day's lines, none wider than `width` cells. Every line's text changes at midnight.
pub fn build(data: &Data, ctx: &Ctx, _ui: &ViewUi, width: u16) -> Vec<Line> {
    let w = usize::from(width);
    let day = day(data, ctx);
    let mut lines = Vec::new();
    if !day.accepted {
        lines.extend(state_lines(state_of(data, ctx.today), w));
    }
    for task in day.driven.iter().take(SHOWN) {
        lines.extend(task_lines(data, task, w));
    }
    let more = day.driven.len().saturating_sub(SHOWN);
    if more > 0 {
        lines.push(dim(&format!("+{more} more"), w));
    }
    if let Some(task) = day.parked {
        lines.extend(task_lines(data, task, w));
    }
    if day.accepted {
        if day.driven.is_empty() && day.parked.is_none() {
            lines.push(dim("nothing on today's plan", w).with_item(Item::Day));
        }
        if today_row(data, ctx.today).is_some_and(|r| r.change) {
            lines.push(
                fitted(vec![Span::bold("☀ moa has a change ready", Tone::Ok)], w)
                    .with_item(Item::Day),
            );
            lines.push(Line::wrapped(dim("⏎ or p opens it", w).spans));
        }
    }
    if day.pile > 0 {
        lines.push(dim(&format!("parked {}", day.pile), w));
    }
    // Which day is today changes at midnight.
    let midnight = start_of_next_day(ctx.today, &ctx.tz);
    for line in &mut lines {
        line.changes_at = Some(midnight);
    }
    lines
}
