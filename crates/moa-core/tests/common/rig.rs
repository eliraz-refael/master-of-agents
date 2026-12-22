//! What reconcile's tests (and those that start from its world) share: sessions A, B and C
//! live and bound on one server, the tabs' lines, and the rig that plays the link.
#![allow(dead_code)]

use std::time::Duration;

use moa_core::effect::{Effect, Input, LogLine, TmuxIn, handle_checked};
use moa_core::live::{DisplayState, display_state};
use moa_core::model::{
    Activity, AgentKind, Conversation, ConversationReason, Inspected, Lifecycle, Location,
    PaneAgent, PaneBinding, Session, SessionId, SpikePane,
};
use moa_core::state::{Deps, Snapshot, State};
use moa_core::tmux::cmd::Cmd;
use moa_core::tmux::ids::{ClientName, Generation};
use moa_core::{Now, UtcMs};
use moa_testkit::brain::TypicalBrain;

use super::{listed, loaded_with};

/// Brain `default` (folder `~/work`), opening with `acct-a`.
pub const TOML: &str = r#"
[brains.default]
folders = ["~/work"]
open_account = "acct-a"

[accounts.acct-a]
kind = "claude"
store = "~/.claude-a"
launcher = "/opt/claude"
"#;

/// The server the bindings were made on, and another one.
pub const G1: Generation = Generation { pid: 100, start: 1 };
pub const G2: Generation = Generation { pid: 200, start: 2 };

// Sessions, by number. A, B and C are live and bound to %1, %2 and %3 on G1.
pub const A: u8 = 1;
pub const B: u8 = 2;
pub const C: u8 = 3;
pub const D: u8 = 4;
pub const E: u8 = 5;
pub const F: u8 = 6;
pub const G: u8 = 7;
pub const H: u8 = 8;
/// An adopted session (an untracked binding).
pub const U: u8 = 9;
/// A session somewhere else.
pub const X: u8 = 10;

pub fn id(n: u8) -> SessionId {
    format!("00000000-0000-4000-8000-0000000000{n:02x}")
        .parse()
        .unwrap()
}

pub fn tag(n: u8) -> String {
    id(n).to_string()
}

pub fn conv(n: u8) -> String {
    format!("c0000000-0000-4000-8000-0000000000{n:02x}")
}

/// Pane `%n`'s process.
pub fn pid(pane: u32) -> i64 {
    i64::from(pane) * 101
}

pub fn cwd(b: &TypicalBrain, n: u8) -> String {
    b.home.join(format!("work/s{n}")).display().to_string()
}

/// An hour before the typical now.
pub fn earlier(b: &TypicalBrain) -> UtcMs {
    UtcMs(b.now().wall.0 - 3_600_000)
}

pub fn session_in(n: u8, cwd: String, at: UtcMs) -> Session {
    Session {
        id: id(n),
        agent_kind: AgentKind::Claude,
        account: Some("acct-a".into()),
        cwd: Some(cwd.clone()),
        start_cwd: Some(cwd),
        project_id: None,
        title: Some(format!("s{n}")),
        title_locked: false,
        group_path: None,
        lifecycle: Lifecycle::Live,
        activity: Activity::Idle,
        activity_at: Some(at),
        activity_why: None,
        last_prompt: None,
        last_turn_end_at: None,
        seen_at: None,
        asleep_at: None,
        archived_at: None,
        location: Location::Here,
        resume_failed: false,
        created_at: UtcMs(1),
        last_seen_at: Some(at),
    }
}

pub fn conversation(n: u8, at: UtcMs) -> Conversation {
    Conversation {
        agent_kind: AgentKind::Claude,
        conversation_id: conv(n),
        session_id: id(n),
        store_dir: None,
        spike_account: None,
        reason: ConversationReason::Start,
        first_seen_at: at,
        last_seen_at: at,
        transcript_path: None,
        transcript_present: None,
        transcript_checked_at: None,
    }
}

pub fn binding(n: u8, generation: Generation, pane: u32, tracked: bool) -> PaneBinding {
    PaneBinding {
        session_id: id(n),
        server_pid: generation.pid,
        server_start: generation.start,
        socket: "moa".into(),
        pane_id: format!("%{pane}"),
        pane_pid: pid(pane),
        bound_at: UtcMs(1),
        tracked,
    }
}

pub fn spike(n: u8, pane: u32, tmux: Option<&str>) -> SpikePane {
    SpikePane {
        session_id: id(n),
        pane_id: format!("%{pane}"),
        tmux: tmux.map(str::to_string),
        imported_at: UtcMs(1),
    }
}

/// A Claude agent, its store the default one.
pub fn claude(conversation: Option<String>, moa_session: Option<String>) -> PaneAgent {
    PaneAgent {
        kind: AgentKind::Claude,
        store_dir: None,
        conversation,
        moa_session,
        moa_brain: None,
        title: None,
        group: None,
        started_at: None,
    }
}

pub fn no_agent(_: i64, _: &[String]) -> Inspected {
    Inspected::from(None)
}

/// The typical brain with its own sessions ended and its spike panes gone, so that only
/// this test's sessions take part: A, B and C, live and bound on G1.
pub struct World {
    pub b: TypicalBrain,
    pub snap: Snapshot,
    pub toml: &'static str,
}

impl World {
    pub fn new() -> World {
        World::under(TOML)
    }

    /// [`World::new`] under `toml`.
    pub fn under(toml: &'static str) -> World {
        let b = TypicalBrain::new();
        let mut snap = b.snapshot();
        for s in &mut snap.sessions {
            s.lifecycle = Lifecycle::Ended;
        }
        snap.pane_bindings.clear();
        snap.spike_panes.clear();
        let mut w = World { b, snap, toml };
        for (n, pane) in [(A, 1), (B, 2), (C, 3)] {
            w.add(n);
            w.snap.pane_bindings.push(binding(n, G1, pane, true));
        }
        w
    }

    /// A live session `n` in its own folder, on its conversation, with no binding.
    pub fn add(&mut self, n: u8) -> &mut Session {
        let at = earlier(&self.b);
        self.snap.sessions.push(session_in(n, cwd(&self.b, n), at));
        self.snap.conversations.push(conversation(n, at));
        self.snap.sessions.last_mut().unwrap()
    }

    pub fn conversation(&mut self, n: u8) -> &mut Conversation {
        self.snap
            .conversations
            .iter_mut()
            .find(|c| c.session_id == id(n))
            .unwrap()
    }

    /// The state, with `inspect` as its process reads; the start drain not yet run.
    pub fn load(self, inspect: fn(i64, &[String]) -> Inspected) -> Rig {
        self.load_with(Deps {
            inspect,
            ..Deps::default()
        })
    }

    /// [`World::load`] with `deps`, in the typical home.
    pub fn load_with(self, deps: Deps) -> Rig {
        let deps = Deps {
            home: self.b.home.clone(),
            ..deps
        };
        let st = loaded_with(&self.b, self.toml, deps, self.snap.clone());
        Rig {
            b: self.b,
            st,
            snap: self.snap,
        }
    }

    /// [`World::load`], then the start drain.
    pub fn drained(self, inspect: fn(i64, &[String]) -> Inspected) -> Rig {
        let mut r = self.load(inspect);
        r.input(Input::StartDrained);
        r
    }
}

pub struct Rig {
    pub b: TypicalBrain,
    pub st: State,
    pub snap: Snapshot,
}

impl Rig {
    pub fn input(&mut self, input: Input) -> Vec<Effect> {
        handle_checked(&mut self.st, input, self.b.now())
    }

    pub fn connect(&mut self, generation: Generation) -> Vec<Effect> {
        self.connect_on(1, generation)
    }

    /// The link comes up on connection `conn`.
    pub fn connect_on(&mut self, conn: u64, generation: Generation) -> Vec<Effect> {
        self.connect_at(conn, generation, "moa")
    }

    /// The link comes up on connection `conn`, to the server at `socket`.
    pub fn connect_at(&mut self, conn: u64, generation: Generation, socket: &str) -> Vec<Effect> {
        self.input(Input::Tmux(TmuxIn::Connected {
            conn,
            generation,
            version: "3.5a".into(),
            ctl: ClientName("client-9".into()),
            socket: socket.into(),
        }))
    }

    pub fn listed(&mut self, info: &[String], start: &[String]) -> Vec<Effect> {
        let info: Vec<&str> = info.iter().map(String::as_str).collect();
        let start: Vec<&str> = start.iter().map(String::as_str).collect();
        listed(&mut self.st, &self.b, &info, &start)
    }

    pub fn session(&self, n: u8) -> &Session {
        self.st.session(id(n)).unwrap()
    }

    pub fn is_asleep(&self, n: u8) -> bool {
        let s = self.session(n);
        s.lifecycle == Lifecycle::Ended
            && s.asleep_at == Some(self.b.now().wall)
            && display_state(s, self.b.now().wall).0 == DisplayState::Asleep
            && self.st.binding(id(n)).is_none()
    }

    pub fn is_live(&self, n: u8) -> bool {
        let s = self.session(n);
        s.lifecycle == Lifecycle::Live && s.asleep_at.is_none()
    }

    pub fn bound_to(&self, n: u8) -> Option<&PaneBinding> {
        self.st.binding(id(n))
    }

    /// A moment `ms` after the typical now.
    pub fn later(&self, ms: i64) -> Now {
        let now = self.b.now();
        Now::at(UtcMs(now.wall.0 + ms), Duration::from_secs(1), now.tz)
    }
}

/// A `PANE_INFO` line for a live pane, tagged `tag` (empty: none).
pub fn pane(n: u32, tag: &str, cwd: &str) -> String {
    format!("I\t%{n}\t{}\t0\t\t\t{tag}\t{cwd}", pid(n))
}

pub fn dead(n: u32, tag: &str, cwd: &str) -> String {
    format!("I\t%{n}\t{}\t1\t\t\t{tag}\t{cwd}", pid(n))
}

pub fn adopted(n: u32, tag: &str, cwd: &str) -> String {
    format!("I\t%{n}\t{}\t0\t\t1\t{tag}\t{cwd}", pid(n))
}

/// A terminal moa opened (`@moa_term`), tagged `tag` (empty: none).
pub fn terminal(n: u32, tag: &str, cwd: &str) -> String {
    format!("I\t%{n}\t{}\t0\t1\t\t{tag}\t{cwd}", pid(n))
}

/// A `PANE_START` line.
pub fn start(n: u32, cmd: &str) -> String {
    format!("S\t%{n}\t{cmd}")
}

/// A, B and C's panes, alive and tagged.
pub fn abc(b: &TypicalBrain) -> Vec<String> {
    vec![
        pane(1, &tag(A), &cwd(b, A)),
        pane(2, &tag(B), &cwd(b, B)),
        pane(3, &tag(C), &cwd(b, C)),
    ]
}

pub fn logs(fx: &[Effect]) -> Vec<&str> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Log(LogLine { message, .. }) => Some(message.as_str()),
            _ => None,
        })
        .collect()
}

pub fn has_log(fx: &[Effect], line: &str) -> bool {
    logs(fx).contains(&line)
}

pub fn set_tag(pane: u32, n: u8) -> Cmd {
    Cmd::new("set-option").args([
        "-p".to_string(),
        "-t".to_string(),
        format!("%{pane}"),
        "@moa_session".to_string(),
        tag(n),
    ])
}

/// Where the untokened command `cmd` is sent among `fx`, and where the first `Persist` is.
pub fn after_persist(fx: &[Effect], cmd: &Cmd) -> bool {
    let persist = fx.iter().position(|e| matches!(e, Effect::Persist(_)));
    let sent = fx
        .iter()
        .position(|e| matches!(e, Effect::Tmux { token: None, cmds, .. } if cmds.contains(cmd)));
    matches!((persist, sent), (Some(p), Some(s)) if p < s)
}
