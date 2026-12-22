//! `send SESSION TEXT [--task ID]` (task coach §5): hands work to an agent session and
//! returns at once. Unlike `ask` it saves no ask, frames no marker and waits for nothing: the
//! session's reports come back to moa as reports always do.
//!
//! - A live session has TEXT typed into its tab as an ask is ([`asks::queue_send`]): pasted,
//!   its Enter half a second later.
//! - An asleep or ended one is resumed with TEXT as its first prompt (after `--` in its argv;
//!   `claude --resume ID PROMPT` takes one), through resume's own checks and pane query, told
//!   nobody ([`Tell::Quiet`]): its refusals after the reply go to moa's log.
//! - `new` opens a fresh session in the task's project folder, with the default account,
//!   TEXT its first prompt.
//!
//! Its one commit holds a `handed` row (with `--task`), a system line in moa's feed and an
//! activity row, all `sent 'TITLE' to SESSION`; nothing is typed or launched unless it is
//! saved. As an op it runs in `ops::run`, so a suggestion's yes can run it too; a launch goes
//! out after the commit ([`Tx::after`]).

use std::path::Path;

use serde_json::json;

use super::launch::{self, OpenArgs, Resume, ResumeAsk, warn};
use super::tasks::history_row;
use super::term::Tell;
use crate::Now;
use crate::asks::{self, ASK_TEXT_MAX};
use crate::central::{self, feed};
use crate::change::Change;
use crate::core::{Tx, post_commit};
use crate::effect::Effect;
use crate::model::{ActivityWho, AskTarget, HistoryKind, SessionId, Task, TaskId};
use crate::op::{Done, OpError};
use crate::state::{Caller, State};
use crate::text::{cut, one_line};
use crate::tmux::focus::bound_pane;
use crate::tmux::link::{Asked, LaunchKind, Launching};
use crate::tmux::panes::list_panes;

/// The SESSION that opens a fresh session in the task's project folder.
pub const NEW: &str = "new";
/// How much of TEXT names a send with no task, in its lines.
pub const TITLE_CUT: usize = 40;

const EMPTY: &str = "there's nothing to send";
const TO_MOA: &str = "send hands work to an agent session; moa is the one sending";
const NEW_NEEDS_TASK: &str =
    "send new needs --task ID: the task's project folder is where it opens";

/// Who sends, and what: `send`'s words once parsed.
pub(crate) struct SendArgs<'a> {
    pub session: &'a str,
    pub text: &'a str,
    pub task: Option<i64>,
}

/// `send SESSION TEXT [--task ID]`. A refusal has saved nothing and typed nothing; a resume's
/// checks that mark `resume_failed` are said in `logs`, as `resume`'s own are.
pub(crate) fn send(
    state: &mut State,
    tx: &mut Tx,
    caller: &Caller,
    now: &Now,
    a: &SendArgs,
    logs: &mut Vec<Effect>,
) -> Result<Done, OpError> {
    let text = asks::clean(a.text);
    if text.is_empty() {
        return Err(OpError(EMPTY.into()));
    }
    if text.chars().count() > ASK_TEXT_MAX {
        return Err(OpError(format!(
            "a send is at most {ASK_TEXT_MAX} characters; point to a file instead"
        )));
    }
    let task = match a.task {
        Some(id) => Some(
            state
                .tasks
                .get(&TaskId(id))
                .cloned()
                .ok_or_else(|| OpError(format!("no task #{id}")))?,
        ),
        None => None,
    };
    let sent = Sent {
        text: &text,
        task: task.as_ref(),
        who: match caller {
            Caller::Moa => ActivityWho::Brain,
            _ => ActivityWho::You,
        },
    };
    if a.session.trim().eq_ignore_ascii_case(NEW) {
        return send_new(state, tx, now, &sent, logs);
    }
    let id = match state.peer(a.session)? {
        AskTarget::Session(id) => id,
        AskTarget::Moa => return Err(OpError(TO_MOA.into())),
    };
    if state.is_live(id) && bound_pane(state, id).is_some() {
        return queued(state, tx, now, &sent, id);
    }
    // Asleep, ended, or bound to a tab moa hasn't reconciled: resume's checks decide.
    let mut checks = Tx::new(now);
    let checked = launch::resume(
        state,
        &mut checks,
        logs,
        &id.to_string(),
        LaunchKind::Resume,
        None,
    );
    logs.extend(post_commit(state, checks));
    match checked? {
        // A tab moa tracks, its session not live (it ended, sleeps or is archived): there's
        // no resume to give it the text, and it wouldn't take it typed.
        Resume::Running(id, _) if !state.is_live(id) => Err(OpError(format!(
            "{}'s tab is still open but it isn't running; close the tab or start it there, then send again",
            name_of(state, id)
        ))),
        Resume::Running(id, _) => queued(state, tx, now, &sent, id),
        Resume::Waiting(id) => Err(OpError(format!(
            "{} is starting; send again once it's running",
            name_of(state, id)
        ))),
        Resume::Check(checked) => {
            let name = name_of(state, checked.id);
            let id = checked.id;
            commit(state, tx, now, &sent, id, &name)?;
            let ask = ResumeAsk {
                tell: Tell::Quiet,
                prompt: Some(text.clone()),
                checked,
                kind: LaunchKind::Resume,
                focus: false,
                via_focus: false,
            };
            match state.tmux.ask(Asked::Resume(ask), list_panes()) {
                Some(query) => tx.after(query),
                // `resume`'s checks found the link up: it went since, in this very input.
                None => logs.push(warn(format!("a send to {name} wasn't resumed: no link"))),
            }
            Ok(done(&name, id, &sent, false))
        }
    }
}

/// What a send hands over, and who sends it.
struct Sent<'a> {
    text: &'a str,
    task: Option<&'a Task>,
    who: ActivityWho,
}

impl Sent<'_> {
    /// What its lines call it: the task's title, else the start of its text on one line.
    fn title(&self) -> String {
        match self.task {
            Some(t) => t.title.clone(),
            None => cut(&one_line(self.text), TITLE_CUT),
        }
    }
}

/// What a send's lines call session `id`: as an ask does, its title else its handle.
fn name_of(state: &State, id: SessionId) -> String {
    state.label_of(AskTarget::Session(id))
}

/// A send to live session `id`: its rows saved, it waits in line with the asks to `id` and
/// is typed as its next prompt once `id` is free ([`asks::queue_send`]), never at a menu or
/// over an ask or another send. The answer says whether it goes now or waits.
fn queued(
    state: &mut State,
    tx: &mut Tx,
    now: &Now,
    sent: &Sent,
    id: SessionId,
) -> Result<Done, OpError> {
    let name = name_of(state, id);
    commit(state, tx, now, sent, id, &name)?;
    let at_once = asks::queue_send(state, id, sent.text, &sent.title(), now.wall, false);
    Ok(done(&name, id, sent, !at_once))
}

/// `send new --task ID`: a fresh session in the task's project folder, opened by `open` with
/// the folder's default account and TEXT as its first prompt, told nobody. `open` saves the
/// session first; this send's own rows follow in the same transaction.
fn send_new(
    state: &mut State,
    tx: &mut Tx,
    now: &Now,
    sent: &Sent,
    logs: &mut Vec<Effect>,
) -> Result<Done, OpError> {
    let task = sent.task.ok_or_else(|| OpError(NEW_NEEDS_TASK.into()))?;
    let project = task.project_id.ok_or_else(|| {
        OpError(format!(
            "task #{} has no project, so there's no folder to open in",
            task.id
        ))
    })?;
    let dir = state.project_dir(project).map(Path::to_path_buf);
    let dir = dir.ok_or_else(|| {
        let name = state.projects.get(&project).map(|p| p.name.as_str());
        OpError(format!(
            "project {} has no folder to open in",
            name.unwrap_or("?")
        ))
    })?;
    let args = OpenArgs {
        path: &dir,
        account: None,
        title: None,
        group: None,
        prompt: Some(sent.text),
        project: None,
    };
    let (id, window) = launch::open(state, tx, now, &args)?;
    state.tmux.wait_open(
        id,
        Launching {
            reply: Some(Tell::Quiet),
            kind: LaunchKind::Open,
            focus: false,
            waiters: Vec::new(),
            launched_at: tx.wall,
            said: None,
        },
    );
    tx.after(window);
    let name = name_of(state, id);
    // The session is saved and its tab on its way: a refusal now would deny both. It can't
    // come in practice (the refusals `open`'s own commit passed are the only ones), so it is
    // only logged.
    if let Err(OpError(why)) = commit(state, tx, now, sent, id, &name) {
        logs.push(warn(format!("a send's handed row wasn't saved: {why}")));
    }
    Ok(done(&name, id, sent, false))
}

/// The send's one commit: its `handed` row (with a task), its system line in moa's feed
/// (when moa has a thread to write it in), and its activity row, which names session `id`.
fn commit(
    state: &mut State,
    tx: &mut Tx,
    now: &Now,
    sent: &Sent,
    id: SessionId,
    name: &str,
) -> Result<(), OpError> {
    let line = format!("sent '{}' to {name}", sent.title());
    let mut changes = Vec::new();
    if let Some(t) = sent.task {
        let detail = Some(name.to_string());
        changes.push(history_row(
            state,
            tx,
            now,
            t.id,
            HistoryKind::Handed,
            detail,
        ));
    }
    changes.extend(lines(state, tx, now, line, sent.who, id));
    tx.commit(state, changes)
}

/// A send's `line`: in moa's feed, as a system line (when moa has a thread to write it in),
/// and as an activity row by `who` that names session `id`. For the caller to commit.
pub(crate) fn lines(
    state: &State,
    tx: &mut Tx,
    now: &Now,
    line: String,
    who: ActivityWho,
    id: SessionId,
) -> Vec<Change> {
    let mut changes = Vec::new();
    if let Some(thread) = central::card_thread(state) {
        let body = feed::text_body(&line);
        let row = feed::row(
            state,
            tx,
            now.wall,
            &thread,
            feed::kind::SYSTEM,
            None,
            body,
            None,
        );
        changes.push(Change::Feed(row));
    }
    let of = Some(("session", id.to_string()));
    changes.push(tx.activity_row(state, who, line, of));
    changes
}

/// The answer: `sent to NAME`, or `queued for NAME` while it waits for the session to be
/// free.
fn done(name: &str, id: SessionId, sent: &Sent, waits: bool) -> Done {
    let text = if waits {
        format!("queued for {name}")
    } else {
        format!("sent to {name}")
    };
    let task = sent.task.map(|t| t.id);
    Done {
        text,
        data: json!({ "session": id, "name": name, "task": task, "queued": waits }),
    }
}
