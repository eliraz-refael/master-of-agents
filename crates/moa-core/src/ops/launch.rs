//! Agents in new tabs of moa's terminal: `open`, `resume` and `restart` through one window
//! builder (R11), the answers once tmux says how each tab turned out, and `focus`.

use std::path::{Path, PathBuf};

use serde_json::json;

use super::projects::project_for;
use super::sessions::{NotKilled, agent_left, kill_checked, running_pane, unread_log};
use super::term::{Tell, told};
use crate::Now;
use crate::change::Change;
use crate::cockpit::build::tab_name;
use crate::cockpit::run::{CockpitOp, Held, queue, through_queue};
use crate::codex::{self, NOT_STARTED, RESUME_CWD};
use crate::config::{AccountConfig, AccountName};
use crate::conversations::{Found, IndexRow, find, is_moas_own, moas_own};
use crate::core::{Tx, finish_op, post_commit};
use crate::effect::{Effect, LogLevel, TmuxToken};
use crate::hooks::{asleep, lost_agent};
use crate::model::{
    Activity, AgentKind, Conversation, ConversationReason, Group, Lifecycle, Location, PaneBinding,
    ProjectId, Session, SessionId, TranscriptCheck, normalize_group_path, project_slot, safe_id,
};
use crate::op::{ConnId, Done, OpError, ReqId};
use crate::reconcile::{ServerRule, ThisServer};
use crate::route::{Route, route};
use crate::sleep::kill_tab;
use crate::state::State;
use crate::text::clean_line;
use crate::tmux::cmd::{Cmd, literal_format};
use crate::tmux::focus::{bound_pane, bound_session};
use crate::tmux::ids::PaneId;
use crate::tmux::link::{
    Asked, LaunchKind, Launching, Link, NO_TERMINAL, OPENED_FORMAT, OpenEnd, Said, Settled, log,
    ready, set_pane_option,
};
use crate::tmux::panes::{PaneInfo, list_panes};

/// How much of a title names its tab, as the spike cut it.
pub(super) const WINDOW_NAME_CUT: usize = 24;

const NOT_FULL: &str = "open needs a full path";
pub(crate) const NO_ACCOUNT: &str = "no account to open with: set open_account in moa.toml";
const NO_TAB: &str = "couldn't open a tab for it; see moa's log";
pub(super) const WENT_AWAY: &str = "moa's terminal went away before it opened";
const NOT_SAVED: &str = "moa couldn't save that session; nothing was opened, try again";
const LOST: &str = "moa lost that session; a tab may have opened for it, see moa's log";
/// A restart whose old agent couldn't be taken down: nothing was opened (R24).
const OLD_TAB_STAYED: &str =
    "its old tab couldn't be closed, so it wasn't restarted; see moa's log";
const ELSEWHERE: &str = "it's running in another app right now; close it there first";
const OTHER_TERMINAL: &str =
    "it's running in another moa terminal; use it there, or close it there first";
const NO_CONVERSATION: &str =
    "moa doesn't know which conversation it had; start it fresh with moactl open";
const NOT_LISTED: &str =
    "the account its conversation was recorded in isn't in moa.toml; add it there to resume";
const KNOWN: &str = "moa already knows that one; resume it without --account";
const NO_CALLER_FOLDER: &str =
    "run moactl resume from the conversation's folder; moa can't tell where it belongs";
const NO_FOLDER: &str = "moa doesn't know which folder it ran in; start it fresh with moactl open";
pub(crate) const UNSAFE_ID: &str = "that conversation's id isn't one moa can resume";
/// A session's tab that closed before it could be brought to the screen.
pub(crate) const GONE: &str = "its tab closed before moa could show it";
/// `focus`'s answer once the session was swapped into the agent spot (L11).
const BROUGHT: &str = "brought it into the cockpit";

/// The conversation a launch runs: a new one under this id, or an old one resumed.
pub(crate) enum Conv<'a> {
    Fresh(&'a str),
    Resume(&'a str),
}

/// What one launch runs, and where.
pub(crate) struct LaunchSpec<'a> {
    pub id: SessionId,
    pub title: &'a str,
    pub folder: &'a str,
    pub store: &'a Path,
    pub launcher: &'a Path,
    pub conv: Conv<'a>,
    pub prompt: Option<&'a str>,
}

/// How a launch gives Claude its store.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ConfigDirMode {
    /// `CLAUDE_CONFIG_DIR=<store>`, whatever the store: 4a's rule, kept working by a test
    /// in case the ruling changes.
    #[allow(dead_code)]
    Set,
    /// The same, except for Claude's own default store (`<home>/.claude`), which runs with
    /// the variable unset: Claude keys its login on it.
    UnsetForDefault,
}

/// R11, the human's ruling: Claude's own default store runs without the variable.
pub(crate) const CONFIG_DIR_MODE: ConfigDirMode = ConfigDirMode::UnsetForDefault;

/// The value of `CLAUDE_CONFIG_DIR` that gives a launch its store, or `None` when the
/// variable must be unset: Claude's own default store under `mode`. `canonical` spells both
/// folders the one way (`Deps::canonical`) before they are compared.
pub(crate) fn store_var(
    store: &Path,
    home: &Path,
    mode: ConfigDirMode,
    canonical: fn(&Path) -> PathBuf,
) -> Option<String> {
    let default = mode == ConfigDirMode::UnsetForDefault
        && canonical(store) == canonical(&home.join(".claude"));
    (!default).then(|| store.display().to_string())
}

/// The `-e` arguments that give a launch its store ([`store_var`]), and the words that go
/// before the launcher: none, or `env -u CLAUDE_CONFIG_DIR` for the default store, unset
/// explicitly because the terminal server's own environment may hold a value.
pub(crate) fn launch_env(
    store: &Path,
    home: &Path,
    mode: ConfigDirMode,
    canonical: fn(&Path) -> PathBuf,
) -> (Vec<String>, Vec<String>) {
    match store_var(store, home, mode, canonical) {
        Some(store) => {
            let env = vec!["-e".to_string(), format!("CLAUDE_CONFIG_DIR={store}")];
            (env, Vec::new())
        }
        None => {
            let prefix = ["/usr/bin/env", "-u", "CLAUDE_CONFIG_DIR"];
            (Vec::new(), prefix.map(str::to_string).to_vec())
        }
    }
}

/// The `new-window` both kinds of launch start from: a detached tab of moa's terminal named
/// for `title`, in `folder`, that answers with its pane ([`OPENED_FORMAT`]).
fn tab_window(title: &str, folder: &str) -> Cmd {
    Cmd::new("new-window")
        .args(["-d", "-P", "-F", OPENED_FORMAT, "-n"])
        .arg(literal_format(&tab_name(title)))
        .arg("-c")
        .arg(literal_format(folder))
        .args(["-t", "=moa:"])
}

/// What one Codex launch runs, and where.
pub(crate) struct CodexSpec<'a> {
    pub id: SessionId,
    pub title: &'a str,
    pub folder: &'a str,
    pub store: &'a Path,
    pub launcher: &'a Path,
    /// The conversation to resume; `None` starts a fresh one.
    pub resume: Option<&'a str>,
    pub prompt: Option<&'a str>,
}

/// The tokened `new-window` that starts Codex for `spec` in a new tab, on connection `conn`.
/// `CODEX_HOME` is always set, even for Codex's own default store, and its tracking hooks
/// ride on the command line (`Deps::codex_flags`), so moa writes nothing into a Codex
/// folder. Its answer comes back as `TmuxToken::Open(spec.id)`.
pub(crate) fn codex_window(state: &State, conn: u64, spec: &CodexSpec) -> Effect {
    let deps = state.deps();
    let mut cmd = tab_window(spec.title, spec.folder)
        .args(["-e", &format!("CODEX_HOME={}", spec.store.display())])
        .args(["-e", &format!("MOA_SESSION={}", spec.id)])
        .args(["-e", &format!("MOA_BRAIN={}", state.brain())])
        .arg(spec.launcher.display().to_string());
    // A resume names its conversation right after the launcher and lets Codex run in the
    // folder the session has; a fresh start names the folder.
    cmd = match spec.resume {
        Some(conv) => cmd
            .args(["resume", conv])
            .args(deps.codex_flags.iter().cloned())
            .args(["-c", RESUME_CWD]),
        None => cmd
            .args(["-C", spec.folder])
            .args(deps.codex_flags.iter().cloned()),
    };
    if let Some(p) = spec.prompt.filter(|p| !p.is_empty()) {
        cmd = cmd.args(["--", p]);
    }
    Effect::Tmux {
        conn,
        cmds: vec![cmd],
        token: Some(TmuxToken::Open(spec.id)),
    }
}

/// The tokened `new-window` that starts `spec` in a new tab of moa's terminal, on
/// connection `conn`. Its answer comes back as `TmuxToken::Open(spec.id)`.
pub(crate) fn new_window(state: &State, conn: u64, spec: &LaunchSpec) -> Effect {
    let env = |k: &str, v: &str| ["-e".to_string(), format!("{k}={v}")];
    let deps = state.deps();
    let (store_env, prefix) = launch_env(spec.store, &deps.home, CONFIG_DIR_MODE, deps.canonical);
    let plugin = deps.session_plugin.display().to_string();
    let (flag, conv) = match spec.conv {
        Conv::Fresh(c) => ("--session-id", c),
        Conv::Resume(c) => ("--resume", c),
    };
    // tmux expands `-n` and `-c` as formats: cut first, so a doubled `#` isn't split and
    // the name shows at most 24 characters, and is never the cockpit's `moa`. `-e` values
    // and the argv stay as they are.
    // The session plugin goes in with `--plugin-dir`, not `CLAUDE_CODE_PLUGIN_DIRS`: an
    // account's `settings.json` `env` can set that variable over ours, and the plugin
    // (moa's tracking hooks) would never load. Never both: one plugin loaded twice could
    // run every hook twice.
    let mut cmd = tab_window(spec.title, spec.folder)
        .args(store_env)
        .args(env("MOA_SESSION", &spec.id.to_string()))
        .args(env("MOA_BRAIN", state.brain().as_str()))
        .args(prefix)
        .arg(spec.launcher.display().to_string())
        .args(["--plugin-dir", plugin.as_str()])
        .args([flag, conv, "--name", spec.title]);
    if let Some(p) = spec.prompt.filter(|p| !p.is_empty()) {
        cmd = cmd.args(["--", p]);
    }
    Effect::Tmux {
        conn,
        cmds: vec![cmd],
        token: Some(TmuxToken::Open(spec.id)),
    }
}

/// Brings the tab of `pane` to the screen: its window, then the pane in it.
pub(crate) fn focus_cmds(pane: PaneId) -> [Cmd; 2] {
    let target = pane.to_string();
    [
        Cmd::new("select-window").args(["-t", target.as_str()]),
        Cmd::new("select-pane").args(["-t", target.as_str()]),
    ]
}

/// What `open` was asked.
#[derive(Clone, Copy)]
pub(crate) struct OpenArgs<'a> {
    pub path: &'a Path,
    pub account: Option<&'a str>,
    pub title: Option<&'a str>,
    pub group: Option<&'a str>,
    pub prompt: Option<&'a str>,
    /// The session's project; `None` is the one [`project_for`] finds for `path`.
    pub project: Option<ProjectId>,
}

/// Which agent a launch starts: Claude on a conversation moa names (new for an `open`, old
/// for a resume), or Codex on an old conversation, or on none: a fresh start, whose
/// conversation its first event binds.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Starts {
    Claude(String),
    Codex(Option<String>),
}

impl Starts {
    /// The agent's kind and the conversation the launch names, if it names one.
    fn conversation(&self) -> Option<(AgentKind, &str)> {
        match self {
            Starts::Claude(c) => Some((AgentKind::Claude, c)),
            Starts::Codex(c) => c.as_deref().map(|c| (AgentKind::Codex, c)),
        }
    }
}

/// What `open`'s checks found: the link's connection, the account and its launcher, and the
/// group.
struct Opening {
    conn: u64,
    name: String,
    acct: AccountConfig,
    launcher: PathBuf,
    group: Option<String>,
}

/// Whether `open` would take `a`, by the checks it runs before it commits: moa's terminal is
/// up, the path is full, the account (named, else the brain's `open_account`) is listed and
/// has a launcher, the folder is this brain's and the account's, and a group
/// has a name. Its refusals are `open`'s, in the same order.
pub(crate) fn check_open(state: &State, a: &OpenArgs) -> Result<(), OpError> {
    opening(state, a).map(|_| ())
}

/// The brain's `open_account`, when it sets one.
pub(crate) fn open_account(state: &State) -> Option<String> {
    state
        .config()
        .brain(state.brain())
        .and_then(|b| b.open_account)
        .map(|n| n.to_string())
}

/// The account moa.toml lists as `name`, or the refusal `open` gives for one it doesn't.
fn listed_account(state: &State, name: &str) -> Result<(AccountName, AccountConfig), OpError> {
    let no_such = || OpError(format!("there's no account called {name}"));
    let account = AccountName::parse(name).map_err(|_| no_such())?;
    let acct = state.config().accounts.get(&account).ok_or_else(no_such)?;
    Ok((account, acct.clone()))
}

/// [`check_open`]'s checks, and what they found.
fn opening(state: &State, a: &OpenArgs) -> Result<Opening, OpError> {
    let Link::Up { conn, .. } = state.tmux().link else {
        return Err(OpError(NO_TERMINAL.into()));
    };
    if !a.path.is_absolute() {
        return Err(OpError(NOT_FULL.into()));
    }
    let name = match a.account {
        Some(n) => n.to_string(),
        None => open_account(state).ok_or_else(|| OpError(NO_ACCOUNT.into()))?,
    };
    let (account, acct) = listed_account(state, &name)?;
    let launcher = launcher_of(&name, &acct)?;
    match route(state.config(), Some(&account), a.path, Some(state.brain())) {
        Route::Brain(b) if b != *state.brain() => {
            return Err(OpError(format!(
                "that folder belongs to the {b} brain; open it there"
            )));
        }
        Route::Brain(_) => {}
        Route::NotAvailable => {
            return Err(OpError(format!(
                "{name} can't open sessions in that folder"
            )));
        }
    }
    let group = match a.group.map(normalize_group_path) {
        Some(g) if g.is_empty() => return Err(OpError("a group needs a name".into())),
        other => other,
    };
    Ok(Opening {
        conn,
        name,
        acct,
        launcher,
        group,
    })
}

/// `open`: checks the request ([`check_open`]), commits the new session, and gives the
/// tokened `new-window` that starts it in a tab of moa's terminal, sent once the session is
/// saved. The caller holds the reply until tmux says how the tab turned out ([`opened`]), or
/// a reload finds the session wasn't saved ([`lost_opens`]).
pub(crate) fn open(
    state: &mut State,
    tx: &mut Tx,
    now: &Now,
    a: &OpenArgs,
) -> Result<(SessionId, Effect), OpError> {
    let Opening {
        conn,
        name,
        acct,
        launcher,
        group,
    } = opening(state, a)?;
    let given = a.title.filter(|t| !t.trim().is_empty());
    let title = given
        .map(str::to_string)
        .or_else(|| a.path.file_name().map(|f| f.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "agent".to_string());

    let new_uuid = state.deps().new_uuid;
    let id = SessionId(new_uuid(now.wall));
    // Only Claude's conversation is ours to name; Codex's is bound by its first event.
    let launch = match acct.kind {
        AgentKind::Claude => Starts::Claude(new_uuid(now.wall).to_string()),
        AgentKind::Codex => Starts::Codex(None),
    };
    let path = a.path.display().to_string();
    let store = acct.store.display().to_string();
    let session = Session {
        id,
        agent_kind: acct.kind,
        account: Some(name.clone()),
        cwd: Some(path.clone()),
        start_cwd: Some(path.clone()),
        project_id: a.project.or_else(|| project_for(state, a.path)),
        title: Some(title.clone()),
        title_locked: given.is_some(),
        group_path: group.clone(),
        lifecycle: Lifecycle::Live,
        activity: Activity::Idle,
        activity_at: Some(now.wall),
        // A Codex tab says so until its first event.
        activity_why: (acct.kind == AgentKind::Codex).then(|| NOT_STARTED.to_string()),
        last_prompt: None,
        last_turn_end_at: None,
        // Nothing in it is unseen yet. Without a `seen_at` a turn's end would never show
        // as done (`display_state`'s rule).
        seen_at: Some(now.wall),
        asleep_at: None,
        archived_at: None,
        location: Location::Here,
        resume_failed: false,
        created_at: now.wall,
        last_seen_at: Some(now.wall),
    };
    let mut changes = vec![Change::Session(session)];
    changes.extend(launch.conversation().map(|(agent_kind, c)| {
        Change::Conversation(Conversation {
            agent_kind,
            conversation_id: c.to_string(),
            session_id: id,
            store_dir: Some(store),
            spike_account: None,
            reason: ConversationReason::Start,
            first_seen_at: now.wall,
            last_seen_at: now.wall,
            transcript_path: None,
            transcript_present: None,
            transcript_checked_at: None,
        })
    }));
    if let Some(g) = group.filter(|g| !state.groups.contains_key(g)) {
        changes.push(Change::Group(Group {
            path: g,
            collapsed: false,
            created_at: now.wall,
        }));
    }
    tx.ui(state, changes, format!("opened {title} with {name}"))?;

    let window = match &launch {
        Starts::Claude(c) => {
            let spec = LaunchSpec {
                id,
                title: &title,
                folder: &path,
                store: &acct.store,
                launcher: &launcher,
                conv: Conv::Fresh(c),
                prompt: a.prompt,
            };
            new_window(state, conn, &spec)
        }
        Starts::Codex(resume) => {
            // Queued before the window, which the caller sends after the commit's effects.
            if let Some(rules) = codex::rules_write(state, &acct.store) {
                tx.after(rules);
            }
            let spec = CodexSpec {
                id,
                title: &title,
                folder: &path,
                store: &acct.store,
                launcher: &launcher,
                resume: resume.as_deref(),
                prompt: a.prompt,
            };
            codex_window(state, conn, &spec)
        }
    };
    Ok((id, window))
}

/// [`open`], told to `tell` once tmux says how its tab turned out ([`opened`]), or at once
/// when it is refused. `focus` brings the tab to the screen once it is bound. Every tab
/// opens detached (`-d`).
pub(crate) fn open_told(
    state: &mut State,
    now: &Now,
    a: &OpenArgs,
    tell: Tell,
    focus: bool,
) -> Vec<Effect> {
    let mut tx = Tx::new(now);
    match open(state, &mut tx, now, a) {
        Ok((id, new_window)) => hold(state, tx, id, new_window, tell, focus, None),
        // Nothing queued is said: the refusal is all there is.
        Err(e) => match tell {
            Tell::Reply(conn, req) => finish_op(state, tx, conn, req, Err(e)),
            Tell::Notice(_) | Tell::Quiet => told(state, Some(tell), Err(e)).into_iter().collect(),
        },
    }
}

/// An [`open`] of session `id` committed in `tx`: `tell` waits for its tab, told `said`
/// first when there is one ([`opened`]); then what `tx` owes the world, and its window.
pub(crate) fn hold(
    state: &mut State,
    tx: Tx,
    id: SessionId,
    new_window: Effect,
    tell: Tell,
    focus: bool,
    said: Option<Said>,
) -> Vec<Effect> {
    let launching = Launching {
        reply: Some(tell),
        kind: LaunchKind::Open,
        focus,
        waiters: Vec::new(),
        launched_at: tx.wall,
        said,
    };
    state.tmux.wait_open(id, launching);
    let mut fx = post_commit(state, tx);
    fx.push(new_window);
    fx
}

/// The launcher of an account (rule 6), whatever its kind, or why it has none.
pub(crate) fn launcher_of(name: &str, acct: &AccountConfig) -> Result<PathBuf, OpError> {
    acct.launcher.clone().ok_or_else(|| {
        OpError(format!(
            "can't find {} for {name}: set its launcher in moa.toml",
            acct.kind.as_str()
        ))
    })
}

/// A resume whose checks passed (R13 steps 1–5): what it launches.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Checked {
    pub id: SessionId,
    pub starts: Starts,
    pub folder: String,
    pub store: PathBuf,
    pub launcher: PathBuf,
    pub title: String,
    /// A restart's adopted tab, killed once the restart is saved (R24); `None` for a resume.
    pub kill: Option<PaneId>,
}

/// Where a resume's checks leave it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Resume {
    /// It runs in this pane: it is only brought to the screen (step 1).
    Running(SessionId, PaneId),
    /// Its tab is opening: the caller waits for it.
    Waiting(SessionId),
    /// It can be launched, once the tabs show none running its conversation (step 6).
    Check(Checked),
}

/// A resume waiting for its pane query (R13 step 6).
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct ResumeAsk {
    /// Whom to tell how it turned out: the caller's reply, or nobody for a `send`, whose
    /// caller heard at once (its refusals go to moa's log).
    pub tell: Tell,
    /// The first prompt it resumes with: a `send`'s text.
    pub prompt: Option<String>,
    pub checked: Checked,
    pub kind: LaunchKind,
    /// The tab comes to the screen once it is bound.
    pub focus: bool,
    /// `focus` asked: the caller hears where it went, as a focus waiter does.
    pub via_focus: bool,
}

/// The listed account whose store the conversation was recorded in (R32: no store is
/// Claude's own `<home>/.claude`), compared as canonical folders: `open` records a store as
/// moa.toml spells it, a hook's rotation as the canonical path.
pub(crate) fn account_of(
    state: &State,
    conv: &Conversation,
) -> Result<(AccountName, AccountConfig), OpError> {
    let store = state.store_of_kind(conv.agent_kind, conv.store_dir.as_deref());
    state
        .account_of_store(&store)
        .and_then(|name| {
            let acct = state.config().accounts.get(&name)?.clone();
            Some((name, acct))
        })
        .ok_or_else(|| OpError(NOT_LISTED.into()))
}

/// The folder a resume runs in (R13 step 4): of the session's `cwd` and `start_cwd`, the one
/// whose Claude project slot holds the conversation's transcript, since Claude finds a
/// conversation by the folder it began in; else `start_cwd`, else `cwd`. Claude names the
/// slot after its real folder, so a folder matches in its recorded spelling or its
/// `canonical` one; the recorded one is launched.
pub(crate) fn resume_folder(
    s: &Session,
    conv: &Conversation,
    canonical: fn(&Path) -> PathBuf,
) -> Option<String> {
    let known = |f: &Option<String>| f.clone().filter(|f| !f.is_empty());
    let (cwd, start) = (known(&s.cwd), known(&s.start_cwd));
    let slot = conv
        .transcript_path
        .as_deref()
        .map(Path::new)
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .map(|f| f.to_string_lossy().into_owned());
    let holds = |f: &Option<String>| {
        let (Some(f), Some(slot)) = (f.as_deref(), slot.as_deref()) else {
            return false;
        };
        let f = Path::new(f);
        project_slot(f) == slot || project_slot(&canonical(f)) == slot
    };
    if holds(&start) {
        return start;
    }
    if holds(&cwd) {
        return cwd;
    }
    start.or(cwd)
}

/// `resume Q` (C11), R13 steps 1–5, once the tabs are reconciled (R10). A missing transcript
/// commits `resume_failed` with its refusal (rule 3), so the caller says what `tx` holds
/// whatever comes back, after `logs`.
pub(crate) fn resume(
    state: &mut State,
    tx: &mut Tx,
    logs: &mut Vec<Effect>,
    q: &str,
    kind: LaunchKind,
    unseen: Option<&Unseen>,
) -> Result<Resume, OpError> {
    ready(state)?;
    // An account named is checked before anything else is looked at.
    let named = match unseen.and_then(|u| u.account.as_deref()) {
        Some(name) => Some(codex_account(state, name)?),
        None => None,
    };
    // Codex names its conversations in lowercase: an uppercase full id, once made a session,
    // is found by the lowercase one.
    let found = match target(state, q)? {
        Target::Nobody(none) if unseen.is_some() && codex::full_id(q) => {
            match target(state, &q.to_ascii_lowercase())? {
                Target::Nobody(_) => Target::Nobody(none),
                other => other,
            }
        }
        other => other,
    };
    let id = match found {
        Target::Nobody(none) => match unseen {
            Some(unseen) => unseen_session(state, tx, q, unseen, named, none)?,
            None => return Err(none),
        },
        _ if named.is_some() => return Err(OpError(KNOWN.into())),
        Target::Session(id) => id,
        Target::Found(row) => {
            importable(state, &row)?;
            import_found(state, tx, &row)?
        }
    };
    check(state, tx, logs, id, kind)
}

/// The listed Codex account `--account` names, or why it can't hold a Codex conversation.
fn codex_account(state: &State, name: &str) -> Result<(AccountName, AccountConfig), OpError> {
    let (account, acct) = listed_account(state, name)?;
    if acct.kind != AgentKind::Codex {
        return Err(wrong_kind(&account, AgentKind::Codex));
    }
    Ok((account, acct))
}

/// What `resume` or `focus` was asked to bring back.
enum Target {
    /// A session moa knows.
    Session(SessionId),
    /// A conversation of the index that no session holds yet.
    Found(IndexRow),
    /// Neither: what naming no session says.
    Nobody(OpError),
}

/// The session `q` names (C11). Failing any, the conversation of the index `q` names, by its
/// id or a start of it ([`find`]): the session holding it, else the conversation. A start
/// naming more than one conversation is refused, naming them all; one naming none is
/// [`Target::Nobody`], with what naming no session says. Any other refusal of `q` (a name
/// meaning two sessions) is not the index's to answer.
fn target(state: &State, q: &str) -> Result<Target, OpError> {
    let none = match state.resolve(q) {
        Ok(id) => return Ok(Target::Session(id)),
        Err(e) if !q.trim().is_empty() && state.candidates(q).is_empty() => e,
        Err(e) => return Err(e),
    };
    let index = state.conversation_index();
    match find(&index, q) {
        Found::One(row) => Ok(
            match state.conversation_of_agent(kind_of(state, row), &row.id) {
                Some(c) => Target::Session(c.session_id),
                None => Target::Found(row.clone()),
            },
        ),
        Found::Many(rows) => {
            // They share their first chars: each is named in full.
            let mut text = format!(
                "{} conversations start with '{q}'; give more of the id:",
                rows.len()
            );
            for r in rows {
                // A folder may be named with anything, and a title falls back to it.
                text.push_str(&format!(
                    "\n  {}  {}  ({})",
                    r.id,
                    clean_line(&r.title),
                    clean_line(&r.folder)
                ));
            }
            Err(OpError(text))
        }
        Found::None => Ok(Target::Nobody(none)),
    }
}

/// Whether `account` may run a session in the canonical folder `routed` for this brain: the
/// refusal a resume gives when the folder is another brain's or the account's limits keep it
/// out.
fn routed_here(state: &State, account: &AccountName, routed: &Path) -> Result<(), OpError> {
    match route(state.config(), Some(account), routed, Some(state.brain())) {
        Route::Brain(b) if b != *state.brain() => Err(OpError(format!(
            "that folder belongs to the {b} brain; resume it there"
        ))),
        Route::Brain(_) => Ok(()),
        Route::NotAvailable => Err(OpError(format!(
            "{account} can't run sessions in that folder"
        ))),
    }
}

/// The kind of agent whose conversation `row` of the index is: its account's. A Codex row is
/// always held by its session, so it is never imported, and never taken for a Claude one that
/// shares its id. A safeguard: `resolve` matches a session by any conversation id first.
fn kind_of(state: &State, row: &IndexRow) -> AgentKind {
    AccountName::parse(&row.account)
        .ok()
        .and_then(|a| state.config().accounts.get(&a))
        .map_or(AgentKind::Claude, |a| a.kind)
}

/// Whether conversation `row` of the index can be imported to be resumed, checked before
/// anything is saved so a refusal leaves nothing behind: its id is safe, its account has a
/// launcher, its folder is there and this brain's (as [`check`] routes it), and its
/// transcript is in its account's store.
fn importable(state: &State, row: &IndexRow) -> Result<(), OpError> {
    if !safe_id(&row.id) {
        return Err(OpError(UNSAFE_ID.into()));
    }
    let name = &row.account;
    let acct = AccountName::parse(name)
        .ok()
        .and_then(|a| state.config().accounts.get(&a))
        .ok_or_else(|| OpError(NOT_LISTED.into()))?;
    launcher_of(name, acct)?;
    let deps = state.deps();
    if !(deps.is_dir)(Path::new(&row.folder)) {
        return Err(OpError(format!("its folder {} is gone", row.folder)));
    }
    let account = AccountName::parse(name).map_err(|_| OpError(NOT_LISTED.into()))?;
    let routed = (deps.canonical)(Path::new(&row.folder));
    routed_here(state, &account, &routed)?;
    match (deps.transcript)(Path::new(&row.store), &row.id) {
        TranscriptCheck::Present(_) => Ok(()),
        TranscriptCheck::UnsafeId => Err(OpError(UNSAFE_ID.into())),
        TranscriptCheck::Missing | TranscriptCheck::NotChecked => Err(OpError(format!(
            "its conversation isn't in {name}'s folder any more, so it can't be resumed"
        ))),
    }
}

/// Commits conversation `row` of the index as a new session, built as [`open`] builds one,
/// asleep, for a resume to wake: in the conversation's folder, on the account whose store
/// holds it, titled by the index (else its folder's last part). The title is the
/// conversation's, not one given to moa, so it isn't locked.
pub(crate) fn import_found(
    state: &mut State,
    tx: &mut Tx,
    row: &IndexRow,
) -> Result<SessionId, OpError> {
    let import = Import {
        kind: AgentKind::Claude,
        account: &row.account,
        folder: &row.folder,
        title: &row.title,
        conversation: &row.id,
        store: &row.store,
        transcript: Some(&row.transcript),
    };
    import_asleep(state, tx, &import)
}

/// What a conversation moa didn't hold is imported as: one session and its conversation.
struct Import<'a> {
    kind: AgentKind,
    account: &'a str,
    folder: &'a str,
    /// Its title as found; empty names it by its folder's last part.
    title: &'a str,
    conversation: &'a str,
    store: &'a str,
    /// Claude's transcript, found in the store; Codex's is never read.
    transcript: Option<&'a str>,
}

/// Commits `import` as a new session asleep, with one conversation row (`Import`) and the
/// feed line that says where it came from.
fn import_asleep(state: &mut State, tx: &mut Tx, import: &Import) -> Result<SessionId, OpError> {
    let now = tx.wall;
    let folder = Path::new(import.folder);
    // The index keeps a title as it is, and it may be a folder's name: one clean line.
    let title = Some(clean_line(import.title))
        .filter(|t| !t.is_empty())
        .or_else(|| folder.file_name().map(|f| clean_line(&f.to_string_lossy())))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "agent".to_string());
    let id = SessionId((state.deps().new_uuid)(now));
    let session = Session {
        id,
        agent_kind: import.kind,
        account: Some(import.account.to_string()),
        cwd: Some(import.folder.to_string()),
        start_cwd: Some(import.folder.to_string()),
        project_id: project_for(state, folder),
        title: Some(title.clone()),
        title_locked: false,
        group_path: None,
        lifecycle: Lifecycle::Ended,
        activity: Activity::Idle,
        activity_at: Some(now),
        activity_why: None,
        last_prompt: None,
        last_turn_end_at: None,
        seen_at: Some(now),
        asleep_at: Some(now),
        archived_at: None,
        location: Location::Here,
        resume_failed: false,
        created_at: now,
        last_seen_at: Some(now),
    };
    let conversation = Conversation {
        agent_kind: import.kind,
        conversation_id: import.conversation.to_string(),
        session_id: id,
        store_dir: Some(import.store.to_string()),
        spike_account: None,
        reason: ConversationReason::Import,
        first_seen_at: now,
        last_seen_at: now,
        transcript_path: import.transcript.map(str::to_string),
        transcript_present: import.transcript.map(|_| true),
        transcript_checked_at: import.transcript.map(|_| now),
    };
    tx.ui(
        state,
        vec![Change::Session(session), Change::Conversation(conversation)],
        format!("imported {title} from {}'s conversations", import.account),
    )?;
    Ok(id)
}

/// What a `resume` may make of a conversation id nobody knows: the folder `moactl` ran in,
/// and the account it named.
pub(crate) struct Unseen {
    pub folder: Option<PathBuf>,
    pub account: Option<String>,
}

/// A full conversation id `q` that no session and no row of the index names (`none` is what
/// naming nothing says): made a Codex session on the account that holds it, in the folder
/// the caller ran in, asleep, for a resume to wake. Anything that doesn't qualify is `none`;
/// every other refusal comes before anything is saved.
fn unseen_session(
    state: &mut State,
    tx: &mut Tx,
    q: &str,
    unseen: &Unseen,
    named: Option<(AccountName, AccountConfig)>,
    none: OpError,
) -> Result<SessionId, OpError> {
    let codex: Vec<(AccountName, AccountConfig)> = state
        .config()
        .accounts
        .iter()
        .filter(|(_, a)| a.kind == AgentKind::Codex)
        .map(|(n, a)| (n.clone(), a.clone()))
        .collect();
    if !codex::full_id(q) || codex.is_empty() {
        return Err(none);
    }
    // Codex names its files and reports its conversations in lowercase.
    let lower = q.to_ascii_lowercase();
    let q = lower.as_str();
    let deps = state.deps().clone();
    // A caller that gave no folder isn't asking to import: it hears what naming nothing says.
    let Some(folder) = unseen.folder.as_deref().filter(|f| f.is_absolute()) else {
        return Err(none);
    };
    let routed = (deps.canonical)(folder);
    if moas_own(&deps).is_some_and(|data| is_moas_own(&data, &routed)) {
        return Err(OpError(NO_CALLER_FOLDER.into()));
    }
    if !(deps.is_dir)(folder) {
        return Err(OpError(format!("its folder {} is gone", folder.display())));
    }
    let (name, acct) = match named {
        Some((name, acct)) => {
            launcher_of(&name.to_string(), &acct)?;
            routed_here(state, &name, &routed)?;
            (name, acct)
        }
        None => pick_account(state, q, &codex, &routed, &none)?,
    };
    let account = name.to_string();
    launcher_of(&account, &acct)?;
    if let Some(other) = held_elsewhere(state, &acct, q) {
        return Err(OpError(in_other_folder(&other, &account)));
    }
    let import = Import {
        kind: AgentKind::Codex,
        account: &account,
        folder: &folder.display().to_string(),
        title: "",
        conversation: q,
        store: &acct.store.display().to_string(),
        transcript: None,
    };
    import_asleep(state, tx, &import)
}

/// The Codex account an id nobody knows belongs to, when none was named: of the accounts that
/// may run a session in `routed`, the one whose folder holds it by name; failing that, the
/// only one there is.
fn pick_account(
    state: &State,
    q: &str,
    codex: &[(AccountName, AccountConfig)],
    routed: &Path,
    none: &OpError,
) -> Result<(AccountName, AccountConfig), OpError> {
    let mut mine = Vec::new();
    let mut first_refusal = None;
    for (name, acct) in codex {
        match routed_here(state, name, routed) {
            Ok(()) => mine.push((name, acct)),
            Err(e) => {
                first_refusal.get_or_insert(e);
            }
        }
    }
    if mine.is_empty() {
        return Err(first_refusal.unwrap_or_else(|| OpError(NO_CALLER_FOLDER.into())));
    }
    let holds = |acct: &AccountConfig| (state.deps().codex_rollout)(&acct.store, q);
    let holders: Vec<_> = mine.iter().filter(|(_, a)| holds(a)).collect();
    match (holders.as_slice(), mine.as_slice()) {
        ([(name, acct)], _) => Ok(((*name).clone(), (*acct).clone())),
        // Nothing holds it by name, and it is a Claude conversation moa can't list: no Codex
        // session's to resume, and no account's to be named for.
        ([], _) if claude_holds(state, q) => Err(none.clone()),
        // Nothing holds it by name: the only Codex account takes it.
        ([], [(name, acct)]) => Ok(((*name).clone(), (*acct).clone())),
        ([], _) => Err(OpError(
            "no Codex account's folder holds that conversation; name one with --account".into(),
        )),
        (many, _) => {
            let names: Vec<String> = many.iter().map(|(n, _)| n.to_string()).collect();
            Err(OpError(format!(
                "{} each hold that conversation; name one with --account",
                names.join(" and ")
            )))
        }
    }
}

/// Whether a listed Claude account's store holds a transcript by conversation id `q`.
fn claude_holds(state: &State, q: &str) -> bool {
    let deps = state.deps();
    state
        .config()
        .accounts
        .values()
        .filter(|a| a.kind == AgentKind::Claude)
        .any(|a| matches!((deps.transcript)(&a.store, q), TranscriptCheck::Present(_)))
}

/// The refusal of an account that isn't of the kind of the conversation to resume.
fn wrong_kind(account: &AccountName, kind: AgentKind) -> OpError {
    let kind = kind_word(kind);
    OpError(format!(
        "{account} isn't a {kind} account, so it can't resume a {kind} conversation"
    ))
}

/// What a conversation's agent is called in a sentence.
fn kind_word(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Claude => "Claude",
        AgentKind::Codex => "Codex",
    }
}

/// The folder a Codex launch runs in: where the session began, else where it is.
fn start_folder(s: &Session) -> Option<String> {
    let known = |f: &Option<String>| f.clone().filter(|f| !f.is_empty());
    known(&s.start_cwd).or_else(|| known(&s.cwd))
}

/// The listed Codex account a session with no conversation was opened with.
fn own_codex_account(state: &State, s: &Session) -> Result<(AccountName, AccountConfig), OpError> {
    s.account
        .as_deref()
        .and_then(|n| AccountName::parse(n).ok())
        .and_then(|name| {
            let acct = state.config().accounts.get(&name)?;
            (acct.kind == AgentKind::Codex).then(|| (name, acct.clone()))
        })
        .ok_or_else(|| OpError(NOT_LISTED.into()))
}

/// A resume whose conversation can't be found where it belongs: the session is marked
/// `resume_failed` (the next open asks "start fresh or pick a conversation"; a refused write
/// leaves the refusal, which still holds), and the refusal `text` comes back.
fn refuse_resume(
    state: &mut State,
    tx: &mut Tx,
    logs: &mut Vec<Effect>,
    s: &Session,
    text: String,
) -> OpError {
    let failed = Session {
        resume_failed: true,
        ..s.clone()
    };
    if tx.commit(state, vec![Change::Session(failed)]).is_err() {
        logs.push(warn(format!(
            "the resume_failed mark of session {} was not saved",
            s.id
        )));
    }
    OpError(text)
}

/// The refusal of a conversation found in another account's folder.
fn in_other_folder(other: &AccountName, name: &str) -> String {
    format!(
        "its conversation is in {other}'s folder, not {name}'s; moa won't resume it under the wrong account"
    )
}

/// R13 step 5 for Claude: the transcript in the account's store. An id that isn't safe is
/// refused here too, whatever the lookup says: it goes on the command line after `--resume`.
fn claude_transcript(
    state: &mut State,
    tx: &mut Tx,
    logs: &mut Vec<Effect>,
    s: &Session,
    acct: &AccountConfig,
    name: &str,
    conv: &Conversation,
) -> Result<(), OpError> {
    let deps = state.deps().clone();
    if !safe_id(&conv.conversation_id) {
        return Err(OpError(UNSAFE_ID.into()));
    }
    match (deps.transcript)(&acct.store, &conv.conversation_id) {
        TranscriptCheck::Present(_) => Ok(()),
        TranscriptCheck::UnsafeId => Err(OpError(UNSAFE_ID.into())),
        TranscriptCheck::Missing | TranscriptCheck::NotChecked => {
            let store = (deps.canonical)(&acct.store);
            let elsewhere = state.config().accounts.iter().find(|(_, a)| {
                a.kind == AgentKind::Claude
                    && (deps.canonical)(&a.store) != store
                    && matches!(
                        (deps.transcript)(&a.store, &conv.conversation_id),
                        TranscriptCheck::Present(_)
                    )
            });
            let text = match elsewhere {
                Some((other, _)) => in_other_folder(other, name),
                None => format!(
                    "its conversation isn't in {name}'s folder any more, so it can't be resumed"
                ),
            };
            Err(refuse_resume(state, tx, logs, s, text))
        }
    }
}

/// R13 step 5 for Codex: its id must be one moa can put on the command line. Codex finds a
/// conversation by id in the account's own folder, so a name is looked for only to tell a
/// wrong account: when the brain lists another Codex account, a name that is in that one's
/// folder and not in this one's is refused. A name found nowhere goes on (Codex may keep
/// its files somewhere moa doesn't look), and with one Codex account nothing is listed.
fn codex_rollout(
    state: &mut State,
    tx: &mut Tx,
    logs: &mut Vec<Effect>,
    s: &Session,
    acct: &AccountConfig,
    name: &str,
    conv_id: &str,
) -> Result<(), OpError> {
    if !safe_id(conv_id) {
        return Err(OpError(UNSAFE_ID.into()));
    }
    match held_elsewhere(state, acct, conv_id) {
        Some(other) => {
            let text = in_other_folder(&other, name);
            Err(refuse_resume(state, tx, logs, s, text))
        }
        None => Ok(()),
    }
}

/// The other listed Codex account whose folder holds conversation `conv_id` by name, when
/// `acct`'s doesn't. With no other Codex account nothing is looked up.
fn held_elsewhere(state: &State, acct: &AccountConfig, conv_id: &str) -> Option<AccountName> {
    let deps = state.deps();
    let store = (deps.canonical)(&acct.store);
    let others: Vec<_> = state
        .config()
        .accounts
        .iter()
        .filter(|(_, a)| a.kind == AgentKind::Codex && (deps.canonical)(&a.store) != store)
        .collect();
    if others.is_empty() || (deps.codex_rollout)(&acct.store, conv_id) {
        return None;
    }
    others
        .into_iter()
        .find(|(_, a)| (deps.codex_rollout)(&a.store, conv_id))
        .map(|(other, _)| other.clone())
}

/// Steps 1–5 for session `id`, the link up and reconciled. A restart skips step 1: its own
/// tab is the one it replaces. An untracked binding's agent is read again at step 1: one
/// that left its tab puts the session to sleep (in `tx`), and the resume goes on.
fn check(
    state: &mut State,
    tx: &mut Tx,
    logs: &mut Vec<Effect>,
    id: SessionId,
    kind: LaunchKind,
) -> Result<Resume, OpError> {
    // 1. Running, or about to.
    if state.tmux.launching(id).is_some() {
        return Ok(Resume::Waiting(id));
    }
    if kind != LaunchKind::Restart
        && let Some(pane) = running_pane(state, tx, logs, id)?
    {
        return Ok(Resume::Running(id, pane));
    }
    let Some(s) = state.session(id).cloned() else {
        return Err(OpError(LOST.into()));
    };
    // 2. Running somewhere moa can't reach, or never known.
    if s.location == Location::Elsewhere {
        return Err(OpError(ELSEWHERE.into()));
    }
    let socket = match &state.tmux().link {
        Link::Up { socket, .. } => socket.clone(),
        _ => return Err(OpError(NO_TERMINAL.into())),
    };
    let server = ThisServer::new(&socket, ServerRule::of(state));
    if state
        .spike_panes()
        .any(|p| p.session_id == id && !server.holds(p.tmux.as_deref()))
    {
        return Err(OpError(OTHER_TERMINAL.into()));
    }
    let deps = state.deps().clone();
    let current = state.current_conversation(id).cloned();
    // 3. The account the conversation was recorded in; a Codex session that has none runs
    // in its own.
    let (account, acct) = match &current {
        Some(conv) => {
            let (account, acct) = account_of(state, conv)?;
            if conv.agent_kind != acct.kind {
                return Err(wrong_kind(&account, conv.agent_kind));
            }
            (account, acct)
        }
        None if s.agent_kind == AgentKind::Codex => own_codex_account(state, &s)?,
        None => return Err(OpError(NO_CONVERSATION.into())),
    };
    let name = account.to_string();
    let launcher = launcher_of(&name, &acct)?;
    // 4. The folder it began in, there, and this brain's. Claude finds a conversation by
    // the folder it began in; Codex by its id.
    let folder = match &current {
        Some(conv) if conv.agent_kind == AgentKind::Claude => {
            resume_folder(&s, conv, deps.canonical)
        }
        _ => start_folder(&s),
    }
    .ok_or_else(|| OpError(NO_FOLDER.into()))?;
    if !(deps.is_dir)(Path::new(&folder)) {
        return Err(OpError(format!("its folder {folder} is gone")));
    }
    let routed = (deps.canonical)(Path::new(&folder));
    routed_here(state, &account, &routed)?;
    // 5. Its conversation, in that account's store.
    let starts = match &current {
        Some(conv) if conv.agent_kind == AgentKind::Claude => {
            claude_transcript(state, tx, logs, &s, &acct, &name, conv)?;
            Starts::Claude(conv.conversation_id.clone())
        }
        Some(conv) => {
            codex_rollout(state, tx, logs, &s, &acct, &name, &conv.conversation_id)?;
            Starts::Codex(Some(conv.conversation_id.clone()))
        }
        None => Starts::Codex(None),
    };
    let title = named(&s)
        .or_else(|| {
            Path::new(&folder)
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "agent".to_string());
    Ok(Resume::Check(Checked {
        id,
        starts,
        folder,
        store: acct.store,
        launcher,
        title,
        kill: None,
    }))
}

/// `restart Q` (R24): a running adopted session, once the tabs are reconciled (R10), is
/// checked ([`check_restart`]), then one pane query; [`resumed`] goes on with its answer.
/// The new tab comes to the screen, as a resume's does.
pub(crate) fn start_restart(
    state: &mut State,
    now: &Now,
    conn: ConnId,
    req: ReqId,
    q: &str,
) -> Vec<Effect> {
    let mut tx = Tx::new(now);
    let mut fx = Vec::new();
    let checked = ready(state)
        .and_then(|_| state.resolve(q))
        .and_then(|id| check_restart(state, &mut tx, &mut fx, id));
    fx.extend(post_commit(state, tx));
    let tell = Tell::Reply(conn, req);
    fx.extend(go_on(
        state,
        tell,
        LaunchKind::Restart,
        (true, false),
        None,
        checked,
    ));
    fx
}

/// R24's checks for session `id`, the link up and reconciled: a restart already opening its
/// tab is joined; otherwise the session runs here in a tab moa doesn't track, whose agent is
/// read again (R31), and resume's checks pass (R13 steps 3–5). An agent that left its tab
/// puts the session to sleep, as `close` would, and refuses.
fn check_restart(
    state: &mut State,
    tx: &mut Tx,
    logs: &mut Vec<Effect>,
    id: SessionId,
) -> Result<Resume, OpError> {
    if state.tmux.launching(id).is_some() {
        return Ok(Resume::Waiting(id));
    }
    let Some(s) = state.session(id) else {
        return Err(OpError(LOST.into()));
    };
    let title = title_of(state, s);
    if bound_pane(state, id).is_some() && state.binding(id).is_some_and(|b| b.tracked) {
        return Err(OpError(format!(
            "{title} is already tracked; nothing to restart"
        )));
    }
    let pane = match kill_checked(state, id) {
        Ok(Some(pane)) => pane,
        Ok(None) => {
            return Err(OpError(format!(
                "{title} isn't running; resume it with moactl resume"
            )));
        }
        Err(NotKilled::Left(left)) => {
            agent_left(state, tx, id, left.pane)?;
            return Err(OpError(left.said));
        }
        Err(NotKilled::Unread(said)) => {
            logs.push(unread_log(id));
            return Err(OpError(said));
        }
    };
    match check(state, tx, logs, id, LaunchKind::Restart)? {
        Resume::Check(c) => Ok(Resume::Check(Checked {
            kill: Some(pane),
            ..c
        })),
        other => Ok(other),
    }
}

/// `resume Q`, and `focus Q` of a session that isn't running (R12): checked, then one pane
/// query; [`resumed`] goes on with its answer. `focus` brings the tab to the screen once it
/// is bound; `via_focus` answers as `focus` does.
pub(crate) fn start_resume(
    state: &mut State,
    now: &Now,
    conn: ConnId,
    req: ReqId,
    q: &str,
    (focus, via_focus): (bool, bool),
    unseen: Option<Unseen>,
) -> Vec<Effect> {
    let mut tx = Tx::new(now);
    let mut fx = Vec::new();
    let checked = resume(
        state,
        &mut tx,
        &mut fx,
        q,
        LaunchKind::Resume,
        unseen.as_ref(),
    );
    fx.extend(post_commit(state, tx));
    let tell = Tell::Reply(conn, req);
    fx.extend(go_on(
        state,
        tell,
        LaunchKind::Resume,
        (focus, via_focus),
        None,
        checked,
    ));
    fx
}

/// What a resume tells `tell` of `result`: [`told`], except that a `send`'s resume
/// ([`Tell::Quiet`]), whose caller heard at once, says a refusal in moa's log instead.
fn resume_told(state: &State, tell: Tell, result: Result<Done, OpError>) -> Vec<Effect> {
    match (&tell, result) {
        (Tell::Quiet, Err(OpError(why))) => vec![warn(format!("a send's resume failed: {why}"))],
        (_, result) => told(state, Some(tell), result).into_iter().collect(),
    }
}

/// What a resume does where its checks left it, short of the launch: answered, joined to the
/// launch it waits for, or a pane query asked. `(focus, via_focus)` are [`ResumeAsk`]'s; a
/// `prompt` (a `send`'s, told quietly) waits in line for a session found running meanwhile,
/// as any send to it would ([`crate::asks::queue_send`]), even before the session starts
/// there, and is lost, said in the log, on one found opening.
fn go_on(
    state: &mut State,
    tell: Tell,
    kind: LaunchKind,
    (focus, via_focus): (bool, bool),
    prompt: Option<String>,
    checked: Result<Resume, OpError>,
) -> Vec<Effect> {
    match checked {
        Err(e) => resume_told(state, tell, Err(e)),
        Ok(Resume::Waiting(id)) => {
            if prompt.is_some() {
                let title = state.session(id).map(|s| title_of(state, s));
                let title = title.unwrap_or_default();
                return vec![warn(format!(
                    "a send to {title} wasn't typed: another resume was opening its tab"
                ))];
            }
            if let (Some(launching), Tell::Reply(conn, req)) = (state.tmux.launching(id), tell) {
                launching.waiters.push((conn, req));
                launching.focus |= focus;
            }
            Vec::new()
        }
        Ok(Resume::Running(id, pane)) => {
            let Some(s) = state.session(id) else {
                return resume_told(state, tell, Err(OpError(LOST.into())));
            };
            // Its rows are saved: it waits in line for the session, as any send to it would.
            if let Some(text) = prompt {
                let title = crate::text::cut(&crate::text::one_line(&text), super::send::TITLE_CUT);
                let at = state.now;
                crate::asks::queue_send(state, id, &text, &title, at, true);
                return Vec::new();
            }
            if !focus {
                let went = went_to(state, s);
                let title = went.data["title"].as_str().unwrap_or_default();
                let text = format!("{title} is already running");
                return resume_told(state, tell, Ok(Done { text, ..went }));
            }
            show(state, pane, Some(tell))
        }
        Ok(Resume::Check(checked)) => {
            let ask = ResumeAsk {
                tell: tell.clone(),
                prompt,
                checked,
                kind,
                focus,
                via_focus,
            };
            match state.tmux.ask(Asked::Resume(ask), list_panes()) {
                Some(query) => vec![query],
                None => resume_told(state, tell, Err(OpError(NO_TERMINAL.into()))),
            }
        }
    }
}

/// A resume's or restart's pane query came back. The tabs were listed while other inputs
/// ran, so the checks are run again first (a restart's own, with its agent read again).
/// Then step 6: a tab no binding holds whose agent runs the conversation refuses it; a
/// listing that failed goes on, since steps 1–5 still guard it. Then one commit, R13a's or
/// a restart's (R24), and the window; a restart kills its old tab between the two (with a
/// cockpit, the window waits for the kill's vacate to end: [`released`]).
pub(crate) fn resumed(
    state: &mut State,
    now: &Now,
    ask: ResumeAsk,
    panes: Result<Vec<PaneInfo>, ()>,
) -> Vec<Effect> {
    let ResumeAsk {
        tell,
        prompt,
        checked,
        kind,
        focus,
        via_focus,
    } = ask;
    let reply = |state: &State, result| resume_told(state, tell.clone(), result);
    let mut tx = Tx::new(now);
    let mut fx = Vec::new();
    let again = ready(state).and_then(|_| match kind {
        LaunchKind::Restart => check_restart(state, &mut tx, &mut fx, checked.id),
        LaunchKind::Open | LaunchKind::Resume => check(state, &mut tx, &mut fx, checked.id, kind),
    });
    fx.extend(post_commit(state, tx));
    let checked = match again {
        // Unchanged, its tab to kill too: the listing answers for it.
        Ok(Resume::Check(c)) if c == checked => c,
        // Running, opening or refused by now, or its conversation or folder moved: it goes
        // on as a new resume would (a moved one looks at the tabs again).
        other => {
            fx.extend(go_on(state, tell, kind, (focus, via_focus), prompt, other));
            return fx;
        }
    };
    let Link::Up { conn: link, .. } = state.tmux().link else {
        fx.extend(reply(state, Err(OpError(NO_TERMINAL.into()))));
        return fx;
    };
    let id = checked.id;
    match panes {
        Ok(panes) => {
            let inspect = state.deps().inspect;
            // A tab an untracked binding holds counts too: its agent may have left, and the
            // user typed this conversation's there since. A restart's own tab is the one it
            // replaces.
            let free = |p: &PaneInfo| {
                bound_session(state, p.pane)
                    .is_none_or(|s| state.binding(s).is_some_and(|b| !b.tracked))
                    && Some(p.pane) != checked.kill
            };
            let running = panes.iter().find(|p| {
                !p.dead
                    && free(p)
                    && inspect(p.pid, &p.start).agent().is_some_and(|a| {
                        checked.starts.conversation().is_some_and(|(kind, conv)| {
                            a.kind == kind && a.conversation.as_deref() == Some(conv)
                        })
                    })
            });
            if let Some(p) = running {
                let pane = p.pane;
                fx.extend(reply(
                    state,
                    Err(OpError(format!(
                        "it's already running in tab {pane}; adopt it with moactl adopt {pane}"
                    ))),
                ));
                return fx;
            }
        }
        Err(()) => fx.push(warn(format!(
            "listing the tabs failed; resuming session {id} without looking for its agent"
        ))),
    }

    let Some(s) = state.session(id).cloned() else {
        fx.extend(reply(state, Err(OpError(LOST.into()))));
        return fx;
    };
    let mut tx = Tx::new(now);
    let live = Session {
        lifecycle: Lifecycle::Live,
        asleep_at: None,
        location: Location::Here,
        ..s
    };
    let codex = matches!(checked.starts, Starts::Codex(_));
    // A resumed or restarted Codex tab sends nothing until its first prompt, so its row says
    // so (the old agent's state is history); a Claude resume is idle as of now.
    let idle = |s: Session| Session {
        activity: Activity::Idle,
        activity_why: codex.then(|| NOT_STARTED.to_string()),
        activity_at: Some(now.wall),
        last_seen_at: Some(now.wall),
        ..s
    };
    let (changes, text) = match checked.kill {
        // R24: the old binding goes first, so the old tab's exit isn't the session's end. The
        // session stays live and here, its launch waiting. A Claude restart's row is as it was.
        Some(_) => {
            let live = if codex { idle(live) } else { live };
            (
                vec![Change::DeletePaneBinding(id), Change::Session(live)],
                format!("restarted {} under moa", checked.title),
            )
        }
        // R13a.
        None => {
            let live = idle(Session {
                resume_failed: false,
                // The folder it runs in, which the reply names.
                cwd: Some(checked.folder.clone()),
                ..live
            });
            (
                vec![Change::Session(live)],
                format!("resumed {}", checked.title),
            )
        }
    };
    if let Err(e) = tx.ui(state, changes, text) {
        fx.extend(reply(state, Err(e)));
        return fx;
    }
    if matches!(checked.starts, Starts::Codex(Some(_))) {
        codex::mark_resuming(state, id);
    }
    // Saved: the old agent's hooks are history only from now on, however late they come, and
    // its tab goes before the new one opens (R15, R24). With no cockpit, the kill goes first
    // on the same connection. With one, the kill is the cockpit queue's vacate, and the new
    // tab waits for it to end ([`released`]).
    let mut held = None;
    if let Some(pane) = checked.kill {
        state.restarted.insert(id, (tx.wall, pane));
        kill_tab(state, &mut tx, id, pane);
        held = tx.vacates.iter().any(|(p, _)| *p == pane).then_some(pane);
    }
    let (answer, waiters) = match tell {
        Tell::Reply(conn, req) if via_focus => (None, vec![(conn, req)]),
        tell => (Some(tell), Vec::new()),
    };
    state.tmux.wait_open(
        id,
        Launching {
            reply: answer,
            kind,
            focus,
            waiters,
            launched_at: tx.wall,
            said: None,
        },
    );
    let window = match &checked.starts {
        Starts::Claude(conv) => {
            let spec = LaunchSpec {
                id,
                title: &checked.title,
                folder: &checked.folder,
                store: &checked.store,
                launcher: &checked.launcher,
                conv: Conv::Resume(conv),
                prompt: prompt.as_deref(),
            };
            new_window(state, link, &spec)
        }
        Starts::Codex(resume) => {
            // Queued before the window, which goes after the commit's effects.
            if let Some(rules) = codex::rules_write(state, &checked.store) {
                tx.after(rules);
            }
            let spec = CodexSpec {
                id,
                title: &checked.title,
                folder: &checked.folder,
                store: &checked.store,
                launcher: &checked.launcher,
                resume: resume.as_deref(),
                prompt: prompt.as_deref(),
            };
            codex_window(state, link, &spec)
        }
    };
    // Held before `post_commit` queues the vacate, so its end always finds the window
    // waiting. With the link up, the vacate first asks its listing: it ends in a later input.
    if let Some(pane) = held {
        state.cockpit.held.insert(pane, Held { id, window });
        fx.extend(post_commit(state, tx));
        return fx;
    }
    fx.extend(post_commit(state, tx));
    fx.push(window);
    fx
}

/// The restarts held for their old agent's vacate (R24), once it ended: taken down (or
/// already gone), the new tab opens; not, the restart is refused and its launch ends as a
/// tab that couldn't open would, its session asleep and its old agent's events counting
/// again. A launch the link already answered is left as it was told.
pub(crate) fn released(state: &mut State, now: &Now) -> Vec<Effect> {
    let ended = std::mem::take(&mut state.cockpit.vacated);
    let mut fx = Vec::new();
    for (pane, done) in ended {
        let Some(Held { id, window }) = state.cockpit.held.remove(&pane) else {
            continue;
        };
        if state.tmux.launching(id).is_none() {
            continue;
        }
        if done {
            fx.push(window);
            continue;
        }
        let Some(launching) = state.tmux.forget_open(id) else {
            continue;
        };
        state.restarted.remove(&id);
        // Its old agent still runs: its events are no longer a killed tab's.
        if state.killed.get(&id).is_some_and(|(_, p)| *p == pane) {
            state.killed.remove(&id);
        }
        let mut tx = Tx::new(now);
        let mut logs = vec![warn(format!(
            "session {id} wasn't restarted: its old agent in {pane} couldn't be taken down"
        ))];
        end_launch(state, &mut tx, id, launching.kind, false, &mut logs);
        fx.extend(logs);
        fx.extend(post_commit(state, tx));
        fx.extend(all_told(
            state,
            launching,
            Err(OpError(OLD_TAB_STAYED.into())),
        ));
    }
    fx
}

/// What tells a launch's caller and its focus waiters, who all hear `result`; the caller
/// after the launch's `said` ([`said_over`]).
fn all_told(state: &State, l: Launching, result: Result<Done, OpError>) -> Vec<Effect> {
    let reply = told(state, l.reply, said_over(l.said.as_ref(), result.clone()));
    let waiters = l
        .waiters
        .into_iter()
        .filter_map(|(conn, req)| told(state, Some(Tell::Reply(conn, req)), result.clone()));
    reply.into_iter().chain(waiters).collect()
}

/// What a launch's caller hears of `result`, when the launch has something to say first
/// ([`Said`]): `{said} · {text}` with the said data, or `{said} · but its session didn't
/// open: {why}`. Else `result`.
pub(crate) fn said_over(
    said: Option<&Said>,
    result: Result<Done, OpError>,
) -> Result<Done, OpError> {
    let Some(said) = said else {
        return result;
    };
    match result {
        Ok(done) => Ok(Done {
            text: format!("{} · {}", said.text, done.text),
            data: said.data.clone(),
        }),
        Err(OpError(why)) => Err(OpError(format!(
            "{} · but its session didn't open: {why}",
            said.text
        ))),
    }
}

pub(crate) fn warn(message: String) -> Effect {
    log(LogLevel::Warn, message)
}

/// The answers to launches whose tab tmux reported on, or that the link went away from:
/// each pane bound and tagged (and brought to the screen, when asked), or its session
/// ended or put back to sleep, in one commit; then the replies.
pub(crate) fn opened(state: &mut State, now: &Now, settled: Vec<Settled>) -> Vec<Effect> {
    let mut tx = Tx::new(now);
    let mut logs = Vec::new();
    let mut after = Vec::new();
    for Settled {
        id,
        mut launching,
        end,
    } in settled
    {
        let (result, went) = match end {
            OpenEnd::Bound { pane, pid } => bind(
                state,
                &mut tx,
                id,
                pane,
                pid,
                &mut launching,
                &mut logs,
                &mut after,
            ),
            OpenEnd::Failed(why) => {
                // tmux's first line and ids only: no record contents.
                logs.push(warn(match why {
                    Some(line) => format!("tmux couldn't open a tab for session {id}: {line}"),
                    None => format!("tmux's answer about the tab for session {id} didn't parse"),
                }));
                end_launch(state, &mut tx, id, launching.kind, true, &mut logs);
                (Err(OpError(NO_TAB.into())), None)
            }
            OpenEnd::Gone => {
                end_launch(state, &mut tx, id, launching.kind, false, &mut logs);
                (Err(OpError(WENT_AWAY.into())), None)
            }
        };
        // A caller that went has nobody to tell; its tab was still bound or ended above. A
        // key's client is told by notice.
        let answer = said_over(launching.said.as_ref(), result.clone());
        after.extend(told(state, launching.reply, answer));
        // A focus waiter hears where it went, or else what the launch heard.
        let went = went.map(Ok).unwrap_or(result);
        after.extend(
            launching
                .waiters
                .into_iter()
                .map(|(conn, req)| Effect::Reply {
                    conn,
                    req,
                    result: went.clone(),
                }),
        );
    }
    let mut fx = logs;
    fx.extend(post_commit(state, tx));
    fx.extend(after);
    fx
}

/// The launches whose commit a reload doesn't show: it failed, so their new window (and a
/// restart's kill) was dropped with it and no tab opened. Each is answered so and stops
/// waiting, so a later resume or focus doesn't join it and close, sleep and adopt don't
/// find it still opening. The session is as the reload has it, as it was before the
/// launch: a resumed one asleep or ended, a restarted one still in its adopted tab, whose
/// agent's own events count again. One left live with no tab goes to sleep at the
/// reconcile the reload asks for (R5).
pub(crate) fn lost_opens(state: &mut State) -> Vec<Effect> {
    let lost: Vec<(SessionId, LaunchKind)> = state
        .tmux()
        .launches()
        .filter(|(id, l)| !launch_saved(state, *id, l))
        .map(|(id, l)| (id, l.kind))
        .collect();
    let mut fx = Vec::new();
    for (id, kind) in lost {
        if kind == LaunchKind::Restart {
            state.restarted.remove(&id);
        }
        // A restart's session is still live in its old tab: that tab's end is not a resume
        // Codex couldn't serve.
        codex::unmark_resuming(state, id);
        let Some(l) = state.tmux.forget_open(id) else {
            continue;
        };
        fx.extend(all_told(state, l, Err(OpError(NOT_SAVED.into()))));
    }
    fx
}

/// Whether the state shows launch `l` of session `id` committed: an `open`'s session
/// exists; a resume's is live as R13a left it, with `activity_at` at the launch's time or
/// later (only newer events move it); a restart's old binding is gone (its commit deleted it,
/// and nothing binds the session while the launch waits).
fn launch_saved(state: &State, id: SessionId, l: &Launching) -> bool {
    let Some(s) = state.session(id) else {
        return false;
    };
    match l.kind {
        LaunchKind::Open => true,
        LaunchKind::Resume => {
            s.lifecycle == Lifecycle::Live && s.activity_at.is_some_and(|t| t >= l.launched_at)
        }
        LaunchKind::Restart => state.binding(id).is_none(),
    }
}

/// A bound launch's reply, and what its focus waiters hear, when that differs.
type Answers = (Result<Done, OpError>, Option<Done>);

/// Binds the session to its new pane and tags the pane with it, then brings it to the
/// screen when asked (after the commit, in `after`). The binding is stamped with the
/// launch's own time. A show through the cockpit's queue takes the launch's focus waiters,
/// which it answers itself.
#[allow(clippy::too_many_arguments)]
fn bind(
    state: &mut State,
    tx: &mut Tx,
    id: SessionId,
    pane: PaneId,
    pid: i64,
    launching: &mut Launching,
    logs: &mut Vec<Effect>,
    after: &mut Vec<Effect>,
) -> Answers {
    // `settle` reports a pane only while the link it came on is up.
    let Link::Up {
        conn,
        generation,
        socket,
        ..
    } = &state.tmux().link
    else {
        end_launch(state, tx, id, launching.kind, false, logs);
        return (Err(OpError(WENT_AWAY.into())), None);
    };
    let (conn, generation, socket) = (*conn, *generation, socket.clone());
    // The new window is sent only once the session is saved, and a reload that loses it
    // answers the launch then ([`lost_opens`]), so this shouldn't happen. If it does, a tab
    // has opened that nothing tracks: the reply says so.
    let Some(s) = state.session(id).cloned() else {
        logs.push(warn(format!(
            "session {id} got a tab but isn't in the brain"
        )));
        return (Err(OpError(LOST.into())), None);
    };
    if state.tmux.take_exited(pane) {
        // Its agent exited before this answer came: it goes to sleep as `pane_gone` would
        // put it, and no binding is made. The tab did open, so the reply is the one an exit
        // right after this answer would have got; the session shows as asleep, or ended if
        // its clean quit came first. A refused write leaves it live with no binding at all:
        // reconcile puts such sessions to sleep.
        if !lost_agent(state, tx, id, Vec::new()) {
            logs.push(warn(format!("the sleep of session {id} was not saved")));
        }
        return (Ok(launched_reply(state, launching.kind, s)), None);
    }
    let binding = PaneBinding {
        session_id: id,
        server_pid: generation.pid,
        server_start: generation.start,
        socket,
        pane_id: pane.to_string(),
        pane_pid: pid,
        bound_at: launching.launched_at,
        tracked: true,
    };
    // A Codex tab whose folder Codex hasn't a trust entry for shows its question, which
    // sends no event, from the moment it is bound.
    let mut changes = vec![Change::PaneBinding(binding)];
    changes.extend(codex::on_bind(state, &s).map(Change::Session));
    if tx.commit(state, changes).is_err() {
        // The tab runs, untagged: `adopt` binds it to its session (its agent carries
        // `MOA_SESSION`), and so does reconcile at the next connection.
        logs.push(warn(format!("the tab of session {id} was not saved")));
        let text = format!(
            "moa couldn't save which tab it runs in; moactl adopt {pane} binds it, or moa's next connection does"
        );
        return (Err(OpError(text)), None);
    }
    // With a cockpit, the tab is shown through its queue once tagged (L11). The caller is
    // answered here; the focus requests that waited for the tab hear what the show did.
    let queued = launching.focus && through_queue(state);
    let mut cmds = vec![set_pane_option(pane, "@moa_session", &id.to_string())];
    if launching.focus && !queued {
        cmds.extend(focus_cmds(pane));
    }
    after.push(Effect::Tmux {
        conn,
        cmds,
        token: None,
    });
    state.tmux.tag_sent(pane, id);
    if queued {
        let tells = std::mem::take(&mut launching.waiters)
            .into_iter()
            .map(|(conn, req)| Tell::Reply(conn, req))
            .collect();
        after.extend(queue(state, CockpitOp::Show { pane, tells }));
    }
    let went = went_to(state, &s);
    (Ok(launched_reply(state, launching.kind, s)), Some(went))
}

/// A launch's answer, with the id and title (else the handle) for scripts. A resume's
/// commit made `cwd` the folder it was launched in.
fn launched_reply(state: &State, kind: LaunchKind, s: Session) -> Done {
    let title = title_of(state, &s);
    let cwd = s.cwd.unwrap_or_default();
    let text = match kind {
        LaunchKind::Open => format!(
            "opened {title} with {} in {cwd}",
            s.account.unwrap_or_default()
        ),
        LaunchKind::Resume => format!("resumed {title} in {cwd}"),
        LaunchKind::Restart => format!("restarted {title} under moa"),
    };
    Done {
        text,
        data: json!({ "id": s.id, "title": title }),
    }
}

/// A session's title, unless it has none: empty or only spaces is none.
fn named(s: &Session) -> Option<String> {
    s.title.clone().filter(|t| !t.trim().is_empty())
}

/// What a session is called in a launch's answers: its title, else its handle.
pub(crate) fn title_of(state: &State, s: &Session) -> String {
    named(s).unwrap_or_else(|| state.handle_of(s.id))
}

/// `went to <title>`: the title, else the handle.
fn went_to(state: &State, s: &Session) -> Done {
    shown(state, s.id, false)
}

/// What a show of session `id` answers: 4b's `went to <title>`, or, when it was `swapped`
/// into the agent spot, that it was brought into the cockpit; with its id and title.
pub(crate) fn shown(state: &State, id: SessionId, swapped: bool) -> Done {
    let title = match state.session(id) {
        Some(s) => title_of(state, s),
        None => state.handle_of(id),
    };
    let text = match swapped {
        true => BROUGHT.to_string(),
        false => format!("went to {title}"),
    };
    Done {
        text,
        data: json!({ "id": id, "title": title }),
    }
}

/// Brings the agent in `pane` to the screen, and tells `tell` (L11). With a cockpit, or a
/// cockpit operation queued, it goes through the queue (`CockpitOp::Show`), which swaps it
/// into the spot when the layout has one. Otherwise there is no spot: 4b's select, sent on
/// its own since nothing is saved, then the answer.
pub(crate) fn show(state: &mut State, pane: PaneId, tell: Option<Tell>) -> Vec<Effect> {
    if through_queue(state) {
        let tells = tell.into_iter().collect();
        return queue(state, CockpitOp::Show { pane, tells });
    }
    let Some(conn) = state.tmux().conn() else {
        return told(state, tell, Err(OpError(NO_TERMINAL.into())))
            .into_iter()
            .collect();
    };
    // A pane no session is bound to any more isn't selected.
    let Some(id) = bound_session(state, pane) else {
        return told(state, tell, Err(OpError(GONE.into())))
            .into_iter()
            .collect();
    };
    let mut fx = vec![Effect::Tmux {
        conn,
        cmds: focus_cmds(pane).to_vec(),
        token: None,
    }];
    fx.extend(told(state, tell, Ok(shown(state, id, false))));
    fx
}

/// A launch that got no tab. An `open`'s session ends, marked so when tmux refused it; a
/// resumed or restarted one goes back to sleep, still resumable (R13a).
fn end_launch(
    state: &mut State,
    tx: &mut Tx,
    id: SessionId,
    kind: LaunchKind,
    failed: bool,
    logs: &mut Vec<Effect>,
) {
    let Some(s) = state.session(id).filter(|s| s.lifecycle == Lifecycle::Live) else {
        return;
    };
    let s = match kind {
        LaunchKind::Open => {
            let mut s = s.clone();
            s.lifecycle = Lifecycle::Ended;
            s.resume_failed |= failed;
            s
        }
        LaunchKind::Resume | LaunchKind::Restart => asleep(s, tx.wall),
    };
    if tx.commit(state, vec![Change::Session(s)]).is_err() {
        logs.push(warn(format!("the end of session {id} was not saved")));
    }
}

/// `focus Q`: once the tabs are reconciled, a running session comes to the screen ([`show`]:
/// into the agent spot when the cockpit has one, L11); a session whose tab is opening is
/// brought there once it is bound, and answered then. A tracked tab is shown with nothing
/// saved. An untracked tab goes through resume, whose look at its agent can save (an agent
/// that left puts its session to sleep). Any other session is resumed, and answered once
/// its tab is there (R12).
pub(crate) fn focus(
    state: &mut State,
    now: &Now,
    conn: ConnId,
    req: ReqId,
    q: &str,
) -> Vec<Effect> {
    let reply = |result| Effect::Reply { conn, req, result };
    if let Err(e) = ready(state) {
        return vec![reply(Err(e))];
    }
    let id = match target(state, q) {
        Ok(Target::Session(id)) => id,
        // No session holds it yet: the resume imports it, and answers once its tab is there.
        Ok(Target::Nobody(none)) => return vec![reply(Err(none))],
        Ok(Target::Found(_)) => return start_resume(state, now, conn, req, q, (true, true), None),
        Err(e) => return vec![reply(Err(e))],
    };
    if let Some(launching) = state.tmux.launching(id) {
        launching.waiters.push((conn, req));
        launching.focus = true;
        return Vec::new();
    }
    // A tracked tab is the agent's (R18). An untracked one's agent is read again first, as
    // a resume does ([`check`]), which focuses it while it runs.
    let tracked = state.binding(id).is_some_and(|b| b.tracked);
    match (bound_pane(state, id).filter(|_| tracked), state.session(id)) {
        (Some(pane), Some(_)) => show(state, pane, Some(Tell::Reply(conn, req))),
        _ => start_resume(state, now, conn, req, &id.to_string(), (true, true), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(p: &Path) -> PathBuf {
        p.to_path_buf()
    }

    #[test]
    fn launch_env_modes() {
        let home = Path::new("/h");
        let default = Path::new("/h/.claude");
        let set = (
            vec!["-e".to_string(), "CLAUDE_CONFIG_DIR=/h/.claude".to_string()],
            Vec::<String>::new(),
        );
        assert_eq!(launch_env(default, home, ConfigDirMode::Set, same), set);
        let unset = (
            Vec::<String>::new(),
            vec![
                "/usr/bin/env".to_string(),
                "-u".to_string(),
                "CLAUDE_CONFIG_DIR".to_string(),
            ],
        );
        assert_eq!(
            launch_env(default, home, ConfigDirMode::UnsetForDefault, same),
            unset
        );
        assert_eq!(
            launch_env(
                Path::new("/h/.claude-a"),
                home,
                ConfigDirMode::UnsetForDefault,
                same
            ),
            (
                vec![
                    "-e".to_string(),
                    "CLAUDE_CONFIG_DIR=/h/.claude-a".to_string()
                ],
                Vec::new()
            )
        );
        assert_eq!(CONFIG_DIR_MODE, ConfigDirMode::UnsetForDefault);
    }

    /// The store is compared as `Deps::canonical` spells it: another spelling of the
    /// default store is still the default.
    #[test]
    fn launch_env_compares_canonical_folders() {
        fn resolve(p: &Path) -> PathBuf {
            PathBuf::from(p.display().to_string().replace("/./", "/"))
        }
        let (env, prefix) = launch_env(
            Path::new("/h/./.claude"),
            Path::new("/h"),
            ConfigDirMode::UnsetForDefault,
            resolve,
        );
        assert!(env.is_empty(), "{env:?}");
        assert_eq!(prefix[0], "/usr/bin/env");
    }
}
