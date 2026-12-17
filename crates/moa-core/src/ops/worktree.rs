//! `worktree.new`: a new git worktree on a new branch, and a fresh session in it. [`new`]
//! checks everything it can and asks the daemon to run git ([`Effect::Git`]); [`made`] takes
//! git's answer, records the worktree, makes a project of a repository that wasn't one, and
//! opens the session as `open` does, its reply held until the tab is up. Once git has made a
//! worktree it is recorded and the answer names its folder, whatever becomes of the session.

use std::cmp::Reverse;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::launch::{NO_ACCOUNT, OpenArgs, check_open, hold, open, open_account, said_over, warn};
use super::project_named;
use super::projects::{self, project_for};
use super::term::{Tell, told};
use crate::Now;
use crate::change::Change;
use crate::core::{Tx, cant_save, cant_save_now, post_commit};
use crate::effect::Effect;
use crate::model::{CreatedBy, ProjectId, Session, Workspace, WorkspaceId};
use crate::op::{ConnId, Done, OpError};
use crate::state::{Caller, State, Table};
use crate::tmux::link::Said;
use crate::worktree::{
    GitAsk, GitDone, branch_name, in_main, main_checkout, note, project_of, said, session_dir,
    worktree_dir,
};

const NEEDS_ONE: &str = "worktree new needs a project or a folder";

/// The branch the accounts' checks use before one is typed: they look at the folder the
/// worktree goes under, which no branch name changes.
const STAND_IN: &str = "new-worktree";

/// What `worktree.new` was asked.
pub(crate) struct NewArgs {
    pub project: Option<String>,
    pub folder: Option<PathBuf>,
    pub name: String,
    /// The account the user chose; none leaves it to [`account_for`].
    pub account: Option<String>,
    /// The tab comes to the screen once it is bound (not `bg`).
    pub focus: bool,
}

/// A `worktree.new` waiting for its git job.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct WorktreeJob {
    /// Whom to tell how it turned out; nobody once the caller's connection closed.
    pub tell: Tell,
    /// The project asked for, or the one the folder is in; `None` when the repository is to
    /// become one.
    pub project: Option<ProjectId>,
    /// The folder git is asked from.
    pub folder: PathBuf,
    pub branch: String,
    /// The account the session opens under, chosen before git ran ([`account_for`]).
    pub account: String,
    pub created_by: CreatedBy,
    pub focus: bool,
}

/// `worktree.new`: checked, then one git job, whose answer [`made`] takes. A refusal is told
/// at once, and nothing is made.
pub(crate) fn new(
    state: &mut State,
    now: &Now,
    caller: &Caller,
    args: NewArgs,
    tell: Tell,
) -> Vec<Effect> {
    let (project, folder, branch, account) = match checked(state, now, caller, &args) {
        Ok(found) => found,
        Err(e) => return told(state, Some(tell), Err(e)).into_iter().collect(),
    };
    state.last_worktree_job += 1;
    let job = state.last_worktree_job;
    let ask = GitAsk {
        job,
        folder: folder.clone(),
        branch: branch.clone(),
    };
    let created_by = match caller {
        Caller::Moa => CreatedBy::Moa,
        Caller::Session(..) => CreatedBy::Agent,
        Caller::Unknown { .. } => CreatedBy::You,
    };
    let waiting = WorktreeJob {
        tell,
        project,
        folder,
        branch,
        account,
        created_by,
        focus: args.focus,
    };
    state.worktree_jobs.insert(job, waiting);
    vec![Effect::Git(ask)]
}

/// What `new` checks before it asks git: the branch, the repository's project and folder,
/// that `open` would take the session in the new worktree, and that moa can save what git
/// makes. The project, the folder (canonical), the branch and the account.
fn checked(
    state: &State,
    now: &Now,
    caller: &Caller,
    args: &NewArgs,
) -> Result<(Option<ProjectId>, PathBuf, String, String), OpError> {
    // git takes the branch as an argument: only a name `branch_name` accepted goes to it.
    let branch = branch_name(&args.name).map_err(OpError)?;
    let (project, folder) = place(state, args.project.as_deref(), args.folder.as_deref())?;
    let opens_in = opens_in(state, project, &folder, &branch)?;
    let asked = OpenArgs {
        path: &opens_in,
        account: None,
        title: Some(&branch),
        group: None,
        prompt: None,
        project,
    };
    let account = match args.account.as_deref() {
        // The user's pick: `open`'s checks for it alone decide, and its refusal is told.
        Some(given) => {
            check_open(
                state,
                &OpenArgs {
                    account: Some(given),
                    ..asked
                },
            )?;
            given.to_string()
        }
        None => account_for(state, caller, &asked)?,
    };
    if let Some(refused) = cant_save(state, now.wall) {
        return Err(refused);
    }
    Ok((project, folder, branch, account))
}

/// The repository asked for: its project (none when the repository is to become one) and the
/// folder git is asked from (canonical).
fn place(
    state: &State,
    project: Option<&str>,
    folder: Option<&Path>,
) -> Result<(Option<ProjectId>, PathBuf), OpError> {
    match (project, folder) {
        (Some(name), None) => {
            let p = projects::matching(state, name)?;
            let dir = state
                .project_dir(p.id)
                .ok_or_else(|| OpError(format!("no folder for {}", p.name)))?;
            Ok((Some(p.id), dir.to_path_buf()))
        }
        // git is asked from the folder itself. A folder inside one of the repository's
        // worktrees has the project of the same folder in the main checkout, unless a
        // project is registered at that worktree ([`project_of`]).
        (None, Some(folder)) => {
            let folder = (state.deps().canonical)(folder);
            let project = project_of(&projects::project_folders(state), &folder);
            Ok((project, folder))
        }
        _ => Err(OpError(NEEDS_ONE.into())),
    }
}

/// The folder the session opens in, for the checks that come before git: git makes the
/// worktree under the repository's main checkout, found as far as the core can tell
/// ([`main_checkout`]). Without one, it is the folder asked from, and git says the rest.
/// Refused when the repository would become a project this brain may not make.
fn opens_in(
    state: &State,
    project: Option<ProjectId>,
    folder: &Path,
    branch: &str,
) -> Result<PathBuf, OpError> {
    let mapped = in_main(folder);
    let main = main_checkout(&mapped, state.deps().is_dir);
    if project.is_none() {
        // It will become a project, for its main checkout: one this brain may make.
        projects::folder(state, main.as_deref().unwrap_or(&mapped))?;
    }
    Ok(main.map_or_else(|| folder.to_path_buf(), |m| worktree_dir(&m, branch)))
}

/// Whether `open` would take `asked` under account `name`.
fn takes(state: &State, asked: &OpenArgs, name: &str) -> bool {
    let named = OpenArgs {
        account: Some(name),
        ..*asked
    };
    check_open(state, &named).is_ok()
}

/// The accounts `open` would take for `asked`, in the config's order.
fn eligible(state: &State, asked: &OpenArgs) -> Vec<String> {
    let names = state.config().accounts.keys().map(|n| n.to_string());
    names.filter(|n| takes(state, asked, n)).collect()
}

/// `worktree.accounts`: what the new-worktree popup offers for the repository at `folder`.
/// The data's `pick` is the account [`account_for`] gives (null when it refuses); its
/// `accounts` are that one first, then the others `open` would take, in the config's order.
/// The branch isn't known yet: the checks don't depend on it, so a stand-in is used.
pub(crate) fn accounts(state: &State, caller: &Caller, folder: &Path) -> Result<Done, OpError> {
    let (project, folder) = place(state, None, Some(folder))?;
    let opens_in = opens_in(state, project, &folder, STAND_IN)?;
    let asked = OpenArgs {
        path: &opens_in,
        account: None,
        title: None,
        group: None,
        prompt: None,
        project,
    };
    let pick = account_for(state, caller, &asked).ok();
    let mut accounts: Vec<String> = pick.iter().cloned().collect();
    accounts.extend(
        eligible(state, &asked)
            .into_iter()
            .filter(|n| Some(n) != pick.as_ref()),
    );
    Ok(Done {
        text: accounts.join(", "),
        data: json!({ "pick": pick, "accounts": accounts }),
    })
}

/// The account the session opens under, the first of these that `open` would take for
/// `asked`'s folder ([`check_open`]): the asking session's, the account of the project's
/// most recent session whose account can open there, the brain's `open_account`, and, when
/// the brain names none, the only account `open` would take there (with two or more moa
/// doesn't guess). A session without an account, or with one `open` would refuse, is passed
/// over. A named `open_account` that `open` refuses is not: its refusal is `open`'s. With
/// none, the refusal is `open`'s own for no account given.
fn account_for(state: &State, caller: &Caller, asked: &OpenArgs) -> Result<String, OpError> {
    let takes = |name: &str| takes(state, asked, name);
    let asker = match caller {
        Caller::Session(id, _) => state.session(*id).and_then(|s| s.account.clone()),
        _ => None,
    };
    // The project's sessions, newest first: by `activity_at` (`created_at` for one with
    // none, as sleep counts it), then `created_at`; a tie on both keeps the order iterated.
    let mut mine: Vec<&Session> = state
        .sessions()
        .filter(|s| asked.project.is_some() && s.project_id == asked.project)
        .collect();
    mine.sort_by_key(|s| Reverse((s.activity_at.unwrap_or(s.created_at), s.created_at)));
    let recent = mine.into_iter().filter_map(|s| s.account.clone());
    let default = open_account(state);
    let unset = default.is_none();
    if let Some(name) = asker
        .into_iter()
        .chain(recent)
        .chain(default)
        .find(|n| takes(n))
    {
        return Ok(name);
    }
    // Only when the brain names none: a named one that `open` refuses is a mistake in
    // moa.toml, and is told as `open` tells it.
    if unset {
        let mut only = eligible(state, asked).into_iter();
        if let (Some(only), None) = (only.next(), only.next()) {
            return Ok(only);
        }
    }
    let none_given = OpenArgs {
        account: None,
        ..*asked
    };
    match check_open(state, &none_given) {
        Err(refusal) => Err(refusal),
        // `open_account` was among the candidates above, so it can't be taken here.
        Ok(()) => Err(OpError(NO_ACCOUNT.into())),
    }
}

/// git's answer to job `done.job`. A refusal is told, and nothing is recorded. A worktree
/// made is, in one commit: its project (the waiting one, else a new one for the repository),
/// a session opened in it as `open` opens one, and its record, kept whether the session
/// opened or not. The caller hears once the tab is up: the worktree's sentence, then the
/// launch's answer.
pub(crate) fn made(state: &mut State, now: &Now, done: GitDone) -> Vec<Effect> {
    let Some(job) = state.worktree_jobs.remove(&done.job) else {
        return vec![warn(format!(
            "git answered job {}, which nothing was waiting for",
            done.job
        ))];
    };
    let deps = state.deps().clone();
    let made = match done.result {
        Ok(made) => made,
        Err(refusal) => {
            let text = refusal.text(&deps.home, deps.canonical);
            return told(state, Some(job.tell), Err(OpError(text)))
                .into_iter()
                .collect();
        }
    };
    let said = said(&made, now.wall, &deps.home, deps.canonical);
    // The worktree is there, but nothing about it can be saved: nothing is tried, and the
    // answer says so.
    if let Some(why) = cant_save_now(state, now.wall) {
        let text =
            format!("{said} · but {why}: the worktree isn't recorded and no session was opened");
        let mut fx = vec![not_recorded(done.job)];
        fx.extend(told(state, Some(job.tell), Err(OpError(text))));
        return fx;
    }
    let mut tx = Tx::new(now);
    // A project a reload dropped meanwhile is as if none had been asked.
    let project = job
        .project
        .filter(|id| state.projects().any(|p| p.id == *id))
        .or_else(|| new_project(state, &mut tx, now, &made.main))
        .or_else(|| project_for(state, &made.path));
    // The project's own folder inside the worktree, when it has one there.
    let inside = project
        .and_then(|id| state.project_dir(id))
        .map_or_else(|| made.main.clone(), Path::to_path_buf);
    let dir = session_dir(&made.main, &made.path, &inside, deps.is_dir);
    let asked = OpenArgs {
        path: &dir,
        account: Some(&job.account),
        title: Some(&made.branch),
        group: None,
        prompt: None,
        project,
    };
    let opened = open(state, &mut tx, now, &asked);
    // The store keeps one row a folder. A folder moa made a worktree in before (removed since,
    // or git would have refused it) keeps its row's id, and the new worktree replaces it.
    let path = made.path.display().to_string();
    let id = match state.workspaces().find(|w| w.path == path) {
        Some(before) => before.id,
        None => WorkspaceId(tx.next_id(state, Table::Workspace)),
    };
    let record = Workspace {
        id,
        path,
        repo: made.main.display().to_string(),
        branch: made.branch.clone(),
        base_ref: made.base_ref.clone(),
        base_commit: made.base_commit.clone(),
        created_by: job.created_by,
        project_id: project,
        session_id: opened.as_ref().ok().map(|(id, _)| *id),
        created_at: now.wall,
    };
    let mut fx = Vec::new();
    // The session (and a new project) went into `tx` first; the record, which names the
    // session, follows it into the same `Tx`, and the store saves them together. Its commit
    // fails alone only for a row it replaces that this build can't read (an unknown row): a
    // fresh id is never one, and a write refusal at this moment was looked for above and would
    // already have refused the session's commit.
    if tx.commit(state, vec![Change::Workspace(record)]).is_err() {
        fx.push(not_recorded(done.job));
    }
    // What a script reads: the worktree's folder, branch and start, its session, and what
    // the sentence adds after the folder.
    let data = |session| {
        json!({
            "path": made.path.display().to_string(),
            "branch": made.branch,
            "base": made.base_ref,
            "session": session,
            "note": note(&made, now.wall, &deps.home, deps.canonical),
        })
    };
    match opened {
        Ok((id, window)) => {
            let said = Said {
                text: said,
                data: data(Some(id)),
            };
            fx.extend(hold(state, tx, id, window, job.tell, job.focus, Some(said)));
        }
        Err(e) => {
            fx.extend(post_commit(state, tx));
            let said = Said {
                text: said,
                data: data(None),
            };
            let answer = said_over(Some(&said), Err(e));
            fx.extend(told(state, Some(job.tell), answer));
        }
    }
    fx
}

/// The log's line for a worktree whose record wasn't saved: its job's number only.
fn not_recorded(job: u64) -> Effect {
    warn(format!("the record of git job {job} was not saved"))
}

/// A new project for the repository whose main checkout is `main`, named after its last
/// folder, numbered when that name is taken; `None` when this brain may not have a project
/// there now, or a project already has the folder.
fn new_project(state: &mut State, tx: &mut Tx, now: &Now, main: &Path) -> Option<ProjectId> {
    let f = projects::folder(state, main).ok()?;
    let base = main.file_name()?.to_string_lossy().trim().to_string();
    if base.is_empty() {
        return None;
    }
    let mut name = base.clone();
    let mut n = 1;
    while project_named(state, &name).is_some() {
        n += 1;
        name = format!("{base} {n}");
    }
    projects::create(state, tx, now, &name, &f, None).ok()
}

/// `conn` closed: its jobs go on, telling nobody.
pub(crate) fn client_gone(state: &mut State, conn: ConnId) {
    for job in state.worktree_jobs.values_mut() {
        if matches!(job.tell, Tell::Reply(c, _) if c == conn) {
            job.tell = Tell::Quiet;
        }
    }
}
