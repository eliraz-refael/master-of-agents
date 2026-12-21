//! A Codex tab through reconcile and `ls`: proven by its process like a Claude's, but as a
//! Codex's own agent, never a Claude's; and a bound tab a full listing no longer shows is
//! gone (slice 2, design §6).

mod common;

use std::path::Path;

use moa_core::UtcMs;
use moa_core::effect::Effect;
use moa_core::model::{Lifecycle, PaneAgent, PaneBinding, Session};
use moa_core::op::Op;
use serde_json::json;

use common::codex::{
    RIG_TOML, add_codex, codex_agent, codex_conversation, inspect_pids, list_line, nothing_runs,
    reads, runs,
};
use common::rig::*;
use common::*;

const GONE: &str = "1 tabs were gone from the listing; their sessions were put to sleep";

/// Sessions A, B and C (Claude, bound to %1 to %3) and Codex session D of `acct-c` with no
/// conversation, bound to %4: connected, and reconciled against their tabs.
fn with_d_bound() -> Rig {
    with_d_bound_as(|_| {})
}

/// [`with_d_bound`], D's session changed by `tweak` first.
fn with_d_bound_as(tweak: impl FnOnce(&mut Session)) -> Rig {
    nothing_runs();
    let mut w = World::under(RIG_TOML);
    tweak(add_codex(&mut w, D, "acct-c"));
    w.snap.pane_bindings.push(binding(D, G1, 4, true));
    let mut r = w.drained(inspect_pids);
    r.connect(G1);
    let mut lines = abc(&r.b);
    lines.push(pane(4, &tag(D), &cwd(&r.b, D)));
    r.listed(&lines, &[]);
    assert!(r.st.tmux().reconciled());
    r
}

/// tmux answers a refresh with these panes (`%n`, its tag).
fn refresh(r: &mut Rig, panes: &[(u32, String)]) -> Vec<Effect> {
    let lines: Vec<String> = panes.iter().map(|(n, t)| list_line(*n, t)).collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    refreshed(&r.b, &mut r.st, &lines, &[])
}

fn abc_panes() -> Vec<(u32, String)> {
    vec![(1, tag(A)), (2, tag(B)), (3, tag(C))]
}

#[test]
fn a_codex_tab_is_kept_through_a_reconnect() {
    let r = with_d_bound();
    assert!(r.bound_to(D).is_some_and(|b| b.tracked));
    assert!(r.is_live(D));
    assert_eq!(
        r.session(D).activity_why.as_deref(),
        Some("not started yet")
    );
    assert_eq!(reads(), 0);
}

#[test]
fn an_unbound_codex_tab_is_bound_by_its_moa_session() {
    nothing_runs();
    let mut w = World::under(RIG_TOML);
    let at = earlier(&w.b);
    let s = add_codex(&mut w, D, "acct-c");
    s.lifecycle = Lifecycle::Ended;
    s.asleep_at = Some(at);
    let mut r = w.drained(inspect_pids);
    r.connect(G1);
    let store = r.b.home.join(".codex-c");
    runs(pid(4), codex_agent(Some(&store), None, Some(tag(D)), None));
    let mut lines = abc(&r.b);
    lines.push(pane(4, "", &cwd(&r.b, D)));
    let fx = r.listed(&lines, &[]);
    assert!(r.is_live(D));
    assert_eq!(
        r.bound_to(D),
        Some(&PaneBinding {
            bound_at: r.b.now().wall,
            ..binding(D, G1, 4, true)
        })
    );
    assert!(after_persist(&fx, &set_tag(4, D)), "{fx:?}");
}

/// Whether tab %4, which runs the agent `agent` builds from the home folder, is bound to
/// session D (a Codex session of `acct-c` when `d_is_codex`, else a Claude one), which is
/// asleep and has no binding. The tab is untagged, or tagged for D and marked adopted.
fn bound_by(agent: impl FnOnce(&Path) -> PaneAgent, d_is_codex: bool, tagged: bool) -> bool {
    nothing_runs();
    let mut w = World::under(RIG_TOML);
    if d_is_codex {
        add_codex(&mut w, D, "acct-c");
    } else {
        w.add(D);
    }
    let s = w.snap.sessions.last_mut().unwrap();
    s.lifecycle = Lifecycle::Ended;
    s.asleep_at = Some(UtcMs(1));
    let mut r = w.drained(inspect_pids);
    r.connect(G1);
    runs(pid(4), agent(&r.b.home));
    let mut lines = abc(&r.b);
    let own = cwd(&r.b, D);
    lines.push(if tagged {
        adopted(4, &tag(D), &own)
    } else {
        pane(4, "", &own)
    });
    r.listed(&lines, &[]);
    r.bound_to(D).is_some()
}

#[test]
fn a_codex_agent_never_proves_a_claude_session() {
    let by_moa = |home: &Path| {
        codex_agent(
            Some(&home.join(".codex-c")),
            None,
            Some(tag(D)),
            Some(UtcMs(1)),
        )
    };
    assert!(!bound_by(by_moa, false, false));
    // Not by the conversation the Claude session has either.
    let by_conv = |_: &Path| codex_agent(None, Some(&conv(D)), None, Some(UtcMs(1)));
    assert!(!bound_by(by_conv, false, false));
    // A tab tagged for it and adopted: the agent isn't the session's.
    assert!(!bound_by(by_moa, false, true));
}

#[test]
fn a_claude_agent_never_proves_a_codex_session() {
    let by_moa = |_: &Path| claude(None, Some(tag(D)));
    assert!(!bound_by(by_moa, true, false));
    assert!(!bound_by(by_moa, true, true));
}

/// Codex session U of `acct-c` in untracked tab %4 (adopted, bound at time 1), with the
/// conversation `conv(U)` on `~/.codex-c` when `with_conversation`, and the tab in `folder`
/// (under `~/work`); whether its binding is kept while `agent` runs there.
fn kept_while(
    agent: impl FnOnce(&Path) -> PaneAgent,
    with_conversation: bool,
    folder: Option<&str>,
) -> bool {
    nothing_runs();
    let mut w = World::under(RIG_TOML);
    add_codex(&mut w, U, "acct-c");
    if with_conversation {
        let c = codex_conversation(U, &w.b.home.join(".codex-c"), earlier(&w.b));
        w.snap.conversations.push(c);
    }
    w.snap.pane_bindings.push(binding(U, G1, 4, false));
    let mut r = w.drained(inspect_pids);
    r.connect(G1);
    runs(pid(4), agent(&r.b.home));
    let mut lines = abc(&r.b);
    let own = cwd(&r.b, U);
    let there = folder.map_or(own, |f| r.b.home.join(f).display().to_string());
    lines.push(adopted(4, &tag(U), &there));
    r.listed(&lines, &[]);
    r.bound_to(U).is_some()
}

#[test]
fn an_adopted_codex_is_proven_by_its_conversation_then_its_start_time() {
    let early = Some(UtcMs(1));
    let late = Some(UtcMs(i64::MAX / 2));
    let on_c = |home: &Path| home.join(".codex-c");
    // Its conversation proves it, whenever it started.
    assert!(kept_while(
        |h| codex_agent(Some(&on_c(h)), Some(&conv(U)), None, late),
        true,
        None
    ));
    // One naming none of the session's conversations is not its.
    assert!(!kept_while(
        |h| codex_agent(Some(&on_c(h)), Some(&conv(X)), None, early),
        true,
        None
    ));
    // Naming none: started by the binding's time, on the session's store, in its folder.
    assert!(kept_while(
        |h| codex_agent(Some(&on_c(h)), None, None, early),
        true,
        None
    ));
    assert!(!kept_while(
        |h| codex_agent(Some(&on_c(h)), None, None, late),
        true,
        None
    ));
    assert!(!kept_while(
        |h| codex_agent(Some(&h.join(".codex-d")), None, None, early),
        true,
        None
    ));
    assert!(!kept_while(
        |h| codex_agent(Some(&on_c(h)), None, None, early),
        true,
        Some("work/elsewhere")
    ));
    // A Claude in that tab lets it go, even one that names its conversation.
    assert!(!kept_while(|_| claude(Some(conv(U)), None), true, None));
    // Its MOA_SESSION is proof enough.
    assert!(kept_while(
        |h| codex_agent(Some(&on_c(h)), None, Some(tag(U)), late),
        true,
        None
    ));
}

#[test]
fn an_adopted_codex_with_no_conversation_is_proven_on_its_accounts_store() {
    let early = Some(UtcMs(1));
    assert!(kept_while(
        |h| codex_agent(Some(&h.join(".codex-c")), None, None, early),
        false,
        None
    ));
    // No CODEX_HOME is `~/.codex`, which is acct-h's, not acct-c's.
    assert!(!kept_while(
        |_| codex_agent(None, None, None, early),
        false,
        None
    ));
}

#[test]
fn ls_lists_a_codex_nobody_tracks() {
    let mut r = with_d_bound();
    let home = r.b.home.clone();
    runs(
        pid(5),
        codex_agent(Some(&home.join(".codex-c")), None, None, Some(UtcMs(1))),
    );
    runs(pid(6), codex_agent(None, None, None, Some(UtcMs(1))));
    let x = home.join("work/x").display().to_string();
    let mut lines = abc(&r.b);
    lines.push(pane(4, &tag(D), &cwd(&r.b, D)));
    lines.push(pane(5, "", &x));
    lines.push(pane(6, "", &x));
    let fx = send(&r.b, &mut r.st, 1, Op::SessionLs { all: false });
    assert!(replies(&fx).is_empty(), "{fx:?}");
    let panes: Vec<&str> = lines.iter().map(String::as_str).collect();
    let fx = listed(&mut r.st, &r.b, &panes, &[]);
    let done = replies(&fx).remove(0).1.unwrap();
    let rows: Vec<_> = done
        .data
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row.get("untracked").is_some())
        .cloned()
        .collect();
    assert_eq!(
        rows,
        [
            json!({ "untracked": "%5", "account": "acct-c", "cwd": x }),
            json!({ "untracked": "%6", "account": "acct-h", "cwd": x }),
        ]
    );
}

#[test]
fn a_bound_tab_gone_from_the_listing_goes_to_sleep() {
    let mut r = with_d_bound();
    let fx = refresh(&mut r, &abc_panes());
    assert!(r.is_asleep(D));
    assert!(r.bound_to(D).is_none());
    for n in [A, B, C] {
        assert!(r.is_live(n) && r.bound_to(n).is_some());
    }
    assert!(has_log(&fx, GONE), "{:?}", logs(&fx));
    // A listing that still shows every tab changes nothing.
    let mut r = with_d_bound();
    let mut all = abc_panes();
    all.push((4, tag(D)));
    let fx = refresh(&mut r, &all);
    assert!(r.is_live(D) && r.bound_to(D).is_some());
    assert!(!has_log(&fx, GONE));
}

#[test]
fn a_listing_that_cant_be_trusted_sleeps_nobody() {
    let unchanged = |r: &Rig, fx: &[Effect]| {
        for n in [A, B, C, D] {
            assert!(r.is_live(n) && r.bound_to(n).is_some(), "session {n}");
        }
        assert!(!logs(fx).iter().any(|l| l.contains("were gone")), "{fx:?}");
    };
    // (a) The list of panes failed.
    let mut r = with_d_bound();
    let mut results = lists(&[], &[]);
    results[1] = Err("no server".into());
    let fx = refresh_answered(&mut r.st, r.b.now(), results);
    unchanged(&r, &fx);
    // (b) The link just connected and its tabs aren't reconciled yet: the topology is a new
    // one, and knows no pane the bindings hold.
    nothing_runs();
    let mut w = World::under(RIG_TOML);
    add_codex(&mut w, D, "acct-c");
    w.snap.pane_bindings.push(binding(D, G1, 4, true));
    let mut r = w.drained(inspect_pids);
    r.connect(G1);
    let fx = refresh(&mut r, &abc_panes());
    unchanged(&r, &fx);
    // (c) The bindings are of another server: the same connection, said again with a new
    // server's generation, doesn't make them this one's.
    let mut r = with_d_bound();
    r.connect_on(1, G2);
    let fx = refresh(&mut r, &abc_panes());
    unchanged(&r, &fx);
}

#[test]
fn two_bound_tabs_gone_in_one_listing_go_to_sleep_in_one_commit() {
    let mut r = with_d_bound();
    let fx = refresh(&mut r, &[(1, tag(A)), (2, tag(B))]);
    for n in [C, D] {
        assert!(r.is_asleep(n) && r.bound_to(n).is_none(), "session {n}");
    }
    assert!(r.is_live(A) && r.is_live(B));
    assert!(has_log(
        &fx,
        "2 tabs were gone from the listing; their sessions were put to sleep"
    ));
    let commits = fx
        .iter()
        .filter(|e| matches!(e, Effect::Persist(_)))
        .count();
    assert_eq!(commits, 1, "{fx:?}");
}

#[test]
fn a_session_a_clean_quit_already_ended_only_loses_its_binding() {
    let mut r = with_d_bound_as(|s| s.lifecycle = Lifecycle::Ended);
    assert!(r.bound_to(D).is_some());
    let fx = refresh(&mut r, &abc_panes());
    assert!(r.bound_to(D).is_none());
    let s = r.session(D);
    assert!(s.lifecycle == Lifecycle::Ended && s.asleep_at.is_none());
    assert!(!logs(&fx).iter().any(|l| l.contains("were gone")), "{fx:?}");
}
