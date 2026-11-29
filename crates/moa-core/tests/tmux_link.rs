//! The tmux link in the core: connect, `tmux.ensure`, refresh and server generations,
//! every input through `handle_checked`. The `moa` session is the front door's: the core
//! never creates it.

use std::path::PathBuf;
use std::time::Duration;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use moa_core::config::{BrainName, Config};
use moa_core::effect::{
    Down, Effect, Input, LogLevel, LogLine, TmuxIn, TmuxToken, check_order, handle_checked,
};
use moa_core::model::SessionId;
use moa_core::op::{ConnId, Done, Op, OpError, ReqId};
use moa_core::state::{CallerInfo, State, TmuxLinkData};
use moa_core::tmux::ids::{ClientName, Generation, PaneId, WindowId};
use moa_core::tmux::link::{Link, ping};
use moa_core::tmux::notify::Notification;
use moa_core::tmux::topology::refresh_cmds;
use moa_core::{Now, UtcMs};
use serde_json::json;

fn now() -> Now {
    let wall = UtcMs(
        "2026-11-15T17:00:00Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_millisecond(),
    );
    Now::at(
        wall,
        Duration::from_secs(1),
        TimeZone::posix("UTC0").unwrap(),
    )
}

fn started() -> State {
    let mut s = State::new(BrainName::default_brain(), Config::default());
    handle_checked(&mut s, Input::Startup(Box::default()), now());
    s
}

fn feed(s: &mut State, t: TmuxIn) -> Vec<Effect> {
    handle_checked(s, Input::Tmux(t), now())
}

fn ensure_as(s: &mut State, req: u64, tmux: Option<&str>) -> Vec<Effect> {
    handle_checked(
        s,
        Input::Client {
            conn: ConnId(7),
            req: ReqId(req),
            caller: CallerInfo::default(),
            op: Op::TmuxEnsure {
                tmux: tmux.map(PathBuf::from),
            },
        },
        now(),
    )
}

fn ensure(s: &mut State) -> Vec<Effect> {
    ensure_as(s, 1, None)
}

fn generation(pid: i64) -> Generation {
    Generation { pid, start: 1000 }
}

fn connected(s: &mut State, conn: u64, g: Generation) -> Vec<Effect> {
    feed(
        s,
        TmuxIn::Connected {
            conn,
            generation: g,
            version: "3.5a".into(),
            ctl: ClientName("client-9".into()),
            socket: "moa".into(),
        },
    )
}

fn lines(l: &[&str]) -> Result<Vec<String>, String> {
    Ok(l.iter().map(|s| s.to_string()).collect())
}

/// The three lists with these sessions, one pane in the first one, and one user client.
fn lists(sessions: &[&str]) -> Vec<Result<Vec<String>, String>> {
    vec![
        lines(sessions),
        lines(&["P %1 @1 $0 1 1 0 0 "]),
        lines(&["C 0 $0 /dev/ttys1"]),
        Ok(Vec::new()),
    ]
}

fn reply_lists(s: &mut State, conn: u64, sessions: &[&str]) -> Vec<Effect> {
    feed(
        s,
        TmuxIn::Replies {
            conn,
            token: TmuxToken::Refresh,
            results: lists(sessions),
        },
    )
}

const WITH_MOA: &[&str] = &["S $0 moa", "S $1 _moa"];
const WITHOUT_MOA: &[&str] = &["S $1 _moa"];

fn ping_effect(conn: u64, n: u64) -> Effect {
    Effect::Tmux {
        conn,
        cmds: vec![ping()],
        token: Some(TmuxToken::Ping(n)),
    }
}

/// tmux's answer to ping `n` on `conn`: its text, or an error.
fn pong(s: &mut State, conn: u64, n: u64, ok: bool) -> Vec<Effect> {
    let result = if ok {
        lines(&["moa:ping"])
    } else {
        Err("the terminal server connection closed".into())
    };
    feed(
        s,
        TmuxIn::Replies {
            conn,
            token: TmuxToken::Ping(n),
            results: vec![result],
        },
    )
}

fn ensure_from(s: &mut State, conn: u64, req: u64) -> Vec<Effect> {
    handle_checked(
        s,
        Input::Client {
            conn: ConnId(conn),
            req: ReqId(req),
            caller: CallerInfo::default(),
            op: Op::TmuxEnsure { tmux: None },
        },
        now(),
    )
}

fn refresh_effect(conn: u64) -> Effect {
    Effect::Tmux {
        conn,
        cmds: refresh_cmds(),
        token: Some(TmuxToken::Refresh),
    }
}

/// The link's own plumbing; the status line's writes are tested in `tmux_status`.
fn tmux_effects(fx: &[Effect]) -> Vec<&Effect> {
    fx.iter()
        .filter(|e| matches!(e, Effect::Tmux { token: Some(_), .. }))
        .collect()
}

fn connects(fx: &[Effect]) -> Vec<&Effect> {
    fx.iter()
        .filter(|e| matches!(e, Effect::TmuxConnect { .. }))
        .collect()
}

fn replies(fx: &[Effect]) -> Vec<(ReqId, Result<Done, OpError>)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Reply { req, result, .. } => Some((*req, result.clone())),
            _ => None,
        })
        .collect()
}

fn running(yes: bool) -> Result<Done, OpError> {
    Ok(Done {
        text: String::new(),
        data: json!({ "running": yes }),
    })
}

fn refused(line: &str) -> Result<Done, OpError> {
    Err(OpError(line.to_string()))
}

fn logs(fx: &[Effect], level: LogLevel) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Log(LogLine { level: l, message }) if *l == level => Some(message.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn startup_asks_to_connect() {
    let mut s = State::new(BrainName::default_brain(), Config::default());
    let fx = handle_checked(&mut s, Input::Startup(Box::default()), now());
    assert_eq!(connects(&fx), vec![&Effect::TmuxConnect { tmux: None }]);
    // It comes after the state is published: Startup has nothing to save here.
    let connect = fx
        .iter()
        .position(|e| matches!(e, Effect::TmuxConnect { .. }))
        .unwrap();
    let publish = fx
        .iter()
        .position(|e| matches!(e, Effect::Publish(_)))
        .unwrap();
    assert!(publish < connect);
    assert_eq!(s.tmux().link, Link::Connecting);
}

#[test]
fn ensure_waits_for_the_link_only() {
    let mut s = started();
    let fx = ensure(&mut s);
    assert!(replies(&fx).is_empty());
    assert!(connects(&fx).is_empty(), "already connecting");
    // Linked is running: the `moa` session isn't waited for.
    let fx = connected(&mut s, 1, generation(10));
    assert_eq!(replies(&fx), vec![(ReqId(1), running(true))]);
    assert_eq!(tmux_effects(&fx), vec![&refresh_effect(1)]);
    let fx = reply_lists(&mut s, 1, WITHOUT_MOA);
    assert!(replies(&fx).is_empty());
    // Linked, it asks the server one ping, and says it runs once the ping comes back.
    let fx = ensure_as(&mut s, 2, None);
    assert!(replies(&fx).is_empty());
    assert_eq!(tmux_effects(&fx), vec![&ping_effect(1, 1)]);
    let fx = pong(&mut s, 1, 1, true);
    assert_eq!(replies(&fx), vec![(ReqId(2), running(true))]);
    assert!(tmux_effects(&fx).is_empty());
}

/// A server killed a moment ago can still look linked: the link hasn't seen its client
/// drop yet. An ensure then waits for the ping, and a ping that fails, or a link that goes
/// before it answers, never says the server runs.
#[test]
fn a_ping_that_fails_never_says_running() {
    let mut s = started();
    connected(&mut s, 1, generation(10));
    ensure(&mut s);
    // The link drops a client whose ping failed; the failure itself says nothing.
    let fx = pong(&mut s, 1, 1, false);
    assert!(replies(&fx).is_empty(), "{fx:?}");
    assert!(tmux_effects(&fx).is_empty(), "{fx:?}");
    let fx = feed(&mut s, TmuxIn::Down(Down::Lost));
    assert!(replies(&fx).is_empty(), "it waits for the link to know");
    let fx = feed(&mut s, TmuxIn::Down(Down::NoServer));
    assert_eq!(replies(&fx), vec![(ReqId(1), running(false))]);

    // The link goes before the ping is answered; the answer, late, is dropped.
    let mut s = started();
    connected(&mut s, 1, generation(10));
    ensure(&mut s);
    feed(&mut s, TmuxIn::Down(Down::Lost));
    let fx = pong(&mut s, 1, 1, true);
    assert!(replies(&fx).is_empty(), "{fx:?}");
    let fx = feed(&mut s, TmuxIn::Down(Down::NoServer));
    assert_eq!(replies(&fx), vec![(ReqId(1), running(false))]);

    // The server was still there: a fresh connection says it runs.
    let mut s = started();
    connected(&mut s, 1, generation(10));
    ensure(&mut s);
    feed(&mut s, TmuxIn::Down(Down::Lost));
    let fx = connected(&mut s, 2, generation(10));
    assert_eq!(replies(&fx), vec![(ReqId(1), running(true))]);
    let fx = pong(&mut s, 1, 1, true);
    assert!(replies(&fx).is_empty(), "{fx:?}");
}

/// The ensures that wait together share one ping. One that comes while a ping is out waits
/// for the next: an answer already on its way may predate it.
#[test]
fn ensures_waiting_together_share_a_ping() {
    let mut s = started();
    connected(&mut s, 1, generation(10));
    let fx = ensure_as(&mut s, 1, None);
    assert_eq!(tmux_effects(&fx), vec![&ping_effect(1, 1)]);
    for req in [2, 3] {
        let fx = ensure_as(&mut s, req, None);
        assert!(replies(&fx).is_empty());
        assert!(tmux_effects(&fx).is_empty(), "one ping out");
    }
    let fx = pong(&mut s, 1, 1, true);
    assert_eq!(replies(&fx), vec![(ReqId(1), running(true))]);
    assert_eq!(tmux_effects(&fx), vec![&ping_effect(1, 2)]);
    let fx = pong(&mut s, 1, 2, true);
    assert_eq!(
        replies(&fx),
        vec![(ReqId(2), running(true)), (ReqId(3), running(true))]
    );
    assert!(tmux_effects(&fx).is_empty());
    // Nobody waits: an extra answer says nothing.
    let fx = pong(&mut s, 1, 2, true);
    assert!(fx.is_empty(), "{fx:?}");
}

/// The link saying again that the same connection is up (a connect asked again by a reload
/// while it was connecting) proves nothing new about the server: the ensures waiting still
/// wait for a ping answered after them.
#[test]
fn a_repeated_connected_waits_for_the_ping() {
    let mut s = started();
    connected(&mut s, 1, generation(10));
    let fx = ensure_as(&mut s, 1, None);
    assert_eq!(tmux_effects(&fx), vec![&ping_effect(1, 1)]);
    ensure_as(&mut s, 2, None);
    let fx = connected(&mut s, 1, generation(10));
    assert!(replies(&fx).is_empty(), "{fx:?}");
    // The ping that is out is shared, not sent again.
    assert!(
        !tmux_effects(&fx).iter().any(|e| matches!(
            e,
            Effect::Tmux {
                token: Some(TmuxToken::Ping(_)),
                ..
            }
        )),
        "{fx:?}"
    );
    let fx = pong(&mut s, 1, 1, true);
    assert_eq!(replies(&fx), vec![(ReqId(1), running(true))]);
    let fx = pong(&mut s, 1, 2, true);
    assert_eq!(replies(&fx), vec![(ReqId(2), running(true))]);
}

/// A connection that closed while its ensure waited for a ping is never answered.
#[test]
fn a_closed_connections_ensure_is_dropped_from_its_ping() {
    let mut s = started();
    connected(&mut s, 1, generation(10));
    ensure_from(&mut s, 7, 1);
    ensure_from(&mut s, 8, 2);
    ensure_from(&mut s, 7, 3);
    let fx = handle_checked(&mut s, Input::ClientGone(ConnId(7)), now());
    assert!(fx.is_empty(), "{fx:?}");
    let fx = pong(&mut s, 1, 1, true);
    assert!(replies(&fx).is_empty(), "{fx:?}");
    assert_eq!(tmux_effects(&fx), vec![&ping_effect(1, 2)]);
    let fx = pong(&mut s, 1, 2, true);
    let to: Vec<(ConnId, ReqId)> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::Reply { conn, req, .. } => Some((*conn, *req)),
            _ => None,
        })
        .collect();
    assert_eq!(to, [(ConnId(8), ReqId(2))]);
}

#[test]
fn ensure_without_a_server_says_not_running() {
    let mut s = started();
    ensure(&mut s);
    let fx = feed(&mut s, TmuxIn::Down(Down::NoServer));
    assert_eq!(replies(&fx), vec![(ReqId(1), running(false))]);
    assert_eq!(s.tmux().link, Link::Down);
    let fx = ensure_as(&mut s, 2, Some("/opt/tools/bin/tmux"));
    assert!(replies(&fx).is_empty());
    assert_eq!(
        connects(&fx),
        vec![&Effect::TmuxConnect {
            tmux: Some("/opt/tools/bin/tmux".into())
        }]
    );
    assert_eq!(s.tmux().link, Link::Connecting);
}

#[test]
fn a_missing_moa_session_is_left_to_the_front_door() {
    let mut s = started();
    connected(&mut s, 1, generation(10));
    let fx = reply_lists(&mut s, 1, WITHOUT_MOA);
    assert!(tmux_effects(&fx).is_empty(), "nothing is created");
    let fx = feed(&mut s, TmuxIn::Notification(Notification::SessionsChanged));
    assert_eq!(tmux_effects(&fx), vec![&refresh_effect(1)]);
    let fx = reply_lists(&mut s, 1, WITHOUT_MOA);
    assert!(tmux_effects(&fx).is_empty(), "nothing is created");
    let fx = ensure(&mut s);
    assert_eq!(
        tmux_effects(&fx),
        vec![&ping_effect(1, 1)],
        "nothing is created"
    );
    let fx = pong(&mut s, 1, 1, true);
    assert_eq!(replies(&fx), vec![(ReqId(1), running(true))]);
    assert!(tmux_effects(&fx).is_empty());
}

#[test]
fn refreshes_coalesce() {
    let mut s = started();
    connected(&mut s, 1, generation(10));
    for w in 1..=3 {
        let fx = feed(
            &mut s,
            TmuxIn::Notification(Notification::WindowAdd {
                window: WindowId(w),
            }),
        );
        assert!(tmux_effects(&fx).is_empty(), "one refresh in flight");
    }
    let fx = reply_lists(&mut s, 1, WITH_MOA);
    // The first listing shows a user's terminal and no cockpit panel: the lazy build asks a
    // listing of its own too (L9).
    let [refresh, lazy] = tmux_effects(&fx)[..] else {
        panic!("{fx:?}")
    };
    assert_eq!(refresh, &refresh_effect(1));
    assert!(matches!(
        lazy,
        Effect::Tmux {
            token: Some(TmuxToken::Query(_)),
            ..
        }
    ));
    let fx = reply_lists(&mut s, 1, WITH_MOA);
    assert!(tmux_effects(&fx).is_empty());
}

#[test]
fn too_old_and_missing_tmux_answer_in_one_line() {
    let mut s = started();
    ensure(&mut s);
    let fx = feed(&mut s, TmuxIn::Down(Down::TooOld("3.3a".into())));
    assert_eq!(
        replies(&fx),
        vec![(
            ReqId(1),
            refused("moa needs tmux 3.4 or newer; this one is 3.3a")
        )]
    );
    let fx = ensure_as(&mut s, 2, Some("/usr/bin/tmux"));
    assert_eq!(connects(&fx).len(), 1);
    let fx = feed(&mut s, TmuxIn::Down(Down::NoTmux));
    assert_eq!(
        replies(&fx),
        vec![(
            ReqId(2),
            refused("moa can't find tmux; install tmux 3.4 or newer")
        )]
    );
    // A tmux that couldn't be started is forgotten.
    let fx = ensure_as(&mut s, 3, None);
    assert_eq!(connects(&fx), vec![&Effect::TmuxConnect { tmux: None }]);
    let fx = feed(&mut s, TmuxIn::Down(Down::GaveUp));
    assert_eq!(
        replies(&fx),
        vec![(
            ReqId(3),
            refused("moa lost its terminal server and couldn't reconnect; see the log")
        )]
    );
}

#[test]
fn cant_link_says_so() {
    let mut s = started();
    let fx = ensure(&mut s);
    assert!(replies(&fx).is_empty(), "the ensure waits");
    let fx = feed(&mut s, TmuxIn::Down(Down::CantLink));
    assert_eq!(
        replies(&fx),
        vec![(
            ReqId(1),
            refused("moa couldn't talk to its terminal; see moa's log")
        )]
    );
    assert_eq!(s.tmux().link, Link::Down);
}

#[test]
fn lost_keeps_the_waiters_and_connects_once() {
    let mut s = started();
    connected(&mut s, 1, generation(10));
    let fx = feed(&mut s, TmuxIn::Down(Down::Lost));
    assert_eq!(s.tmux().link, Link::Connecting);
    assert!(connects(&fx).is_empty(), "the link reconnects itself");
    // While it reconnects, every ensure waits, and none asks to connect.
    for req in [1, 2] {
        let fx = ensure_as(&mut s, req, None);
        assert!(replies(&fx).is_empty());
        assert!(connects(&fx).is_empty());
    }
    let fx = connected(&mut s, 2, generation(10));
    assert_eq!(tmux_effects(&fx), vec![&refresh_effect(2)]);
    assert_eq!(
        replies(&fx),
        vec![(ReqId(1), running(true)), (ReqId(2), running(true))]
    );
}

/// A connection that closed while its ensure waited is never answered; another
/// connection's ensure still is.
#[test]
fn a_closed_connections_ensure_is_forgotten() {
    let mut s = started();
    assert_eq!(s.tmux().link, Link::Connecting);
    ensure(&mut s);
    handle_checked(
        &mut s,
        Input::Client {
            conn: ConnId(8),
            req: ReqId(2),
            caller: CallerInfo::default(),
            op: Op::TmuxEnsure { tmux: None },
        },
        now(),
    );
    let fx = handle_checked(&mut s, Input::ClientGone(ConnId(7)), now());
    assert!(fx.is_empty(), "{fx:?}");
    let fx = connected(&mut s, 1, generation(10));
    let to: Vec<ConnId> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::Reply { conn, .. } => Some(*conn),
            _ => None,
        })
        .collect();
    assert_eq!(to, [ConnId(8)]);
}

#[test]
fn a_new_generation_is_counted_once() {
    let mut s = started();
    let fx = connected(&mut s, 1, generation(10));
    assert!(logs(&fx, LogLevel::Info).is_empty());
    feed(&mut s, TmuxIn::Down(Down::NoServer));
    let fx = connected(&mut s, 2, generation(11));
    assert_eq!(s.tmux().restarts, 1);
    assert_eq!(
        logs(&fx, LogLevel::Info),
        vec!["the terminal server restarted".to_string()]
    );
    feed(&mut s, TmuxIn::Down(Down::Lost));
    let fx = connected(&mut s, 3, generation(11));
    assert_eq!(s.tmux().restarts, 1);
    assert!(logs(&fx, LogLevel::Info).is_empty());
}

#[test]
fn replies_from_an_old_connection_are_dropped() {
    let mut s = started();
    connected(&mut s, 1, generation(10));
    feed(&mut s, TmuxIn::Down(Down::Lost));
    connected(&mut s, 2, generation(10));
    let fx = reply_lists(&mut s, 1, WITH_MOA);
    assert!(fx.is_empty(), "{fx:?}");
    assert_eq!(s.tmux().topology.session_named("moa"), None);
    // While the link is down, nothing is taken either.
    feed(&mut s, TmuxIn::Down(Down::NoServer));
    let fx = reply_lists(&mut s, 2, WITH_MOA);
    assert!(fx.is_empty(), "{fx:?}");
    assert_eq!(s.tmux().topology.session_named("moa"), None);
}

#[test]
fn a_failed_list_keeps_the_topology() {
    let mut s = started();
    connected(&mut s, 1, generation(10));
    reply_lists(&mut s, 1, WITHOUT_MOA);
    // The sessions changed, so it lists again; the panes list fails.
    feed(&mut s, TmuxIn::Notification(Notification::SessionsChanged));
    let mut results = lists(WITHOUT_MOA);
    results[1] = Err("server exited unexpectedly".into());
    let fx = feed(
        &mut s,
        TmuxIn::Replies {
            conn: 1,
            token: TmuxToken::Refresh,
            results,
        },
    );
    assert!(tmux_effects(&fx).is_empty());
    assert_eq!(
        logs(&fx, LogLevel::Warn),
        vec!["listing the terminal server failed".to_string()]
    );
    let t = &s.tmux().topology;
    assert!(t.has_pane(PaneId(1)));
    assert!(t.session_named("_moa").is_some());
}

#[test]
fn a_disabled_link_answers_ensure() {
    let mut s = started();
    ensure(&mut s);
    let fx = feed(&mut s, TmuxIn::Down(Down::Disabled));
    assert_eq!(
        replies(&fx),
        vec![(
            ReqId(1),
            refused("this moa runs without a terminal; stop it and run moa")
        )]
    );
    assert_eq!(s.tmux().link, Link::Down);
}

#[test]
fn a_bad_tmux_path_is_refused() {
    let mut s = started();
    for bad in ["rm", "/bin/sh", "tmux", "/usr/bin/tmux/"] {
        let fx = ensure_as(&mut s, 1, Some(bad));
        assert_eq!(
            replies(&fx),
            vec![(ReqId(1), refused("that isn't a tmux program"))],
            "{bad}"
        );
        assert!(connects(&fx).is_empty());
    }
    let fx = ensure_as(&mut s, 2, Some("/usr/bin/tmux"));
    assert!(replies(&fx).is_empty(), "a waiter");
}

#[test]
fn reload_keeps_the_link_and_restarts_its_bookkeeping() {
    let mut s = started();
    connected(&mut s, 1, generation(10));
    // The refresh is in flight; a reload forgets it and asks again.
    let fx = handle_checked(
        &mut s,
        Input::Reload {
            snapshot: Box::default(),
            refuse_writes: None,
        },
        now(),
    );
    assert_eq!(tmux_effects(&fx), vec![&refresh_effect(1)]);
    assert!(matches!(s.tmux().link, Link::Up { conn: 1, .. }));
    let fx = ensure(&mut s);
    assert_eq!(tmux_effects(&fx), vec![&ping_effect(1, 1)]);
    // A reload while the ping is out pings again: the one out may have been lost with the
    // handling that sent it. Only the new one's answer counts.
    let fx = handle_checked(
        &mut s,
        Input::Reload {
            snapshot: Box::default(),
            refuse_writes: None,
        },
        now(),
    );
    assert_eq!(
        tmux_effects(&fx),
        vec![&refresh_effect(1), &ping_effect(1, 2)]
    );
    let fx = pong(&mut s, 1, 1, true);
    assert!(fx.is_empty(), "{fx:?}");
    let fx = pong(&mut s, 1, 2, true);
    assert_eq!(replies(&fx), vec![(ReqId(1), running(true))]);

    // While connecting, a reload asks to connect again.
    feed(&mut s, TmuxIn::Down(Down::Lost));
    let fx = handle_checked(
        &mut s,
        Input::Reload {
            snapshot: Box::default(),
            refuse_writes: None,
        },
        now(),
    );
    assert_eq!(connects(&fx).len(), 1);
    assert!(tmux_effects(&fx).is_empty());
}

#[test]
fn effect_ordering() {
    let view = Effect::Tmux {
        conn: 1,
        cmds: vec![],
        token: None,
    };
    assert!(check_order(&[view.clone(), Effect::Persist(vec![])]).is_err());
    assert!(!view.runs_at_once());
    assert!(refresh_effect(1).runs_at_once());
    assert!(Effect::TmuxConnect { tmux: None }.runs_at_once());
    assert!(ping_effect(1, 1).runs_at_once() && !ping_effect(1, 1).is_heard());
    // Plumbing isn't heard: a Persist may follow it.
    assert!(check_order(&[refresh_effect(1), Effect::Persist(vec![])]).is_ok());
    // An `open`'s new window starts an agent that reports on its session: it waits for the
    // session's commit, like a view.
    let open = Effect::Tmux {
        conn: 1,
        cmds: vec![],
        token: Some(TmuxToken::Open(SessionId(uuid::Uuid::nil()))),
    };
    assert!(!open.runs_at_once());
    assert!(check_order(&[open, Effect::Persist(vec![])]).is_err());
}

#[test]
fn status_shows_the_link() {
    let mut s = started();
    let st = s.status(&CallerInfo::default(), UtcMs(0));
    assert_eq!(st.tmux, None);
    assert_eq!(st.tmux_restarts, 0);
    connected(&mut s, 1, Generation { pid: 42, start: 7 });
    feed(&mut s, TmuxIn::Down(Down::NoServer));
    connected(&mut s, 2, Generation { pid: 43, start: 9 });
    let st = s.status(&CallerInfo::default(), UtcMs(0));
    assert_eq!(
        st.tmux,
        Some(TmuxLinkData {
            version: "3.5a".into(),
            pid: 43,
            start: 9
        })
    );
    assert_eq!(st.tmux_restarts, 1);
}
