//! The rig Codex's tests share: the accounts, a brain whose link is up and that opens a
//! Codex tab, and a hook from the session it opened.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use moa_core::UtcMs;
use moa_core::change::Change;
use moa_core::effect::{Effect, Input, TmuxIn, handle_checked};
use moa_core::hook::{HookEnvelope, HookKind};
use moa_core::model::{AgentKind, Conversation, Inspected, PaneAgent, Session, SessionId};
use moa_core::op::{ConnId, Op, ReqId};
use moa_core::state::{CallerInfo, Deps, State};
use moa_core::tmux::notify::Notification;
use moa_testkit::brain::TypicalBrain;

use super::rig::*;
use super::*;

pub const TOML: &str = r#"
[brains.default]
folders = ["~/private"]
open_account = "acct-a"

[accounts.acct-a]
kind = "claude"
store = "~/.claude-a"
launcher = "/opt/claude"

[accounts.acct-c]
kind = "codex"
store = "~/.codex-c"
launcher = "/opt/codex"

[accounts.acct-h]
kind = "codex"
store = "~/.codex"
launcher = "/opt/codex"

[accounts.acct-n]
kind = "codex"
store = "~/.codex-n"
"#;

pub const MOA_EXE: &str = "/opt/moa/bin/moa";

/// The hook flags of a Codex launch, written out: one `-c` per event, each hook's command
/// the quoted moa program and `hook codex`.
pub const FLAGS: &str = "--no-daemon --no-alt-screen --dangerously-bypass-hook-trust \
    -c 'hooks.SessionStart=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",timeout=5}]}]' \
    -c 'hooks.UserPromptSubmit=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",async=true}]}]' \
    -c 'hooks.PermissionRequest=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",async=true}]}]' \
    -c 'hooks.PreToolUse=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",async=true}]}]' \
    -c 'hooks.PostToolUse=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",async=true}]}]' \
    -c 'hooks.PreModelRequest=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",async=true}]}]' \
    -c 'hooks.PostModelRequest=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",async=true}]}]' \
    -c 'hooks.Stop=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",async=true}]}]' \
    -c 'hooks.Interrupt=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",timeout=3}]}]' \
    -c check_for_update_on_startup=false";

/// [`TOML`] with `open_account` set to `account` and Codex's flags in the deps, which
/// `tweak` may change; linked.
pub fn world_with(account: &str, tweak: impl FnOnce(&mut Deps)) -> (TypicalBrain, State) {
    let toml = TOML.replace(
        "open_account = \"acct-a\"",
        &format!("open_account = \"{account}\""),
    );
    let b = TypicalBrain::new();
    let mut deps = Deps {
        session_plugin: PathBuf::from(PLUGIN),
        home: b.home.clone(),
        codex_flags: moa_agents::codex::launch_flags(Path::new(MOA_EXE)),
        ..Deps::default()
    };
    tweak(&mut deps);
    let snapshot = b.snapshot();
    let mut st = loaded_with(&b, &toml, deps, snapshot);
    link_up(&b, &mut st);
    (b, st)
}

pub fn lantern(b: &TypicalBrain) -> PathBuf {
    b.home.join("private/lantern")
}

pub fn open_with(path: &Path, account: Option<&str>, prompt: Option<&str>) -> Op {
    Op::SessionOpen {
        path: path.to_path_buf(),
        account: account.map(String::from),
        title: None,
        group: None,
        prompt: prompt.map(String::from),
        bg: false,
    }
}

/// Makes `envelope` a Codex agent's, under `acct-c`'s store in `home`, with pid 300.
pub fn as_codex(envelope: &mut HookEnvelope, home: &str) {
    envelope.agent = AgentKind::Codex;
    envelope.store_dir = Some(format!("{home}/.codex-c"));
    envelope.pid = 300;
}

/// A hook from Codex session `session`, in conversation `conv`, `plus_ms` after the brain's
/// now, with `store_dir` `<home>/.codex-c` and pid 300.
pub fn codex_hook(
    b: &TypicalBrain,
    session: SessionId,
    conv: &str,
    seq: u32,
    plus_ms: i64,
    kind: HookKind,
) -> Input {
    let at = UtcMs(b.now().wall.0 + plus_ms);
    let mut envelope: HookEnvelope = envelope(&session.to_string(), conv, at, seq, kind);
    as_codex(&mut envelope, &b.home.display().to_string());
    Input::Hook {
        reply: None,
        envelope,
    }
}

/// Brain `default` owns `~/work` (the folders of [`World`]), with a Claude account and the two
/// Codex ones: `acct-c` on `~/.codex-c` and `acct-h` on `~/.codex`.
pub const RIG_TOML: &str = r#"
[brains.default]
folders = ["~/work"]
open_account = "acct-a"

[accounts.acct-a]
kind = "claude"
store = "~/.claude-a"
launcher = "/opt/claude"

[accounts.acct-c]
kind = "codex"
store = "~/.codex-c"
launcher = "/opt/codex"

[accounts.acct-h]
kind = "codex"
store = "~/.codex"
launcher = "/opt/codex"
"#;

thread_local! {
    /// What a read of each pid finds; a pid not in it runs no agent.
    static AGENTS: RefCell<BTreeMap<i64, Inspected>> = const { RefCell::new(BTreeMap::new()) };
    /// How many reads there have been.
    static READS: Cell<usize> = const { Cell::new(0) };
    /// What a read of moa's rules file finds: `Ok(None)` is no file, `Err` a read that fails.
    static RULES: RefCell<Result<Option<String>, ()>> = const { RefCell::new(Ok(None)) };
}

/// A `Deps::read_text` that answers what [`rules_hold`] or [`rules_unreadable`] set, whatever
/// the path.
pub fn read_rules(_: &Path) -> io::Result<Option<String>> {
    RULES
        .with(|f| f.borrow().clone())
        .map_err(|()| io::Error::other("unreadable"))
}

/// moa's rules file holds `text` from now on; `None` is no file.
pub fn rules_hold(text: Option<&str>) {
    RULES.with(|f| *f.borrow_mut() = Ok(text.map(str::to_string)));
}

/// A read of moa's rules file fails from now on.
pub fn rules_unreadable() {
    RULES.with(|f| *f.borrow_mut() = Err(()));
}

/// `fx` holds one `WriteFile`, of moa's rules to `<home>/.codex-c/rules/moa.rules`, and it
/// comes before the launch's `new-window`.
pub fn rules_written_first(fx: &[Effect], home: &Path) {
    let wrote = writes(fx);
    assert_eq!(wrote.len(), 1, "{fx:?}");
    let (path, text, at) = wrote[0];
    assert_eq!(path, home.join(".codex-c/rules/moa.rules"));
    assert_eq!(text, moa_core::codex::MOA_RULES);
    let window = fx
        .iter()
        .position(|e| matches!(e, Effect::Tmux { token: Some(_), .. }))
        .unwrap();
    assert!(at < window, "{fx:?}");
}

/// The `WriteFile`s in `fx`: path, text and place in `fx`.
pub fn writes(fx: &[Effect]) -> Vec<(&Path, &str, usize)> {
    fx.iter()
        .enumerate()
        .filter_map(|(i, e)| match e {
            Effect::WriteFile { path, text, .. } => Some((path.as_path(), text.as_str(), i)),
            _ => None,
        })
        .collect()
}

/// A `Deps::inspect` that answers what [`runs`] set.
pub fn inspect_pids(pid: i64, _: &[String]) -> Inspected {
    READS.with(|r| r.set(r.get() + 1));
    AGENTS.with(|a| a.borrow().get(&pid).cloned().unwrap_or(Inspected::Gone))
}

/// From now on `pid` runs `agent`.
pub fn runs(pid: i64, agent: PaneAgent) {
    AGENTS.with(|a| a.borrow_mut().insert(pid, Inspected::Agent(agent)));
}

/// No pid runs an agent, and no read has been made.
pub fn nothing_runs() {
    AGENTS.with(|a| a.borrow_mut().clear());
    READS.with(|r| r.set(0));
}

/// How many times [`inspect_pids`] has been asked since [`nothing_runs`].
pub fn reads() -> usize {
    READS.with(Cell::get)
}

/// A Codex agent: `CODEX_HOME` `store` (`None`: unset), running `conversation`, started by
/// `moa_session`, started at `started_at`.
pub fn codex_agent(
    store: Option<&Path>,
    conversation: Option<&str>,
    moa_session: Option<String>,
    started_at: Option<UtcMs>,
) -> PaneAgent {
    PaneAgent {
        kind: AgentKind::Codex,
        store_dir: store.map(|s| s.display().to_string()),
        conversation: conversation.map(str::to_string),
        moa_session,
        moa_brain: None,
        title: None,
        group: None,
        started_at,
    }
}

/// Adds Codex session `n` of `account` to `w`: live, in its own folder, with no conversation
/// and nothing heard from it (`not started yet`), and no binding.
pub fn add_codex<'w>(w: &'w mut World, n: u8, account: &str) -> &'w mut Session {
    w.add(n);
    w.snap.conversations.retain(|c| c.session_id != id(n));
    let s = w.snap.sessions.last_mut().unwrap();
    s.agent_kind = AgentKind::Codex;
    s.account = Some(account.into());
    s.activity_why = Some(moa_core::codex::NOT_STARTED.into());
    s
}

/// A Codex conversation of session `n` on `store`.
pub fn codex_conversation(n: u8, store: &Path, at: UtcMs) -> Conversation {
    Conversation {
        agent_kind: AgentKind::Codex,
        store_dir: Some(store.display().to_string()),
        ..conversation(n, at)
    }
}

/// A `LIST_PANES` line for pane `%n` in its own window, tagged `tag`.
pub fn list_line(n: u32, tag: &str) -> String {
    format!("P %{n} @{n} $0 0 0 0 0 {tag} 0 ")
}

/// Tab `%pane`'s process exits: tmux's `pane-exited` hook.
pub fn pane_exits(r: &mut Rig, pane: u32) -> Vec<Effect> {
    let message = format!("moa:hook pane-exited %{pane}");
    r.input(Input::Tmux(TmuxIn::Notification(Notification::Message(
        message,
    ))))
}

/// The texts of the activity rows `fx` saves, with who wrote each and what it points at.
pub fn activity_rows(fx: &[Effect]) -> Vec<(String, String, Option<String>)> {
    changes(fx)
        .into_iter()
        .filter_map(|c| match c {
            Change::Activity(a) => Some((a.who.to_string(), a.text.clone(), a.ref_id.clone())),
            _ => None,
        })
        .collect()
}

/// `w` loaded, linked and reconciled, tabs A to C and `more` listed: Codex's flags and a real
/// `is_dir` in the deps, which `tweak` may change.
pub fn ready_rig(w: World, more: Vec<String>, tweak: impl FnOnce(&mut Deps)) -> Rig {
    let mut deps = Deps {
        inspect: inspect_pids,
        is_dir: Path::is_dir,
        codex_flags: moa_agents::codex::launch_flags(Path::new(MOA_EXE)),
        ..Deps::default()
    };
    tweak(&mut deps);
    let mut r = w.load_with(deps);
    r.input(Input::StartDrained);
    r.connect(G1);
    let lines = [abc(&r.b), more].concat();
    r.listed(&lines, &[]);
    assert!(r.st.tmux().reconciled());
    r
}

/// `op`, then tmux answers its pane query with tabs A to C and `more`: the launch's effects.
pub fn launched(r: &mut Rig, op: Op, more: &[String]) -> Vec<Effect> {
    launched_in(r, None, op, more).1
}

/// [`launched`] for `op` sent from `folder` (what `moactl` ran in; `None`: a client that sent
/// none): the effects of the request and then the launch's.
pub fn launched_in(
    r: &mut Rig,
    folder: Option<&Path>,
    op: Op,
    more: &[String],
) -> (Vec<Effect>, Vec<Effect>) {
    let fx = send_in(&r.b, &mut r.st, 1, folder, op);
    assert!(queried(&fx), "{fx:?}");
    let mut lines = abc(&r.b);
    lines.extend(more.iter().cloned());
    let launch = r.listed(&lines, &[]);
    (fx, launch)
}

/// [`send`] from `folder`, the caller's working folder.
pub fn send_in(
    b: &TypicalBrain,
    st: &mut State,
    req: u64,
    folder: Option<&Path>,
    op: Op,
) -> Vec<Effect> {
    handle_checked(
        st,
        Input::Client {
            conn: ConnId(1),
            req: ReqId(req),
            caller: CallerInfo {
                cwd: folder.map(Path::to_path_buf),
                ..CallerInfo::default()
            },
            op,
        },
        b.now(),
    )
}

/// `op` from `folder` is refused with nothing saved and no tab asked for: its sentence.
pub fn refused_in(r: &mut Rig, folder: Option<&Path>, op: Op) -> String {
    let fx = send_in(&r.b, &mut r.st, 1, folder, op);
    assert!(changes(&fx).is_empty(), "{fx:?}");
    assert!(!any_tmux(&fx), "{fx:?}");
    refusal(&fx)
}

thread_local! {
    /// The stores (their last folder name) whose folder [`rollout_in`] finds a name in.
    static HAS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// What [`rollout_in`] was asked: store (its last folder name) and name, in order.
    static ASKED: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
}

/// A `Deps::codex_rollout` that answers what [`rollouts_in`] set, and records what it was
/// asked.
pub fn rollout_in(store: &Path, name: &str) -> bool {
    let store = store.file_name().unwrap().to_string_lossy().into_owned();
    ASKED.with(|a| a.borrow_mut().push((store.clone(), name.to_string())));
    HAS.with(|h| h.borrow().contains(&store))
}

/// From now on the name is in the folders of the stores `has` (`.codex-c`, ...); nothing has
/// been asked yet.
pub fn rollouts_in(has: &[&str]) {
    HAS.with(|h| *h.borrow_mut() = has.iter().map(|s| s.to_string()).collect());
    ASKED.with(|a| a.borrow_mut().clear());
}

/// What [`rollout_in`] was asked since [`rollouts_in`].
pub fn rollouts_asked() -> Vec<(String, String)> {
    ASKED.with(|a| a.borrow().clone())
}
