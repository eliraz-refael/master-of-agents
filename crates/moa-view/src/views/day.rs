//! The day popup (`moa panel day --once`): moa's draft of the day, or the plan accepted, its
//! lines to swap for a spare and the one parked thing to add. Nothing leaves the popup until
//! Enter: the swaps and the offer are the form's, and Enter sends the lines as shown. With no
//! draft, Enter asks moa for one (`/plan`).

use jiff::civil::Date;
use moa_core::UtcMs;
use moa_core::day::{DayRow, DayState, base};
use moa_core::model::{Accepted, Draft, TaskId};

use crate::ctx::Ctx;
use crate::data::Data;
use crate::line::{Line, Span, Tone};
use crate::text::{clean, cut, cut_spans, fit, spans_width, width};
use crate::views::ViewUi;
use crate::views::worktree::said;

/// Said when moa drafted the plan again under swaps the user had made.
pub const REDRAFTED: &str = "moa redrafted the plan; your swaps were dropped";

/// What the popup says before the parked offer's line.
const PARKED: &str = "Room for one parked thing?";

/// A reason goes on a line of its own, below its line, when the body is narrower than this.
const BESIDE: usize = 40;

/// The `day` row, when it is for `today`: another day's counts as none.
pub fn today_row(data: &Data, today: Date) -> Option<&DayRow> {
    data.day.as_ref().filter(|r| r.day == today)
}

/// Where today's plan stands; `NoDraft` with no row for today.
pub fn state_of(data: &Data, today: Date) -> DayState {
    today_row(data, today).map_or(DayState::NoDraft, |r| r.state)
}

/// The popup's own state, kept in [`ViewUi`]: the lines as the user has them, and what the
/// request Enter sent has not answered yet.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Form {
    /// The day and the draft's moment the slots were made from.
    pub from: Option<(Date, UtcMs)>,
    /// The lines in order, `None` for one taken off.
    pub slots: Vec<Option<TaskId>>,
    /// Whether the parked offer goes with the plan.
    pub offer: bool,
    /// The user swapped a line or flipped the offer since the slots were made.
    pub changed: bool,
    /// A request waits for moa's answer.
    pub busy: bool,
    /// The last line: moa's refusal, or that the draft changed under the swaps.
    pub said: Option<String>,
}

/// The draft or the plan the popup shows.
pub struct Shown<'a> {
    /// The draft Enter answers: the newest one, else the one accepted.
    pub base: &'a Draft,
    /// The plan accepted, when `base` is the draft it was made from.
    pub kept: Option<&'a Accepted>,
    /// A plan is accepted (with a draft waiting, that draft is a change to it).
    pub accepted: bool,
    /// A draft waits as a change to the accepted plan.
    pub change: bool,
}

/// What the popup is about, from the row.
pub enum Face<'a> {
    /// A draft, or a plan accepted.
    Plan(Shown<'a>),
    /// moa is drafting.
    Drafting,
    /// No draft, or no plan today: Enter asks moa for one.
    Ask,
    /// No row at all (yet): nothing to say or do.
    Nothing,
}

pub fn face(data: &Data, today: Date) -> Face<'_> {
    if data.day.is_none() {
        return Face::Nothing;
    }
    let Some(row) = today_row(data, today) else {
        return Face::Ask;
    };
    match row.state {
        DayState::Drafting => Face::Drafting,
        DayState::NoDraft | DayState::NoneToday => Face::Ask,
        DayState::Ready | DayState::Accepted => {
            let Some(plan) = &row.plan else {
                return Face::Ask;
            };
            let Some(base) = base(plan) else {
                return Face::Ask;
            };
            let accepted = row.state == DayState::Accepted;
            Face::Plan(Shown {
                base,
                kept: plan.accepted.as_ref().filter(|_| plan.draft.is_none()),
                accepted,
                change: accepted && plan.draft.is_some(),
            })
        }
    }
}

/// Makes the slots again when the row's draft is not the one they came from, or while the
/// user has changed nothing and no request is out (so the tasks arriving after the row
/// correct them); the same row again (a reconnect's snapshot) keeps the user's swaps. A
/// draft's slots are its lines; an accepted plan's are its lines, then empty ones up to the
/// lines moa drafted. Swaps made under a draft moa replaced are dropped, and the last line
/// says so.
pub fn sync(form: &mut Form, data: &Data, today: Date) {
    let shown = match face(data, today) {
        Face::Plan(shown) => Some(shown),
        _ => None,
    };
    let key = shown.as_ref().map(|s| (today, s.base.at));
    if key == form.from && (form.changed || form.busy) {
        return;
    }
    let dropped = form.changed && key.is_some_and(|(day, _)| form.from.is_some_and(|f| f.0 == day));
    form.from = key;
    form.changed = false;
    let Some(shown) = shown else {
        form.slots.clear();
        form.offer = false;
        return;
    };
    // A line or a parked step taken off today since (the plan panel's `o`): Enter doesn't
    // put it back.
    let off = |id: &TaskId| {
        (data.tasks.get(id)).is_some_and(|t| t.status.is_open() && t.today != Some(today))
    };
    form.slots = match shown.kept {
        None => shown.base.lines.iter().map(|l| Some(l.task)).collect(),
        Some(a) => {
            let mut slots: Vec<Option<TaskId>> = a
                .lines
                .iter()
                .map(|id| Some(*id).filter(|id| !off(id)))
                .collect();
            if slots.len() < shown.base.lines.len() {
                slots.resize(shown.base.lines.len(), None);
            }
            slots
        }
    };
    // A change that still offers the task the plan was accepted with keeps it added.
    let offered = shown.base.offer.as_ref().map(|o| o.task);
    form.offer = today_row(data, today)
        .and_then(|r| r.plan.as_ref()?.accepted.as_ref())
        .is_some_and(|a| {
            a.offer_added
                && a.drafted.offer.as_ref().map(|o| o.task) == offered
                && !a.step.as_ref().is_some_and(off)
        });
    if dropped {
        form.said = Some(REDRAFTED.to_string());
    }
}

/// Puts the next candidate in `slot`: moa's lines, then its spares, without repeats, then
/// none; cyclically, skipping a task shown in another slot (none is never skipped). A slot
/// past the lines does nothing.
pub fn swap(form: &mut Form, data: &Data, today: Date, slot: usize) {
    let Face::Plan(shown) = face(data, today) else {
        return;
    };
    let Some(own) = form.slots.get(slot).copied() else {
        return;
    };
    let mut candidates: Vec<Option<TaskId>> = Vec::new();
    for line in shown.base.lines.iter().chain(&shown.base.spares) {
        if !candidates.contains(&Some(line.task)) {
            candidates.push(Some(line.task));
        }
    }
    candidates.push(None);
    // A task that is not a candidate (a line the plan was accepted with) starts at the first.
    let at = candidates.iter().position(|c| *c == own);
    let n = candidates.len();
    let start = at.unwrap_or(n - 1);
    let next = (1..=n).map(|k| candidates[(start + k) % n]).find(|c| {
        c.is_none()
            || !form
                .slots
                .iter()
                .enumerate()
                .any(|(i, s)| i != slot && s == c)
    });
    if let Some(next) = next {
        form.slots[slot] = next;
    }
}

/// The reason moa gave for `task`, cleaned: a line's, else a spare's.
fn reason(draft: &Draft, task: TaskId) -> String {
    draft
        .lines
        .iter()
        .chain(&draft.spares)
        .find(|l| l.task == task)
        .map(|l| clean(&l.reason))
        .unwrap_or_default()
}

/// The popup's heading.
fn heading(shown: &Shown) -> &'static str {
    match (shown.accepted, shown.change) {
        (false, _) => "moa's draft:",
        (true, true) => "moa's change:",
        (true, false) => "today:",
    }
}

/// A slot's words before its reason: ` {n} {title}`, or ` ✓ {title or #id}` for a closed or
/// missing task, or ` {n} —` for a dropped slot; and whether it is an open task's.
fn head_text(data: &Data, slot: usize, task: Option<TaskId>) -> (String, bool) {
    let n = slot + 1;
    let Some(task) = task else {
        return (format!(" {n} —"), false);
    };
    match data.tasks.get(&task) {
        Some(t) if t.status.is_open() => (format!(" {n} {}", clean(&t.title)), true),
        Some(t) => (format!(" ✓ {}", clean(&t.title)), false),
        None => (format!(" ✓ #{task}"), false),
    }
}

/// The width of the block's title column: its widest head, at most about half the body and
/// leaving a reason 16 cells where the width allows.
fn title_column(data: &Data, form: &Form, w: usize) -> usize {
    let widest = (form.slots.iter().enumerate())
        .map(|(slot, task)| width(&head_text(data, slot, *task).0))
        .max()
        .unwrap_or(0);
    widest.min((w / 2).min(w.saturating_sub(18)))
}

/// Line `slot`: its head, cut and padded to the title column `col`, two spaces and the
/// reason, dim. A closed or missing task is ticked, a dropped slot a dash, both dim and with
/// no reason. Under [`BESIDE`] cells the reason goes on lines below instead.
fn slot_lines(
    data: &Data,
    shown: &Shown,
    slot: usize,
    task: Option<TaskId>,
    col: usize,
    w: usize,
) -> Vec<Line> {
    let (head, open) = head_text(data, slot, task);
    let Some(task) = task.filter(|_| open) else {
        return vec![Line::plain(cut(&head, w), Tone::Dim)];
    };
    let why = reason(shown.base, task);
    if why.is_empty() {
        return vec![Line::plain(cut(&head, w), Tone::Text)];
    }
    if w < BESIDE {
        let mut lines = vec![Line::plain(cut(&head, w), Tone::Text)];
        lines.extend(said(4, &why, Tone::Dim, w));
        return lines;
    }
    let head = fit(&head, col);
    let why = cut(&why, w.saturating_sub(col + 2));
    let mut spans = vec![Span::new(head, Tone::Text)];
    if !why.is_empty() {
        spans.push(Span::new("  ", Tone::Dim));
        spans.push(Span::new(why, Tone::Dim));
    }
    vec![Line::new(spans)]
}

/// The parked offer: a question, then `{project}: 20 min, {step}`, ticked once added, with
/// the key that flips it as a chip.
fn offer_lines(data: &Data, form: &Form, draft: &Draft, w: usize) -> Vec<Line> {
    let Some(offer) = &draft.offer else {
        return Vec::new();
    };
    let of = data.tasks.get(&offer.task);
    let name = of
        .and_then(|t| data.projects.get(&t.project_id?))
        .map(|p| p.name.as_str())
        .or(of.map(|t| t.title.as_str()))
        .map_or_else(|| format!("#{}", offer.task), clean);
    let mark = if form.offer { "✓ " } else { "" };
    let words = format!("{mark}{name}: 20 min, {}", clean(&offer.step));
    let mut lines = vec![Line::plain("", Tone::Text)];
    lines.extend(said(0, PARKED, Tone::Text, w));
    let at = lines.len();
    lines.extend(said(3, &words, Tone::Text, w));
    let chip = if form.offer { "a take off" } else { "a add" };
    if let Some(line) = lines.get_mut(at) {
        line.chip = Some(Span::new(chip, Tone::Head));
    }
    lines
}

/// The popup's lines, `width` cells wide.
pub fn build(data: &Data, ctx: &Ctx, ui: &ViewUi, width: u16) -> Vec<Line> {
    let w = usize::from(width);
    let form = &ui.day;
    let mut lines = match face(data, ctx.today) {
        Face::Plan(shown) => {
            let mut lines = vec![Line::new(vec![Span::bold(heading(&shown), Tone::Head)])];
            let col = title_column(data, form, w);
            for (slot, task) in form.slots.iter().enumerate() {
                lines.extend(slot_lines(data, &shown, slot, *task, col, w));
            }
            lines.extend(offer_lines(data, form, shown.base, w));
            lines
        }
        Face::Drafting => said(0, "moa is drafting your day…", Tone::Dim, w),
        Face::Ask if state_of(data, ctx.today) == DayState::NoneToday => {
            said(0, "You said no plan today.", Tone::Dim, w)
        }
        Face::Ask => said(0, "moa hasn't drafted today's plan yet.", Tone::Text, w),
        Face::Nothing => Vec::new(),
    };
    if let Some(words) = &form.said {
        if !lines.is_empty() {
            lines.push(Line::plain("", Tone::Text));
        }
        lines.extend(said(0, words, Tone::Warn, w));
    }
    // Whatever the width, a line fits it.
    for line in &mut lines {
        if spans_width(&line.spans) > w {
            line.spans = cut_spans(std::mem::take(&mut line.spans), w);
        }
    }
    lines
}

/// The hint line for the popup as it stands.
pub fn hint(form: &Form, data: &Data, today: Date) -> String {
    if form.busy {
        return "esc close".to_string();
    }
    match face(data, today) {
        Face::Plan(shown) => {
            let mut hint = String::from(if shown.accepted {
                "↵ apply"
            } else {
                "↵ start the day"
            });
            hint.push_str(" · 1-3 swap");
            if shown.base.offer.is_some() {
                hint.push_str(" · a parked");
            }
            if !shown.accepted {
                hint.push_str(" · n no plan today");
            }
            hint.push_str(if shown.accepted {
                " · esc close"
            } else {
                " · esc later"
            });
            hint
        }
        Face::Ask => "↵ ask moa for one · esc close".to_string(),
        Face::Drafting | Face::Nothing => "esc close".to_string(),
    }
}
