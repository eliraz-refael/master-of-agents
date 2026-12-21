//! What `adopt`'s tests share: the typical brain with a hand-started agent in tab %5, its
//! link played by hand, and the helpers to adopt it and read what came of it.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use moa_core::UtcMs;
use moa_core::effect::{Down, Effect, Input, TmuxIn, TmuxToken, handle_checked};
use moa_core::model::{
    Activity, AgentKind, Conversation, ConversationReason, Inspected, Lifecycle, Location,
    PaneAgent, PaneBinding, Session, SessionId,
};
use moa_core::op::{Done, Op, OpError};
use moa_core::state::Deps;
use moa_core::state::State;
use moa_core::tmux::cmd::Cmd;
use moa_core::tmux::ids::ClientName;
use moa_testkit::brain::TypicalBrain;

use super::*;

/// Brain `default` owns `~/private`, the `work` brain `~/office`. `acct-w` sends its
/// sessions to `work`, `acct-d` runs only in `~/private/boards`, and `mine` is Claude's own
/// default store.
pub const TOML: &str = r#"
[brains.default]
folders = ["~/private"]
open_account = "acct-a"

[brains.work]
folders = ["~/office"]

[accounts.acct-a]
kind = "claude"
store = "~/.claude-a"
launcher = "/opt/claude"

[accounts.acct-w]
kind = "claude"
store = "~/.claude-w"
launcher = "/opt/claude"
brain = "work"

[accounts.acct-d]
kind = "claude"
store = "~/.claude-d"
launcher = "/opt/claude"
only = ["~/private/boards"]

[accounts.acct-c]
kind = "codex"
store = "~/.codex-c"
launcher = "/opt/codex"

[accounts.mine]
kind = "claude"
store = "~/.claude"
launcher = "/opt/claude-mine"
"#;

/// K: live in `~/private/web`, its agent moa's own, in tab %7 (pid 70).
pub const K: &str = "00000000-0000-4000-8000-0000000000b7";
pub const CK: &str = "c0000000-0000-4000-8000-0000000000b7";
/// Z: asleep, on conversation CZ in acct-a's store.
pub const Z: &str = "00000000-0000-4000-8000-0000000000b8";
pub const CZ: &str = "c0000000-0000-4000-8000-0000000000b8";
/// X: live, with a binding of this server naming tab %5.
pub const X: &str = "00000000-0000-4000-8000-0000000000b9";
pub const CX: &str = "c0000000-0000-4000-8000-0000000000b9";
/// A session id the brain doesn't have.
pub const Y: &str = "00000000-0000-4000-8000-0000000000ba";
/// The conversation the hand-started agent in %5 runs.
pub const C9: &str = "C9";

pub fn id(s: &str) -> SessionId {
    s.parse().unwrap()
}

pub fn shown(p: &Path) -> String {
    p.display().to_string()
}

/// A minute before the typical now: when the agent in %5 started.
pub fn started(b: &TypicalBrain) -> UtcMs {
    UtcMs(b.now().wall.0 - 60_000)
}

/// What the newest-transcript lookup was asked: store, folder, held, since.
pub type NewestAsk = (PathBuf, PathBuf, Vec<String>, Option<UtcMs>);

thread_local! {
    /// What a read of each pid finds; a pid not in it runs no agent.
    pub static AGENTS: RefCell<BTreeMap<i64, Inspected>> = const { RefCell::new(BTreeMap::new()) };
    /// What the newest-transcript lookup finds.
    pub static NEWEST: RefCell<Option<String>> = const { RefCell::new(None) };
    pub static NEWEST_ASKED: RefCell<Vec<NewestAsk>> = const { RefCell::new(Vec::new()) };
}

pub fn inspect(pid: i64, _: &[String]) -> Inspected {
    AGENTS.with(|a| a.borrow().get(&pid).cloned().unwrap_or(Inspected::Gone))
}

pub fn newest(store: &Path, cwd: &Path, held: &[String], since: Option<UtcMs>) -> Option<String> {
    let mut held = held.to_vec();
    held.sort();
    NEWEST_ASKED.with(|a| {
        a.borrow_mut()
            .push((store.to_path_buf(), cwd.to_path_buf(), held, since))
    });
    NEWEST.with(|n| n.borrow().clone())
}

/// A Claude started by hand: `CLAUDE_CONFIG_DIR=<store>` (none when `None`), running `conv`.
pub fn claude(store: Option<&Path>, conv: Option<&str>, started_at: UtcMs) -> PaneAgent {
    PaneAgent {
        kind: AgentKind::Claude,
        store_dir: store.map(shown),
        conversation: conv.map(str::to_string),
        moa_session: None,
        moa_brain: None,
        title: None,
        group: None,
        started_at: Some(started_at),
    }
}

pub fn session(b: &TypicalBrain, sid: &str, folder: &str, lifecycle: Lifecycle) -> Session {
    let cwd = shown(&b.home.join(folder));
    let at = UtcMs(b.now().wall.0 - 3_600_000);
    Session {
        id: id(sid),
        agent_kind: AgentKind::Claude,
        account: Some("acct-a".into()),
        cwd: Some(cwd.clone()),
        start_cwd: Some(cwd),
        project_id: None,
        title: Some(folder.rsplit('/').next().unwrap().into()),
        title_locked: false,
        group_path: None,
        lifecycle,
        activity: Activity::Idle,
        activity_at: Some(at),
        activity_why: None,
        last_prompt: None,
        last_turn_end_at: None,
        seen_at: Some(at),
        asleep_at: (lifecycle == Lifecycle::Ended).then_some(at),
        archived_at: None,
        location: Location::Here,
        resume_failed: false,
        created_at: UtcMs(1),
        last_seen_at: Some(at),
    }
}

pub fn conversation(b: &TypicalBrain, sid: &str, conv: &str) -> Conversation {
    Conversation {
        agent_kind: AgentKind::Claude,
        conversation_id: conv.into(),
        session_id: id(sid),
        store_dir: Some(shown(&b.home.join(".claude-a"))),
        spike_account: None,
        reason: ConversationReason::Start,
        first_seen_at: UtcMs(1),
        last_seen_at: UtcMs(1),
        transcript_path: None,
        transcript_present: None,
        transcript_checked_at: None,
    }
}

pub fn binding(sid: &str, pane: &str, pid: i64, tracked: bool) -> PaneBinding {
    PaneBinding {
        session_id: id(sid),
        server_pid: generation().pid,
        server_start: generation().start,
        socket: "moa".into(),
        pane_id: pane.into(),
        pane_pid: pid,
        bound_at: UtcMs(2),
        tracked,
    }
}

/// A `PANE_INFO` line: a live tab, not a terminal, with this tag, in `cwd`.
pub fn line(pane: &str, pid: i64, tag: &str, cwd: &Path) -> String {
    format!("I\t{pane}\t{pid}\t0\t\t\t{tag}\t{}", cwd.display())
}

/// The world before loading: the typical brain plus K (live in %7), Z (asleep) and, when
/// asked, X (live, bound to %5). Shell tab %5 (pid 50) is in `~/private/lantern`.
pub struct World {
    pub b: TypicalBrain,
    pub sessions: Vec<Session>,
    pub conversations: Vec<Conversation>,
    pub bindings: Vec<PaneBinding>,
    /// The tabs reconcile lists.
    pub tabs: Vec<String>,
}

impl World {
    pub fn new() -> World {
        AGENTS.with(|a| a.borrow_mut().clear());
        NEWEST.with(|n| *n.borrow_mut() = None);
        NEWEST_ASKED.with(|a| a.borrow_mut().clear());
        let b = TypicalBrain::new();
        let sessions = vec![
            session(&b, K, "private/web", Lifecycle::Live),
            session(&b, Z, "private/lantern", Lifecycle::Ended),
        ];
        let conversations = vec![conversation(&b, K, CK), conversation(&b, Z, CZ)];
        let tabs = vec![
            line("%5", 50, "", &b.home.join("private/lantern")),
            line("%7", 70, K, &b.home.join("private/web")),
        ];
        World {
            sessions,
            conversations,
            bindings: vec![binding(K, "%7", 70, true)],
            tabs,
            b,
        }
    }

    /// X too, live, its binding of this server naming %5: reconcile keeps it, since %5
    /// isn't tagged yet.
    pub fn with_x() -> World {
        let mut w = World::new();
        w.sessions
            .push(session(&w.b, X, "private/lantern", Lifecycle::Live));
        w.conversations.push(conversation(&w.b, X, CX));
        w.bindings.push(binding(X, "%5", 50, true));
        w
    }

    /// Loaded, linked, drained and reconciled. No tab runs an agent yet as far as `inspect`
    /// knows, so reconcile binds none by its agent.
    pub fn reconciled(self) -> Rig {
        self.reconciled_with(|_| {})
    }

    /// [`World::reconciled`], the deps changed by `tweak` first.
    pub fn reconciled_with(self, tweak: impl FnOnce(&mut Deps)) -> Rig {
        let mut deps = Deps {
            session_plugin: PathBuf::from(PLUGIN),
            home: self.b.home.clone(),
            inspect,
            newest_conversation: newest,
            ..Deps::default()
        };
        tweak(&mut deps);
        let mut snap = self.b.snapshot();
        snap.sessions.extend(self.sessions);
        snap.conversations.extend(self.conversations);
        snap.pane_bindings.extend(self.bindings);
        let mut st = loaded_with(&self.b, TOML, deps, snap);
        link_up(&self.b, &mut st);
        handle_checked(&mut st, Input::StartDrained, self.b.now());
        let tabs: Vec<&str> = self.tabs.iter().map(String::as_str).collect();
        listed(&mut st, &self.b, &tabs, &[]);
        assert!(st.tmux().reconciled());
        let tabs = self.tabs.clone();
        Rig {
            b: self.b,
            st,
            tabs,
        }
    }
}

pub struct Rig {
    pub b: TypicalBrain,
    pub st: State,
    /// The tabs the adopt's listing shows.
    pub tabs: Vec<String>,
}

impl Rig {
    pub fn home(&self) -> PathBuf {
        self.b.home.clone()
    }

    pub fn lantern(&self) -> PathBuf {
        self.b.home.join("private/lantern")
    }

    /// The agent `pid` runs, from now on.
    pub fn runs(&self, pid: i64, agent: PaneAgent) {
        AGENTS.with(|a| a.borrow_mut().insert(pid, Inspected::Agent(agent)));
    }

    /// `pid`'s process can't be read, from now on.
    pub fn unreadable(&self, pid: i64) {
        AGENTS.with(|a| a.borrow_mut().insert(pid, Inspected::Unknown));
    }

    /// %5's agent: started by hand a minute ago, on `store`, running `conv`.
    pub fn in_5(&self, store: Option<&Path>, conv: Option<&str>) {
        self.runs(50, claude(store, conv, started(&self.b)));
    }

    /// `adopt` sent, and only asks for the tabs.
    pub fn ask(&mut self, op: Op) -> Vec<Effect> {
        let fx = send(&self.b, &mut self.st, 1, op);
        assert!(replies(&fx).is_empty(), "{fx:?}");
        assert!(
            fx.iter().any(|e| matches!(
                e,
                Effect::Tmux {
                    token: Some(TmuxToken::Query(_)),
                    ..
                }
            )),
            "{fx:?}"
        );
        fx
    }

    /// `adopt <pane> [flags]`, answered with [`Rig::tabs`].
    pub fn adopt_with(
        &mut self,
        pane: &str,
        title: Option<&str>,
        group: Option<&str>,
        conv: Option<&str>,
    ) -> Vec<Effect> {
        self.ask(adopt_op(pane, title, group, conv));
        let tabs: Vec<&str> = self.tabs.iter().map(String::as_str).collect();
        listed(&mut self.st, &self.b, &tabs, &[])
    }

    pub fn adopt(&mut self, pane: &str) -> Vec<Effect> {
        self.adopt_with(pane, None, None, None)
    }

    /// The tabs show %5 in `folder` instead.
    pub fn five_in(&mut self, folder: &Path) {
        self.tabs[0] = line("%5", 50, "", folder);
    }

    pub fn handle(&self, sid: &str) -> String {
        self.st.handle_of(id(sid))
    }
}

pub fn adopt_op(pane: &str, title: Option<&str>, group: Option<&str>, conv: Option<&str>) -> Op {
    Op::SessionAdopt {
        pane: pane.into(),
        title: title.map(str::to_string),
        group: group.map(str::to_string),
        id: conv.map(str::to_string),
    }
}

pub fn one_reply(fx: &[Effect]) -> Result<Done, OpError> {
    let r = replies(fx);
    assert_eq!(r.len(), 1, "{fx:?}");
    r[0].1.clone()
}

/// The new session's id, from an adopt's reply.
pub fn adopted_id(fx: &[Effect]) -> SessionId {
    let done = one_reply(fx).unwrap();
    done.data["id"].as_str().unwrap().parse().unwrap()
}

/// The options set on tabs (`set-option -p`): moa's tags.
pub fn set_options(fx: &[Effect]) -> Vec<&Cmd> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Tmux {
                cmds, token: None, ..
            } => Some(cmds.iter()),
            _ => None,
        })
        .flatten()
        .filter(|c| c.name() == "set-option" && c.argv().first().is_some_and(|a| a == "-p"))
        .collect()
}

pub fn tag(pane: &str, name: &str, value: &str) -> Cmd {
    Cmd::new("set-option").args(["-p", "-t", pane, name, value])
}

/// A refusal: this text, and nothing saved or sent.
pub fn refused(fx: &[Effect], text: &str) {
    assert_eq!(one_reply(fx), Err(OpError(text.into())), "{fx:?}");
    assert!(changes(fx).is_empty(), "{fx:?}");
    assert!(set_options(fx).is_empty(), "{fx:?}");
}

/// Where in `fx` the first effect matching `f` is.
pub fn at(fx: &[Effect], f: impl Fn(&Effect) -> bool) -> usize {
    fx.iter().position(f).unwrap_or_else(|| panic!("{fx:?}"))
}

/// The tabs as a listing shows them once session `sid` adopted %5: %5 marked and tagged,
/// and K's %7.
pub fn tagged_tabs(r: &Rig, sid: SessionId) -> Vec<String> {
    vec![
        format!("I\t%5\t50\t0\t\t1\t{sid}\t{}", r.lantern().display()),
        line("%7", 70, K, &r.home().join("private/web")),
    ]
}

impl Rig {
    /// Request `req`, `op`, whose one pane query is answered with `tabs`.
    pub fn with_tabs(&mut self, req: u64, op: Op, tabs: &[String]) -> Vec<Effect> {
        let fx = send(&self.b, &mut self.st, req, op);
        assert!(replies(&fx).is_empty(), "{fx:?}");
        let tabs: Vec<&str> = tabs.iter().map(String::as_str).collect();
        listed(&mut self.st, &self.b, &tabs, &[])
    }
}

impl Rig {
    /// The link is lost and comes back on the same server: reconcile lists the tabs, which
    /// are answered with `tabs`.
    pub fn reconnect(&mut self, tabs: &[String]) -> Vec<Effect> {
        feed(&self.b, &mut self.st, TmuxIn::Down(Down::Lost));
        feed(
            &self.b,
            &mut self.st,
            TmuxIn::Connected {
                conn: 2,
                generation: generation(),
                version: "3.5a".into(),
                ctl: ClientName("client-9".into()),
                socket: "moa".into(),
            },
        );
        let tabs: Vec<&str> = tabs.iter().map(String::as_str).collect();
        listed(&mut self.st, &self.b, &tabs, &[])
    }
}
