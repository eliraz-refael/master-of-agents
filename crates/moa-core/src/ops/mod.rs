//! One handler per verb. Every handler validates its input, builds its changes, then makes
//! one `tx.commit`: an `Err` has applied nothing.

pub mod adopt;
pub mod bar;
pub mod day;
pub mod groups;
pub mod launch;
pub mod layout;
pub mod projects;
pub mod read;
pub mod send;
pub mod sessions;
pub mod suggestions;
pub mod tasks;
pub mod term;
pub mod worktree;

use crate::Now;
use crate::core::Tx;
use crate::effect::Effect;
use crate::model::TaskId;
use crate::op::{Done, Op, OpError};
use crate::state::{Caller, State};

/// Runs `op`. What moa's log is told besides goes in `logs`, whatever the answer, as do the
/// keep-awake switch's effects.
pub(crate) fn run(
    state: &mut State,
    tx: &mut Tx,
    caller: &Caller,
    op: Op,
    now: &Now,
    logs: &mut Vec<Effect>,
) -> Result<Done, OpError> {
    match op {
        Op::GroupAdd { path } => groups::add(state, tx, now, &path),
        Op::GroupRename { old, new } => groups::rename(state, tx, now, &old, &new),
        Op::GroupRm { path } => groups::rm(state, tx, &path),
        Op::GroupFold { path, collapsed } => groups::fold(state, tx, &path, collapsed),
        Op::BarSet { commands, user } => bar::set(state, tx, commands, user),
        Op::ConsoleAuto { on } => crate::central::channel::set_auto(state, tx, on),
        Op::ConsoleSleepAfter { value } => crate::sleep::set_after(state, tx, value.as_deref()),
        Op::SessionLs { all } => sessions::ls(state, now, all),
        Op::SessionSet { q, title, group } => {
            sessions::set(state, tx, now, &q, title.as_deref(), group.as_deref())
        }
        Op::SessionArchive { qs } => sessions::archive(state, tx, now, &qs, logs),
        Op::SessionClose { q } => sessions::close(state, tx, now, &q, logs),
        Op::SessionSleep {
            qs,
            idle_ms,
            dry_run,
        } => sessions::sleep(state, tx, now, &qs, idle_ms, dry_run, logs),
        Op::SessionFind { q } => read::find(state, now, &q),
        Op::TaskLs { project, all } => tasks::ls(state, now, project.as_deref(), all),
        Op::TaskAdd(a) => tasks::add(state, tx, now, &a),
        Op::TaskSet(a) => tasks::set(state, tx, now, &a),
        Op::TaskSkip { id } => tasks::skip(state, tx, now, TaskId(id)),
        Op::TaskShow { id } => tasks::show(state, now, TaskId(id)),
        Op::NoteAdd {
            text,
            project,
            kind,
        } => tasks::note(state, tx, now, &text, project.as_deref(), kind.as_deref()),
        Op::ProjectShow { name } => projects::show(state, now, &name),
        Op::ProjectAdd {
            name,
            path,
            summary,
        } => projects::add(state, tx, now, &name, &path, summary.as_deref()),
        Op::ProjectSet {
            name,
            status,
            look,
            hint,
        } => projects::set(
            state,
            tx,
            now,
            &name,
            status.as_deref(),
            look.as_deref(),
            hint.as_deref(),
        ),
        Op::ProjectRename { name, new, path } => {
            projects::rename(state, tx, now, &name, &new, path.as_deref())
        }
        Op::Brief(_) => read::brief(state, now),
        Op::Attention(_) => read::attention(state, now),
        Op::Suggest {
            text,
            actions,
            task,
            choices,
        } => suggestions::suggest(state, tx, now, &text, &actions, task, &choices),
        Op::SuggestionAnswer { id, answer } => {
            suggestions::answer(state, tx, caller, now, id, answer, logs)
        }
        Op::SuggestionChoose { id, choice } => {
            suggestions::choose(state, tx, caller, now, id, &choice, logs)
        }
        Op::SuggestionLs(_) => suggestions::ls(state),
        Op::PlanDraft {
            lines,
            spares,
            offer,
        } => day::draft(state, tx, caller, now, lines, spares, offer),
        Op::PlanShow(_) => day::show(state),
        Op::PlanAccept {
            day,
            seen,
            lines,
            offer,
        } => day::accept(state, tx, caller, now, &day, seen, &lines, offer),
        Op::PlanNone { day } => day::none(state, tx, caller, now, &day),
        Op::TermName { target, name } => term::name(state, tx, &target, &name),
        Op::TermNote { target, note } => term::note(state, tx, &target, &note),
        Op::TermTimeout { target, after_ms } => term::timeout(state, tx, now, &target, after_ms),
        Op::WorktreeAccounts { folder } => worktree::accounts(state, caller, &folder),
        Op::Peers(_) => crate::asks::peers(state, caller, now),
        Op::Asks(_) => crate::asks::list(state, caller, now),
        Op::Conversations { words } => Ok(crate::conversations::list(state, now, &words)),
        Op::Send {
            session,
            text,
            task,
        } => {
            let a = send::SendArgs {
                session: &session,
                text: &text,
                task,
            };
            send::send(state, tx, caller, now, &a, logs)
        }
        Op::Caffeinate { to } => crate::caffeinate::by_hand(state, now, to.as_deref(), logs),
        // `handle` answers these with the link, or moa's agent; they are never run as ops.
        Op::TmuxEnsure { .. }
        | Op::SessionOpen { .. }
        | Op::SessionFocus { .. }
        | Op::SessionResume { .. }
        | Op::SessionAdopt { .. }
        | Op::SessionRestart { .. }
        | Op::WorktreeNew { .. }
        | Op::TermOpen { .. }
        | Op::TermShow { .. }
        | Op::TermLs(_)
        | Op::TermClose { .. }
        | Op::UiPanel { .. }
        | Op::UiHere { .. }
        | Op::UiClose(_)
        | Op::UiSelectView { .. }
        | Op::LayoutList(_)
        | Op::LayoutShow { .. }
        | Op::LayoutSet { .. }
        | Op::LayoutApply { .. }
        | Op::Goto { .. }
        | Op::ConsolePrompt { .. }
        | Op::ConsoleCancel(_)
        | Op::ConsolePage { .. }
        | Op::ConsoleNew(_)
        | Op::PlanAsk(_)
        | Op::ConsoleCommand { .. }
        | Op::ConsolePermission { .. }
        | Op::ConsoleAccount { .. }
        | Op::Ask { .. }
        | Op::Reply { .. } => Err(OpError("moa can't answer that here".into())),
        // The text is fixed: a panic message reaches the log.
        Op::DebugPanic => panic!("debug.panic was asked for"),
    }
}

/// An activity row written by the brain, as the spike's triggers did.
pub(crate) fn brain_row(
    state: &State,
    tx: &mut Tx,
    now: &Now,
    text: String,
) -> crate::change::Change {
    use crate::model::{ActivityId, ActivityRow, ActivityWho};
    crate::change::Change::Activity(ActivityRow {
        id: ActivityId(tx.next_id(state, crate::state::Table::Activity)),
        at: now.wall,
        who: ActivityWho::Brain,
        text,
        ref_kind: None,
        ref_id: None,
    })
}

/// The project named `name`, ignoring case and surrounding spaces (names are stored
/// trimmed).
pub(crate) fn project_named<'a>(state: &'a State, name: &str) -> Option<&'a crate::model::Project> {
    let want = name.trim().to_lowercase();
    state.projects().find(|p| p.name.to_lowercase() == want)
}
