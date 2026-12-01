//! `task ls|add|set|skip|show` and `note`.

use std::fmt::Display;
use std::str::FromStr;

use jiff::civil::Date;
use serde_json::json;

use super::{brain_row, project_named};
use crate::Now;
use crate::activity;
use crate::change::Change;
use crate::core::Tx;
use crate::due::{Due, parse_due};
use crate::model::{
    HistoryKind, Note, NoteId, NoteKind, Priority, ProjectId, SessionId, Task, TaskEvent, TaskId,
    TaskStatus, Who,
};
use crate::op::{Done, OpError, TaskAdd, TaskSet};
use crate::state::{State, Table};

/// `Some("")` and `None` are both "nothing".
fn non_empty(text: &Option<String>) -> Option<&str> {
    text.as_deref().filter(|t| !t.is_empty())
}

/// Case doesn't matter; the error lists the choices.
fn parse_enum<T: FromStr + Display>(
    text: &str,
    flag: &str,
    all: &[T],
    tail: &str,
) -> Result<T, OpError> {
    text.trim().to_lowercase().parse().map_err(|_| {
        let names: Vec<String> = all.iter().map(ToString::to_string).collect();
        OpError(format!(
            "{flag}: '{text}' isn't one of {}{tail}",
            names.join(", ")
        ))
    })
}

fn parse_status(text: &str) -> Result<TaskStatus, OpError> {
    parse_enum(text, "--status", TaskStatus::ALL, "")
}

fn parse_who(text: &str) -> Result<Who, OpError> {
    parse_enum(text, "--who", Who::ALL, "")
}

fn parse_priority(text: &str) -> Result<Priority, OpError> {
    parse_enum(text, "--priority", Priority::ALL, " (or empty for none)")
}

/// `--due`'s or `--look`'s date (`flag` names which in an error); `""` is none.
fn parse_due_text(text: &str, now: &Now, flag: &'static str) -> Result<Option<Date>, OpError> {
    match parse_due(text, now.local_day).map_err(|e| OpError(e.for_flag(flag).to_string()))? {
        Due::Clear => Ok(None),
        Due::On(d) => Ok(Some(d)),
    }
}

/// `--blocks ID,ID` for task `id`: tasks that exist, never `id` itself, sorted with no
/// repeats; `""` is none.
fn parse_blocks(state: &State, id: TaskId, text: &str) -> Result<Vec<TaskId>, OpError> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut ids = Vec::new();
    for part in text.split(',').map(str::trim) {
        let other = part
            .parse::<i64>()
            .map(TaskId)
            .map_err(|_| OpError(format!("--blocks: '{part}' isn't a task id")))?;
        if other == id {
            return Err(OpError("--blocks: a task can't block itself".into()));
        }
        if !state.tasks.contains_key(&other) {
            return Err(OpError(format!("--blocks: no task #{other}")));
        }
        ids.push(other);
    }
    ids.sort();
    ids.dedup();
    Ok(ids)
}

/// A `task_history` row for task `task`, at `now`.
pub(crate) fn history_row(
    state: &State,
    tx: &mut Tx,
    now: &Now,
    task: TaskId,
    kind: HistoryKind,
    detail: Option<String>,
) -> Change {
    Change::TaskEvent(TaskEvent {
        id: tx.next_id(state, Table::TaskHistory),
        task_id: task,
        at: now.wall,
        kind,
        detail,
    })
}

/// The parent a step goes under: there, open, not a step itself, and in the step's project.
fn parent_for_step(state: &State, id: TaskId, project_id: ProjectId) -> Result<Task, OpError> {
    let parent = state
        .tasks
        .get(&id)
        .ok_or_else(|| OpError(format!("no task #{id}")))?;
    if parent.parent_id.is_some() {
        return Err(OpError(format!(
            "task #{id} is a step; steps are one level deep"
        )));
    }
    if !parent.status.is_open() {
        return Err(OpError(format!(
            "task #{id} is {}; a step goes under an open task",
            parent.status
        )));
    }
    if parent.project_id != Some(project_id) {
        let theirs = match parent.project_id.and_then(|p| state.projects.get(&p)) {
            Some(p) => format!("task #{id} is in {}", p.name),
            None => format!("task #{id} has no project"),
        };
        return Err(OpError(format!(
            "a step stays in its parent's project: {theirs}"
        )));
    }
    Ok(parent.clone())
}

/// `task` moved to `status` by the core, written as a hand `task set` writes it: the row (with
/// `done_at` only when done) and its activity row.
fn moved_to(state: &State, tx: &mut Tx, now: &Now, task: &Task, status: TaskStatus) -> [Change; 2] {
    let mut t = task.clone();
    t.status = status;
    t.done_at = (status == TaskStatus::Done).then_some(now.wall);
    t.moved_at = now.wall;
    t.updated_at = now.wall;
    let text = activity::task_status(&task.title, task.status.as_str(), status.as_str());
    [Change::Task(t), brain_row(state, tx, now, text)]
}

/// Whether `parent`'s steps, `step` as given (new or changed), are all closed and one is done.
fn steps_done(state: &State, parent: TaskId, step: &Task) -> bool {
    let mut statuses: Vec<TaskStatus> = state
        .steps_of(parent)
        .iter()
        .filter(|s| s.id != step.id)
        .map(|s| s.status)
        .collect();
    statuses.push(step.status);
    statuses.iter().all(|s| !s.is_open()) && statuses.contains(&TaskStatus::Done)
}

/// What `t`'s status change from `old` does to its steps and parent. Open to closed: its open
/// steps are dropped, and its open parent closes as done if every step is closed and one is
/// done. Closed to open: its closed parent reopens as todo.
fn status_follows(state: &State, tx: &mut Tx, now: &Now, old: &Task, t: &Task) -> Vec<Change> {
    let mut changes = Vec::new();
    let parent = t.parent_id.and_then(|p| state.tasks.get(&p));
    match (old.status.is_open(), t.status.is_open()) {
        (true, false) => {
            for step in state.steps_of(t.id) {
                if step.status.is_open() {
                    changes.extend(moved_to(state, tx, now, step, TaskStatus::Dropped));
                }
            }
            if let Some(p) = parent.filter(|p| p.status.is_open())
                && steps_done(state, p.id, t)
            {
                changes.extend(moved_to(state, tx, now, p, TaskStatus::Done));
            }
        }
        (false, true) => {
            if let Some(p) = parent.filter(|p| !p.status.is_open()) {
                changes.extend(moved_to(state, tx, now, p, TaskStatus::Todo));
            }
        }
        _ => {}
    }
    changes
}

/// The row, with its project's name beside it.
fn row_json(state: &State, t: &Task) -> serde_json::Value {
    let mut v = serde_json::to_value(t).unwrap_or_default();
    if let Some(o) = v.as_object_mut() {
        let name = t
            .project_id
            .and_then(|p| state.projects.get(&p))
            .map(|p| p.name.clone());
        o.insert("project".into(), json!(name));
    }
    v
}

pub(crate) fn ls(
    state: &State,
    now: &Now,
    project: Option<&str>,
    all: bool,
) -> Result<Done, OpError> {
    // Trimmed as `project_named` trims; an empty name is no filter, as in the spike.
    let want = project
        .map(|p| p.trim().to_lowercase())
        .filter(|p| !p.is_empty());
    let mut rows: Vec<(Option<&str>, &Task)> = state
        .tasks()
        .filter(|t| all || t.status.is_open())
        .map(|t| {
            let name = t
                .project_id
                .and_then(|p| state.projects.get(&p))
                .map(|p| p.name.as_str());
            (name, t)
        })
        .filter(|(name, _)| match &want {
            Some(w) => name.is_some_and(|n| n.to_lowercase() == *w),
            None => true,
        })
        .collect();
    // No project first, then by name in byte order, then by id.
    rows.sort_by_key(|(name, t)| (*name, t.id));
    if rows.is_empty() {
        return Ok(Done {
            text: "no open tasks".into(),
            data: json!([]),
        });
    }
    let mut lines = Vec::new();
    let mut last: Option<Option<&str>> = None;
    for (name, t) in &rows {
        if last != Some(*name) {
            lines.push(format!("## {}", name.unwrap_or("-")));
            last = Some(*name);
        }
        let mut extra: Vec<String> = Vec::new();
        if let Some(p) = t.priority {
            extra.push(p.as_str().to_uppercase());
        }
        if t.today == Some(now.local_day) {
            extra.push("today".into());
        }
        if let Some(w) = t.who {
            extra.push(format!("who={w}"));
        }
        if let Some(d) = t.due {
            extra.push(format!("due={d}"));
        }
        if let Some(b) = non_empty(&t.blocked_on) {
            extra.push(format!("on={b}"));
        }
        if let Some(s) = t.session_id {
            extra.push(format!("session={}", state.handle_of(s)));
        }
        let tail = if extra.is_empty() {
            String::new()
        } else {
            format!("  ({})", extra.join(", "))
        };
        lines.push(format!("- #{} [{}] {}{tail}", t.id, t.status, t.title));
    }
    Ok(Done {
        text: lines.join("\n"),
        data: serde_json::Value::Array(rows.iter().map(|(_, t)| row_json(state, t)).collect()),
    })
}

pub(crate) fn add(state: &mut State, tx: &mut Tx, now: &Now, a: &TaskAdd) -> Result<Done, OpError> {
    let project = project_named(state, &a.project).ok_or_else(|| {
        OpError(format!(
            "no project '{}' (moactl project NAME to check)",
            a.project
        ))
    })?;
    let (project_id, project_name) = (project.id, project.name.clone());
    if a.title.trim().is_empty() {
        return Err(OpError("a task needs a title".into()));
    }
    let parent = a
        .under
        .map(|id| parent_for_step(state, id, project_id))
        .transpose()?;
    let blocked_on = non_empty(&a.blocked_on).map(str::to_string);
    // An empty flag is unset, as for every other optional field here.
    let status = match non_empty(&a.status) {
        Some(s) => parse_status(s)?,
        None if blocked_on.is_some() => TaskStatus::Blocked,
        None => TaskStatus::Todo,
    };
    let who = match non_empty(&a.who) {
        Some(w) => parse_who(w)?,
        None => Who::You,
    };
    let priority = match non_empty(&a.priority) {
        Some(p) => Some(parse_priority(p)?),
        None => None,
    };
    let due = match &a.due {
        Some(d) => parse_due_text(d, now, "--due")?,
        None => None,
    };
    let session_id: Option<SessionId> = match non_empty(&a.session) {
        Some(q) => Some(state.resolve(q)?),
        None => None,
    };
    let id = TaskId(tx.next_id(state, Table::Task));
    let task = Task {
        id,
        project_id: Some(project_id),
        title: a.title.clone(),
        status,
        blocked_on,
        today: a.today.then_some(now.local_day),
        session_id,
        note: non_empty(&a.note).map(str::to_string),
        who: Some(who),
        due,
        priority,
        created_at: now.wall,
        updated_at: now.wall,
        done_at: (status == TaskStatus::Done).then_some(now.wall),
        parent_id: parent.as_ref().map(|p| p.id),
        moved_at: now.wall,
        look_at: None,
    };
    let row = brain_row(
        state,
        tx,
        now,
        activity::new_task(&task.title, Some(&project_name)),
    );
    let data = row_json(state, &task);
    // A step added closed closes its parent when every step is closed and one is done.
    let closes_parent = !status.is_open()
        && parent
            .as_ref()
            .is_some_and(|p| steps_done(state, p.id, &task));
    let mut changes = vec![Change::Task(task), row];
    // A step added moves its parent.
    if let Some(mut p) = parent {
        let pid = p.id;
        if closes_parent {
            changes.extend(moved_to(state, tx, now, &p, TaskStatus::Done));
        } else {
            p.moved_at = now.wall;
            p.updated_at = now.wall;
            changes.push(Change::Task(p));
        }
        let detail = Some(format!("step {id}"));
        changes.push(history_row(
            state,
            tx,
            now,
            pid,
            HistoryKind::BrokeDown,
            detail,
        ));
    }
    tx.commit(state, changes)?;
    Ok(Done {
        text: format!("task #{id} added"),
        data,
    })
}

pub(crate) fn set(state: &mut State, tx: &mut Tx, now: &Now, a: &TaskSet) -> Result<Done, OpError> {
    let old = state
        .tasks
        .get(&TaskId(a.id))
        .cloned()
        .ok_or_else(|| OpError(format!("no task #{}", a.id)))?;
    if a.title.as_deref().is_some_and(|t| t.trim().is_empty()) {
        return Err(OpError("--title can't be empty".into()));
    }
    // Every task has someone on it, so an empty `--who` is refused rather than ignored.
    if a.who.as_deref().is_some_and(|w| w.trim().is_empty()) {
        return Err(OpError(
            "--who can't be empty; a task always has someone on it".into(),
        ));
    }
    // Every value is checked before any is applied.
    let given_status = a.status.as_deref().map(parse_status).transpose()?;
    let who = a.who.as_deref().map(parse_who).transpose()?;
    let priority = match a.priority.as_deref() {
        Some("") => Some(None),
        Some(p) => Some(Some(parse_priority(p)?)),
        None => None,
    };
    let due = a
        .due
        .as_deref()
        .map(|d| parse_due_text(d, now, "--due"))
        .transpose()?;
    let look = a
        .look
        .as_deref()
        .map(|d| parse_due_text(d, now, "--look"))
        .transpose()?;
    let blocks = a
        .blocks
        .as_deref()
        .map(|b| parse_blocks(state, old.id, b))
        .transpose()?;
    let session = match a.session.as_deref() {
        Some("") => Some(None),
        Some(q) => Some(Some(state.resolve(q)?)),
        None => None,
    };

    let mut t = old.clone();
    if let Some(title) = &a.title {
        t.title.clone_from(title);
    }
    if let Some(w) = who {
        t.who = Some(w);
    }
    if let Some(p) = priority {
        t.priority = p;
    }
    if let Some(d) = due {
        t.due = d;
    }
    if let Some(l) = look {
        t.look_at = l;
    }
    if let Some(s) = session {
        t.session_id = s;
    }
    if let Some(n) = &a.note {
        t.note = (!n.is_empty()).then(|| n.clone());
    }
    if let Some(b) = &a.blocked_on {
        t.blocked_on = (!b.is_empty()).then(|| b.clone());
        if !b.is_empty() && given_status.is_none() {
            t.status = TaskStatus::Blocked;
        }
    }
    if let Some(s) = given_status {
        t.status = s;
    }
    // `today` wins over `not_today`.
    if a.today {
        t.today = Some(now.local_day);
    } else if a.not_today {
        t.today = None;
    }
    if t.status != old.status {
        t.done_at = (t.status == TaskStatus::Done).then_some(now.wall);
    }
    // Bookkeeping (priority, today, due, note, session, look, blocks) doesn't move a task.
    if t.status != old.status || t.title != old.title || t.who != old.who {
        t.moved_at = now.wall;
    }

    let mut changes = Vec::new();
    if t != old {
        t.updated_at = now.wall;
        changes.push(Change::Task(t.clone()));
        if t.status != old.status {
            // The title as it was before this call.
            let text = activity::task_status(&old.title, old.status.as_str(), t.status.as_str());
            changes.push(brain_row(state, tx, now, text));
            if t.status == TaskStatus::Dropped {
                changes.push(history_row(state, tx, now, t.id, HistoryKind::Pruned, None));
            }
            changes.extend(status_follows(state, tx, now, &old, &t));
        }
        if t.today.is_some() && t.today != old.today {
            let text = activity::added_to_today(&t.title);
            changes.push(brain_row(state, tx, now, text));
        }
    }
    // A set of its own: it leaves the task's row alone.
    if let Some(b) = blocks
        && b.as_slice() != state.blocks_of(t.id)
    {
        changes.push(Change::Blocks {
            task_id: t.id,
            blocks: b,
        });
    }
    tx.commit(state, changes)?;
    Ok(Done {
        text: "ok".into(),
        data: row_json(state, &t),
    })
}

/// `task skip ID`: the user stepped around an open task. A `skipped` row, nothing else.
pub(crate) fn skip(state: &mut State, tx: &mut Tx, now: &Now, id: TaskId) -> Result<Done, OpError> {
    let t = state
        .tasks
        .get(&id)
        .ok_or_else(|| OpError(format!("no task #{id}")))?;
    if !t.status.is_open() {
        return Err(OpError(format!(
            "task #{id} is {}; only an open task can be skipped",
            t.status
        )));
    }
    let data = row_json(state, t);
    let row = history_row(state, tx, now, id, HistoryKind::Skipped, None);
    tx.commit(state, vec![row])?;
    Ok(Done {
        text: "ok".into(),
        data,
    })
}

/// How many history rows `task show` lists.
const SHOWN_HISTORY: usize = 10;
/// How many days without movement make an open task stalled.
const STALLED_DAYS: i64 = 7;

/// Whole days since `t` last moved, when that makes it stalled: open, not on someone else
/// (`waiting`, `blocked`), and at least [`STALLED_DAYS`]. This reads `moved_at` alone.
fn stalled_days(t: &Task, now: &Now) -> Option<i64> {
    let open = t.status.is_open() && !matches!(t.status, TaskStatus::Waiting | TaskStatus::Blocked);
    let days = now.wall.0.saturating_sub(t.moved_at.0) / crate::time::DAY;
    (open && days >= STALLED_DAYS).then_some(days)
}

/// `task show ID`: the task, what it blocks, its look day, its steps and its last history
/// rows, as text and as data.
pub(crate) fn show(state: &State, now: &Now, id: TaskId) -> Result<Done, OpError> {
    let t = state
        .tasks
        .get(&id)
        .ok_or_else(|| OpError(format!("no task #{id}")))?;
    let project = t
        .project_id
        .and_then(|p| state.projects.get(&p))
        .map(|p| p.name.as_str());
    let stalled = stalled_days(t, now);
    let mut head = vec![format!("#{} {}", t.id, t.title), t.status.to_string()];
    head.extend(project.map(str::to_string));
    head.extend(t.who.map(|w| format!("on {w}")));
    head.extend(stalled.map(|d| format!("stalled {d}d")));
    let mut lines = vec![head.join(" · ")];

    let blocks: Vec<(TaskId, Option<&str>)> = state
        .blocks_of(id)
        .iter()
        .map(|b| (*b, state.tasks.get(b).map(|o| o.title.as_str())))
        .collect();
    if !blocks.is_empty() {
        let named: Vec<String> = blocks
            .iter()
            .map(|(b, title)| match title {
                Some(title) => format!("#{b} {title}"),
                None => format!("#{b}"),
            })
            .collect();
        lines.push(format!("  blocks: {}", named.join(", ")));
    }
    if let Some(d) = t.look_at {
        lines.push(format!("  look again: {d}"));
    }
    let mut steps = state.steps_of(id);
    steps.sort_by_key(|s| s.id);
    if !steps.is_empty() {
        lines.push("  steps:".into());
        for s in &steps {
            lines.push(format!("    #{} {} · {}", s.id, s.title, s.status));
        }
    }
    let history = state.history_of(id, SHOWN_HISTORY);
    if !history.is_empty() {
        lines.push("  history (newest first):".into());
        for e in &history {
            let at = crate::time::local_format(e.at, &now.tz, "%Y-%m-%d %H:%M");
            let detail = e
                .detail
                .as_deref()
                .map(|d| format!(" {d}"))
                .unwrap_or_default();
            lines.push(format!("    {at} {}{detail}", e.kind));
        }
    }

    let data = json!({
        "task": row_json(state, t),
        "stalled_days": stalled,
        "blocks": blocks
            .iter()
            .map(|(b, title)| json!({"id": b, "title": title}))
            .collect::<Vec<_>>(),
        "steps": steps.iter().map(|s| row_json(state, s)).collect::<Vec<_>>(),
        "history": history
            .iter()
            .map(|e| serde_json::to_value(e).unwrap_or_default())
            .collect::<Vec<_>>(),
    });
    Ok(Done {
        text: lines.join("\n"),
        data,
    })
}

pub(crate) fn note(
    state: &mut State,
    tx: &mut Tx,
    now: &Now,
    text: &str,
    project: Option<&str>,
    kind: Option<&str>,
) -> Result<Done, OpError> {
    if text.trim().is_empty() {
        return Err(OpError("a note needs some text".into()));
    }
    let kind = kind
        .filter(|k| !k.is_empty())
        .unwrap_or(NoteKind::FACT)
        .to_string();
    let wanted = project.filter(|p| !p.is_empty());
    let found = wanted.and_then(|p| project_named(state, p)).map(|p| p.id);
    let reply = match (wanted, found) {
        (Some(p), None) => format!("noted (no project '{p}'; saved without one)"),
        _ => "noted".to_string(),
    };
    let note = Note {
        id: NoteId(tx.next_id(state, Table::Note)),
        project_id: found,
        kind: NoteKind(kind.clone()),
        text: text.to_string(),
        created_at: now.wall,
    };
    let row = brain_row(state, tx, now, activity::noted(&kind, text));
    let data = serde_json::to_value(&note).unwrap_or_default();
    tx.commit(state, vec![Change::Note(note), row])?;
    Ok(Done { text: reply, data })
}
