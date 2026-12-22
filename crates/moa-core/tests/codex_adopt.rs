//! `adopt %N` of a Codex started by hand (slice 2, design §6): its conversation is the one
//! its command line names (`codex resume <id>`) or `--id`, never a guess; the session is an
//! untracked Codex one; and a moa-started Codex tab bound late still gets the trust need.

mod common;

use moa_core::UtcMs;
use moa_core::codex::{NOT_STARTED, TRUST_NEED};
use moa_core::model::{
    Activity, AgentKind, Conversation, ConversationReason, Inspected, Lifecycle, Session, Trust,
};
use moa_core::op::{Done, Op};
use serde_json::json;

use common::adopt::{
    AGENTS, C9, NEWEST, NEWEST_ASKED, Rig, World, adopted_id, conversation, id, one_reply, refused,
    session, set_options, shown, tag, tagged_tabs,
};
use common::codex::codex_agent;

const NO_CODEX_CONVERSATION: &str =
    "moa can't tell which conversation that Codex runs; pass its id with --id";
const NO_ACCOUNT: &str = "moa doesn't know the account that agent runs under; add it to moa.toml";
/// A sleeping Codex session of acct-c, on conversation `CQ`.
const Q: &str = "00000000-0000-4000-8000-0000000000c1";
const CQ: &str = "01b00000-0000-7000-8000-0000000000c1";
/// The conversation the hand-started Codex runs.
const X: &str = "01b00000-0000-7000-8000-0000000000c9";
/// A Codex session of acct-c that moa started and never saw start.
const N: &str = "00000000-0000-4000-8000-0000000000c2";

impl Rig {
    /// %5's agent: a Codex started by hand a minute ago on `CODEX_HOME` `~/.codex-c` (unset
    /// when `store` is false), running `conv`.
    fn codex_in_5(&self, store: bool, conv: Option<&str>) {
        let home = self.home().join(".codex-c");
        self.runs(
            50,
            codex_agent(
                store.then_some(home.as_path()),
                conv,
                None,
                Some(UtcMs(self.b.now().wall.0 - 60_000)),
            ),
        );
    }
}

/// `session`, as a Codex one of acct-c.
fn codex_session(w: &World, sid: &str, lifecycle: Lifecycle) -> Session {
    Session {
        agent_kind: AgentKind::Codex,
        account: Some("acct-c".into()),
        ..session(&w.b, sid, "private/lantern", lifecycle)
    }
}

fn codex_conv(w: &World, sid: &str, conv: &str) -> Conversation {
    Conversation {
        agent_kind: AgentKind::Codex,
        store_dir: Some(shown(&w.b.home.join(".codex-c"))),
        ..conversation(&w.b, sid, conv)
    }
}

#[test]
fn a_hand_started_codex_is_adopted_by_its_resume_id() {
    let mut r = World::new().reconciled();
    r.codex_in_5(true, Some(X));
    let fx = r.adopt("%5");
    let lantern = shown(&r.lantern());

    let new = adopted_id(&fx);
    assert_eq!(
        one_reply(&fx),
        Ok(Done {
            text: format!("adopted {X} (acct-c) in {lantern} as lantern [-]"),
            data: json!({ "id": new, "title": "lantern" }),
        })
    );
    let s = r.st.session(new).unwrap();
    assert_eq!(s.agent_kind, AgentKind::Codex);
    assert_eq!(s.account.as_deref(), Some("acct-c"));
    assert_eq!((s.lifecycle, s.activity), (Lifecycle::Live, Activity::Idle));
    assert_eq!(s.activity_why, None);
    let convs: Vec<&Conversation> = r.st.conversations_of(new).collect();
    assert_eq!(convs.len(), 1);
    assert_eq!(
        (convs[0].agent_kind, convs[0].conversation_id.as_str()),
        (AgentKind::Codex, X)
    );
    assert_eq!(convs[0].reason, ConversationReason::Adopt);
    assert_eq!(
        convs[0].store_dir.as_deref(),
        Some(shown(&r.home().join(".codex-c")).as_str())
    );
    assert_eq!(r.st.binding(new).map(|b| b.tracked), Some(false));
    assert_eq!(
        set_options(&fx),
        vec![
            &tag("%5", "@moa_adopted", "1"),
            &tag("%5", "@moa_session", &new.to_string())
        ]
    );
}

#[test]
fn a_codex_naming_no_conversation_needs_the_id() {
    let mut r = World::new().reconciled();
    r.codex_in_5(true, None);
    NEWEST.with(|n| *n.borrow_mut() = Some(C9.into()));
    refused(&r.adopt("%5"), NO_CODEX_CONVERSATION);

    let fx = r.adopt_with("%5", None, None, Some(X));
    let new = adopted_id(&fx);
    assert_eq!(
        r.st.conversations_of(new).next().unwrap().conversation_id,
        X
    );
    assert_eq!(r.st.session(new).unwrap().agent_kind, AgentKind::Codex);
    assert!(NEWEST_ASKED.with(|a| a.borrow().is_empty()));
}

#[test]
fn adopting_a_known_codex_conversation_wakes_its_session() {
    let mut w = World::new();
    w.sessions.push(codex_session(&w, Q, Lifecycle::Ended));
    w.conversations.push(codex_conv(&w, Q, CQ));
    let mut r = w.reconciled();
    r.codex_in_5(true, Some(CQ));
    let sessions = r.st.sessions().count();
    let fx = r.adopt("%5");
    assert_eq!(adopted_id(&fx), id(Q));
    assert_eq!(r.st.sessions().count(), sessions);
    let s = r.st.session(id(Q)).unwrap();
    assert_eq!((s.lifecycle, s.asleep_at), (Lifecycle::Live, None));
    assert_eq!(s.agent_kind, AgentKind::Codex);
    assert_eq!(
        (s.activity, s.activity_why.as_deref()),
        (Activity::Idle, None)
    );
    assert_eq!(r.st.conversations_of(id(Q)).count(), 1);
    assert_eq!(r.st.binding(id(Q)).map(|b| b.tracked), Some(false));
    assert_eq!(r.st.binding(id(Q)).unwrap().pane_id, "%5");
}

#[test]
fn a_codex_in_an_unlisted_store_is_refused() {
    // `CODEX_HOME` unset: `~/.codex`, and no account lists it.
    let mut r = World::new().reconciled();
    r.codex_in_5(false, Some(X));
    refused(&r.adopt("%5"), NO_ACCOUNT);
}

#[test]
fn a_codex_on_a_claude_accounts_store_is_refused() {
    let mut r = World::new().reconciled();
    let claude_store = r.home().join(".claude-a");
    r.runs(
        50,
        codex_agent(Some(&claude_store), Some(X), None, Some(UtcMs(1))),
    );
    refused(&r.adopt("%5"), NO_ACCOUNT);
}

#[test]
fn a_later_codex_in_the_same_shell_isnt_the_session() {
    for names_x in [false, true] {
        let mut r = World::new().reconciled();
        r.codex_in_5(true, Some(X));
        let new = adopted_id(&r.adopt("%5"));
        let store = r.home().join(".codex-c");
        let started = UtcMs(r.b.now().wall.0 + 60_000);
        let conv = names_x.then_some(X);
        r.runs(50, codex_agent(Some(&store), conv, None, Some(started)));
        let tabs = tagged_tabs(&r, new);
        r.with_tabs(2, Op::SessionLs { all: false }, &tabs);
        let case = format!("names X: {names_x}");
        if names_x {
            assert!(r.st.binding(new).is_some(), "{case}");
            assert_eq!(r.st.session(new).unwrap().lifecycle, Lifecycle::Live);
        } else {
            assert!(r.st.binding(new).is_none(), "{case}");
            let s = r.st.session(new).unwrap();
            assert_eq!(s.lifecycle, Lifecycle::Ended, "{case}");
            assert_eq!(s.asleep_at, Some(r.b.now().wall), "{case}");
        }
    }
}

/// N: live in `private/lantern`, started by moa and never heard from, with no binding. Its
/// folder has no entry in Codex's config.
fn not_started(w: &mut World) {
    let mut s = codex_session(w, N, Lifecycle::Live);
    s.activity_why = Some(NOT_STARTED.into());
    w.sessions.push(s);
}

fn waits_on_trust(r: &Rig) {
    let s = r.st.session(id(N)).unwrap();
    assert_eq!(s.lifecycle, Lifecycle::Live);
    assert_eq!(
        (s.activity, s.activity_why.as_deref()),
        (Activity::NeedsPermission, Some(TRUST_NEED))
    );
    assert_eq!(r.st.binding(id(N)).map(|b| b.tracked), Some(true));
}

#[test]
fn a_moa_started_codex_bound_late_gets_the_trust_need() {
    let no_entry = |d: &mut moa_core::state::Deps| d.codex_trust = |_, _| Trust::NoEntry;
    let started = |b: &moa_testkit::brain::TypicalBrain| UtcMs(b.now().wall.0 - 60_000);

    // `adopt` of its tab binds it.
    let mut w = World::new();
    not_started(&mut w);
    let mut r = w.reconciled_with(no_entry);
    let store = r.home().join(".codex-c");
    let agent = codex_agent(Some(&store), None, Some(N.into()), Some(started(&r.b)));
    r.runs(50, agent);
    let fx = r.adopt("%5");
    assert_eq!(adopted_id(&fx), id(N));
    waits_on_trust(&r);

    // A reconcile that binds it by `MOA_SESSION`: one row for it, with the need on it.
    let mut w = World::new();
    not_started(&mut w);
    let store = w.b.home.join(".codex-c");
    let agent = codex_agent(Some(&store), None, Some(N.into()), Some(started(&w.b)));
    AGENTS.with(|a| a.borrow_mut().insert(50, Inspected::Agent(agent)));
    let r = w.reconciled_with(no_entry);
    waits_on_trust(&r);
}

/// Whether session `sid` keeps its binding through a reconnect's reconcile, with %5 running
/// `agent` (a Codex adopted on `--id X`, started a minute before the binding, with `conv`
/// as the first agent's command line).
fn kept_after_reconnect(
    conv: Option<&str>,
    agent: impl Fn(&Rig) -> moa_core::model::PaneAgent,
) -> bool {
    let mut r = World::new().reconciled();
    r.codex_in_5(true, conv);
    let new = adopted_id(&r.adopt_with("%5", None, None, Some(X)));
    r.runs(50, agent(&r));
    let tabs = tagged_tabs(&r, new);
    r.reconnect(&tabs);
    let s = r.st.session(new).unwrap();
    let kept = r.st.binding(new).is_some();
    if kept {
        assert_eq!(s.lifecycle, Lifecycle::Live);
    } else {
        assert_eq!(s.lifecycle, Lifecycle::Ended);
        assert!(s.asleep_at.is_some());
    }
    kept
}

#[test]
fn an_id_adopted_codex_is_proven_by_its_start_time_at_a_reconcile() {
    let store = |r: &Rig| r.home().join(".codex-c");
    let at = |r: &Rig, ms: i64| Some(UtcMs(r.b.now().wall.0 + ms));
    // The same agent: same start time.
    assert!(kept_after_reconnect(None, |r| {
        codex_agent(Some(&store(r)), None, None, at(r, -60_000))
    }));
    // A Codex typed later in the shell: it started after the binding.
    assert!(!kept_after_reconnect(None, |r| {
        codex_agent(Some(&store(r)), None, None, at(r, 60_000))
    }));
}

#[test]
fn a_later_codex_in_the_same_shell_isnt_the_session_at_a_reconcile() {
    let store = |r: &Rig| r.home().join(".codex-c");
    let later = |r: &Rig| Some(UtcMs(r.b.now().wall.0 + 60_000));
    // One naming no conversation, started after the binding, isn't the session's.
    assert!(!kept_after_reconnect(Some(X), |r| {
        codex_agent(Some(&store(r)), None, None, later(r))
    }));
    // One that names X is, whenever it started.
    assert!(kept_after_reconnect(Some(X), |r| {
        codex_agent(Some(&store(r)), Some(X), None, later(r))
    }));
}
