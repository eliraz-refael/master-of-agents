//! The cockpit queue (L17) through `handle`: layout switching, `goto`, Repair and the lazy
//! cockpit (L6, L9, L12, L13, L18), and the agent spot's swap (L11). Every operation takes a
//! listing of its own, sends one chain, and the next starts only once that chain is answered.

mod common;

use std::path::PathBuf;
use std::time::Duration;

use jiff::tz::TimeZone;
use moa_core::change::Change;
use moa_core::cockpit::{Place, Role, Scene};
use moa_core::config::{BrainName, Config};
use moa_core::effect::{
    Down, Effect, Input, LogLevel, Publish, TimerKey, TmuxIn, TmuxToken, handle_checked,
};
use moa_core::layout::{CURRENT_KEY, Leaf};
use moa_core::model::{Activity, AgentKind, Lifecycle, Location, PaneBinding, Session, SessionId};
use moa_core::op::{ConnId, Done, Op, OpError, ReqId};
use moa_core::panel::View;
use moa_core::publish::{CoreEvent, Topic};
use moa_core::state::{CallerInfo, Deps, PanelLaunch, Snapshot, State};
use moa_core::tmux::cmd::Cmd;
use moa_core::tmux::ids::{ClientName, Generation, PaneId, WindowId};
use moa_core::tmux::notify::Notification;
use moa_core::tmux::topology::refresh_cmds;
use moa_core::{Now, UtcMs};

use common::{queries, term_line, the_listing};

const TTY: &str = "/dev/ttys1";
const LOST: &str = "moa lost its terminal; try again";
const NO_TERMINAL: &str = "moa isn't open in a terminal yet; run moa first";

fn now() -> Now {
    Now::at(
        UtcMs(1_000_000),
        Duration::from_secs(1),
        TimeZone::posix("UTC0").unwrap(),
    )
}

fn feed(st: &mut State, t: TmuxIn) -> Vec<Effect> {
    handle_checked(st, Input::Tmux(t), now())
}

fn connected() -> TmuxIn {
    TmuxIn::Connected {
        conn: 1,
        generation: Generation {
            pid: 10,
            start: 1000,
        },
        version: "3.5a".into(),
        ctl: ClientName("client-9".into()),
        socket: "moa".into(),
    }
}

/// A started core whose panels are `/x/moa` at home `/h`, its link up. The link's own first
/// listing shows no session `moa`, so it builds nothing by itself.
fn up() -> State {
    let deps = Deps {
        home: PathBuf::from("/h"),
        panel: PanelLaunch {
            exe: PathBuf::from("/x/moa"),
            env: Vec::new(),
        },
        ..Deps::default()
    };
    let mut st = State::new(BrainName::default_brain(), Config::default()).with_deps(deps);
    handle_checked(&mut st, Input::Startup(Box::default()), now());
    feed(&mut st, connected());
    feed(&mut st, refresh(lists(&[], false)));
    st
}

/// One `list-panes` line: `%N` in window `@W` of session `$S`, `in_cockpit`, tagged with
/// `view` (empty: none), dead or not.
fn pane(id: u32, window: u32, session: u32, in_cockpit: bool, view: &str, dead: bool) -> String {
    format!(
        "P %{id} @{window} ${session} 1 1 0 {} {} {} {view}",
        u8::from(in_cockpit),
        "",
        u8::from(dead)
    )
}

/// A panel in the cockpit (`@1` in `moa`).
fn shown(id: u32, view: &str) -> String {
    pane(id, 1, 0, true, view, false)
}

/// A panel parked in `_moa`, in a window of its own (`@id`).
fn parked(id: u32, view: &str) -> String {
    pane(id, 100 + id, 1, false, view, false)
}

/// The listing's four answers: sessions `moa` (`$0`) and `_moa` (`$1`), `panes`, moa's control
/// client, plus a user's terminal on `moa` when `user`, and no terminals.
fn lists(panes: &[String], user: bool) -> Vec<Result<Vec<String>, String>> {
    let sessions = if panes.iter().any(|p| p.contains(" $0 ")) {
        vec!["S $0 moa".to_string(), "S $1 _moa".to_string()]
    } else {
        vec!["S $1 _moa".to_string()]
    };
    let mut clients = vec!["C 1 $1 client-9".to_string()];
    if user {
        clients.push(format!("C 0 $0 {TTY}"));
    }
    vec![
        Ok(sessions),
        Ok(panes.to_vec()),
        Ok(clients),
        Ok(Vec::new()),
    ]
}

fn refresh(results: Vec<Result<Vec<String>, String>>) -> TmuxIn {
    TmuxIn::Replies {
        conn: 1,
        token: TmuxToken::Refresh,
        results,
    }
}

fn answer(n: u64, results: Vec<Result<Vec<String>, String>>) -> TmuxIn {
    TmuxIn::Replies {
        conn: 1,
        token: TmuxToken::Query(n),
        results,
    }
}

/// The shell in the cockpit (`%1`); tree, console, plan and an empty slot parked (`%2`–`%5`).
fn shell_and_parked() -> Vec<String> {
    vec![
        shown(1, ""),
        parked(2, "tree"),
        parked(3, "console"),
        parked(4, "plan"),
        parked(5, "empty-slot"),
    ]
}

/// `cockpit` built: tree `%2`, console `%3`, plan `%4`; the empty slot `%5` parked, and the
/// old shell `%1` in a tab of its own.
fn cockpit_built() -> Vec<String> {
    vec![
        pane(1, 6, 0, false, "", false),
        shown(2, "tree"),
        shown(3, "console"),
        shown(4, "plan"),
        parked(5, "empty-slot"),
    ]
}

/// `focus` built: tree `%2`, plan `%4`, the empty slot `%5`, console `%3`.
fn focus_built() -> Vec<String> {
    vec![
        pane(1, 6, 0, false, "", false),
        shown(2, "tree"),
        shown(4, "plan"),
        shown(5, "empty-slot"),
        shown(3, "console"),
    ]
}

/// Each command of a chain (or of a plain command), as one line of its words.
fn lines(cmd: &Cmd) -> Vec<String> {
    cmd.parts()
        .iter()
        .map(|c| format!("{} {}", c.name(), c.argv().join(" ")))
        .collect()
}

/// The one chain asked in `fx`: its query number and its lines.
fn the_chain(fx: &[Effect]) -> (u64, Vec<String>) {
    match &queries(fx)[..] {
        [(n, cmds)] if cmds.len() == 1 && cmds[0] != refresh_cmds()[0] => {
            assert_eq!(cmds[0].check(), Ok(()));
            (*n, lines(&cmds[0]))
        }
        other => panic!("not one chain: {other:?}"),
    }
}

/// The notices in `fx`, as their texts.
fn notices(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Tmux {
                cmds, token: None, ..
            } => Some(cmds),
            _ => None,
        })
        .flatten()
        .filter(|c| c.name() == "display-message")
        .map(|c| {
            assert_eq!(c.argv()[..2], ["-c", TTY]);
            c.argv().last().unwrap().clone()
        })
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

fn reply_text(fx: &[Effect]) -> Result<String, String> {
    match &replies(fx)[..] {
        [(_, Ok(done))] => Ok(done.text.clone()),
        [(_, Err(OpError(e)))] => Err(e.clone()),
        other => panic!("not one reply: {other:?}"),
    }
}

fn logs(fx: &[Effect]) -> Vec<(LogLevel, String)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Log(l) => Some((l.level, l.message.clone())),
            _ => None,
        })
        .collect()
}

fn send(st: &mut State, req: u64, op: Op) -> Vec<Effect> {
    handle_checked(
        st,
        Input::Client {
            conn: ConnId(1),
            req: ReqId(req),
            caller: CallerInfo::default(),
            op,
        },
        now(),
    )
}

fn apply(st: &mut State, req: u64, name: &str) -> Vec<Effect> {
    send(
        st,
        req,
        Op::LayoutApply {
            name: Some(name.into()),
        },
    )
}

fn message(st: &mut State, text: &str) -> Vec<Effect> {
    feed(st, TmuxIn::Notification(Notification::Message(text.into())))
}

fn key(st: &mut State, word: &str) -> Vec<Effect> {
    message(st, &format!("moa:key {word} %3 $0 {TTY}"))
}

fn panel_starts(st: &State) -> u32 {
    st.status(&CallerInfo::default(), UtcMs(1_000_000))
        .panel_starts
}

/// The selects of `pane` (L6 step 7).
fn selects(pane: &str) -> [String; 2] {
    [
        format!("select-window -t {pane}"),
        format!("select-pane -t {pane}"),
    ]
}

fn selected(chain: &[String]) -> bool {
    chain.iter().any(|l| l.starts_with("select-"))
}

#[test]
fn layout_apply_lists_then_builds_then_remembers() {
    let mut st = up();
    let fx = apply(&mut st, 1, "focus");
    let n = the_listing(&fx);
    assert!(replies(&fx).is_empty());

    // The panels are parked: one chain, and nothing started.
    let fx = feed(&mut st, answer(n, lists(&shell_and_parked(), true)));
    let (n, chain) = the_chain(&fx);
    assert!(
        !chain.iter().any(|l| l.starts_with("new-window")),
        "{chain:?}"
    );
    assert_eq!(chain[0], "swap-pane -d -s %2 -t %1");
    assert_eq!(chain[chain.len() - 2..], selects("%3"), "the console's");
    assert_eq!(
        st.meta(CURRENT_KEY),
        None,
        "nothing saved before the chain's answer"
    );

    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    let saved: Vec<_> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::Persist(c) => Some(c),
            _ => None,
        })
        .flatten()
        .filter_map(|c| match c {
            moa_core::change::Change::Meta { key, value } => Some((key.clone(), value.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        saved,
        [(CURRENT_KEY.to_string(), Some("focus".to_string()))]
    );
    assert_eq!(st.meta(CURRENT_KEY), Some("focus"));
    let models: Vec<_> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::Publish(Publish::Model(m)) => Some(m.clone()),
            _ => None,
        })
        .collect();
    // `layouts`; `panels` only when a panel's view changed (none here, see
    // `panels_publish_only_when_a_view_changed`).
    assert_eq!(models.len(), 1, "{fx:?}");
    assert_eq!(
        models[0].topics[&Topic::Layouts]["focus"]["current"],
        serde_json::json!(true)
    );
    assert!(fx.contains(&Effect::Publish(Publish::Event(CoreEvent::Ui {
        text: "layout → focus".into()
    }))));
    assert_eq!(reply_text(&fx), Ok("layout focus applied".into()));
    assert!(queries(&fx).is_empty(), "nothing waits");
    assert_eq!(st.tmux().queries().count(), 0);
}

#[test]
fn two_layout_keys_run_one_after_the_other() {
    let mut st = up();
    let first = the_listing(&key(&mut st, "layout-2"));
    // The second waits: nothing asked, one operation in flight.
    let fx = key(&mut st, "layout-4");
    assert!(queries(&fx).is_empty() && notices(&fx).is_empty(), "{fx:?}");
    assert_eq!(st.tmux().queries().collect::<Vec<_>>(), [first]);

    let (chain, _) = the_chain(&feed(
        &mut st,
        answer(first, lists(&shell_and_parked(), true)),
    ));
    // A third key while one runs and one waits takes the waiting one's place.
    let fx = key(&mut st, "layout-1");
    assert!(queries(&fx).is_empty());
    assert_eq!(notices(&fx), ["moa: replaced by a later layout request"]);

    // Only the chain's answer starts the next, which lists again.
    let fx = feed(&mut st, answer(chain, vec![Ok(Vec::new())]));
    assert_eq!(notices(&fx), ["moa: layout focus applied"]);
    let next = the_listing(&fx);

    // Planned from that listing: `focus` is built, so the empty slot goes home.
    let fx = feed(&mut st, answer(next, lists(&focus_built(), true)));
    let (chain, lines) = the_chain(&fx);
    assert!(
        lines.contains(&"break-pane -d -s %5 -t =_moa:".to_string()),
        "{lines:?}"
    );
    assert_eq!(lines[lines.len() - 2..], selects("%3"));

    // A waiting Repair is never replaced: a build after it waits behind it, and the next
    // build replaces only that one.
    for k in ["repair", "layout-3"] {
        let fx = key(&mut st, k);
        assert!(
            queries(&fx).is_empty() && notices(&fx).is_empty(),
            "{k}: {fx:?}"
        );
    }
    let fx = key(&mut st, "layout-4");
    assert_eq!(notices(&fx), ["moa: replaced by a later layout request"]);
    let fx = feed(&mut st, answer(chain, vec![Ok(Vec::new())]));
    assert_eq!(notices(&fx), ["moa: layout cockpit applied"]);
    // Repair's turn: nothing dead, so it applies the current layout, selecting nothing.
    let repair = the_listing(&fx);
    let fx = feed(&mut st, answer(repair, lists(&cockpit_built(), true)));
    let (chain, lines) = the_chain(&fx);
    assert!(!selected(&lines), "{lines:?}");
    let fx = feed(&mut st, answer(chain, vec![Ok(Vec::new())]));
    assert_eq!(notices(&fx), ["moa: layout cockpit applied"]);
    // Then the last build, `triage`.
    let triage = the_listing(&fx);
    let (_, lines) = the_chain(&feed(
        &mut st,
        answer(triage, lists(&cockpit_built(), true)),
    ));
    assert!(
        lines.contains(&"set-option -p -t %2 @moa_view status".to_string()),
        "{lines:?}"
    );
}

#[test]
fn a_failed_build_says_so_and_the_next_apply_mends_it() {
    let mut st = up();
    let n = the_listing(&apply(&mut st, 1, "focus"));
    let (n, _) = the_chain(&feed(&mut st, answer(n, lists(&shell_and_parked(), true))));
    let fx = feed(&mut st, answer(n, vec![Err("can't find pane: %4".into())]));
    // A plain reason for the user; tmux's own words in the log.
    assert_eq!(
        reply_text(&fx),
        Err(
            "layout focus couldn't be applied: something moa was moving closed meanwhile; \
             Ctrl-a r tries again"
                .into()
        )
    );
    assert_eq!(
        logs(&fx),
        [(
            LogLevel::Warn,
            "tmux refused a cockpit change: can't find pane: %4".to_string()
        )]
    );
    assert!(!fx.iter().any(|e| matches!(e, Effect::Persist(_))));
    assert_eq!(st.meta(CURRENT_KEY), None);
    assert_eq!(st.tmux().queries().count(), 0, "nothing in flight");

    let n = the_listing(&apply(&mut st, 2, "focus"));
    let (n, _) = the_chain(&feed(&mut st, answer(n, lists(&shell_and_parked(), true))));
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(reply_text(&fx), Ok("layout focus applied".into()));
    assert_eq!(st.meta(CURRENT_KEY), Some("focus"));
}

#[test]
fn a_layout_too_big_for_the_window_is_said_plainly() {
    let mut st = up();
    let n = the_listing(&apply(&mut st, 1, "focus"));
    let (n, _) = the_chain(&feed(&mut st, answer(n, lists(&shell_and_parked(), true))));
    let fx = feed(
        &mut st,
        answer(
            n,
            vec![Err("size or position no space for a new pane".into())],
        ),
    );
    assert_eq!(
        reply_text(&fx),
        Err("the focus layout doesn't fit this window; make the terminal bigger".into())
    );
}

#[test]
fn the_layout_keys_apply_the_presets() {
    for (k, name) in [
        ("layout-1", "cockpit"),
        ("layout-2", "focus"),
        ("layout-3", "classic"),
        ("layout-4", "triage"),
    ] {
        let mut st = up();
        let fx = message(&mut st, &format!("moa:key {k} %3 $1 {TTY}"));
        let n = the_listing(&fx);
        let (n, _) = the_chain(&feed(&mut st, answer(n, lists(&shell_and_parked(), true))));
        let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
        assert_eq!(notices(&fx), [format!("moa: layout {name} applied")], "{k}");
        assert_eq!(st.meta(CURRENT_KEY), Some(name));
    }
}

#[test]
fn goto_selects_or_reapplies() {
    let goto = |st: &mut State, leaf: Leaf| send(st, 1, Op::Goto { panel: leaf });
    let tree = Leaf::Panel(View::Tree);

    // In the cockpit: only the select.
    let mut st = up();
    let n = the_listing(&goto(&mut st, tree));
    let (n, lines) = the_chain(&feed(&mut st, answer(n, lists(&cockpit_built(), true))));
    assert_eq!(lines, selects("%2"));
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(reply_text(&fx), Ok("tree".into()));
    assert_eq!(st.meta(CURRENT_KEY), None, "goto doesn't change the layout");

    // Missing: the current layout is built, then the tree is selected.
    let mut missing = cockpit_built();
    missing[1] = parked(2, "tree");
    let mut st = up();
    let n = the_listing(&goto(&mut st, tree));
    let (n, lines) = the_chain(&feed(&mut st, answer(n, lists(&missing, true))));
    assert!(
        lines.iter().any(|l| l.starts_with("join-pane")),
        "{lines:?}"
    );
    assert_eq!(lines[lines.len() - 2..], selects("%2"));
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(reply_text(&fx), Ok("tree".into()));

    // A panel the layout doesn't have.
    let mut st = up();
    let n = the_listing(&goto(&mut st, Leaf::Panel(View::Status)));
    let fx = feed(&mut st, answer(n, lists(&cockpit_built(), true)));
    assert!(queries(&fx).is_empty());
    assert_eq!(
        reply_text(&fx),
        Err("the cockpit layout has no status panel (moa layout list)".into())
    );

    // `agent` finds the empty slot.
    let mut st = up();
    let n = the_listing(&goto(&mut st, Leaf::Agent));
    let (_, lines) = the_chain(&feed(&mut st, answer(n, lists(&focus_built(), true))));
    assert_eq!(lines, selects("%5"));
}

#[test]
fn repair_respawns_dead_panels_then_applies_from_a_new_listing() {
    let mut st = up();
    let before = panel_starts(&st);
    let mut dead = cockpit_built();
    dead[3] = pane(7, 1, 0, true, "plan", true);
    // An agent's tag on a dead pane in a tab of its own: no panel, so never restarted here.
    dead.push(pane(8, 7, 0, false, "agent", true));
    let n = the_listing(&key(&mut st, "repair"));
    let fx = feed(&mut st, answer(n, lists(&dead, true)));
    let [(n, cmds)] = &queries(&fx)[..] else {
        panic!("{fx:?}")
    };
    for c in cmds {
        assert_eq!(c.check(), Ok(()), "{}", c.line());
    }
    let respawns: Vec<_> = cmds.iter().flat_map(lines).collect();
    assert_eq!(
        respawns,
        [
            "respawn-pane -k -t %7 -c /h -e MOA_BRAIN=default -e MOA_NO_AUTOSTART=1 /x/moa panel plan --brain default"
        ]
    );
    let fx = feed(&mut st, answer(*n, vec![Ok(Vec::new())]));
    assert_eq!(panel_starts(&st), before + 1);
    // A listing taken after the respawn, in which %7 runs: the build, starting nothing.
    let n = the_listing(&fx);
    let mut alive = dead.clone();
    alive[3] = shown(7, "plan");
    let fx = feed(&mut st, answer(n, lists(&alive, true)));
    let (n, lines) = the_chain(&fx);
    assert!(
        !lines.iter().any(|l| l.starts_with("new-window")),
        "{lines:?}"
    );
    assert!(!selected(&lines), "{lines:?}");
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(notices(&fx), ["moa: repaired: 1 panel restarted"]);
    assert_eq!(panel_starts(&st), before + 1);
}

#[test]
fn a_dead_panel_is_logged_once() {
    let mut st = up();
    let mut dead = cockpit_built();
    dead[3] = pane(7, 1, 0, true, "plan", true);
    // The link knows the panel: no user is attached, so nothing is built.
    feed(&mut st, TmuxIn::Notification(Notification::SessionsChanged));
    feed(&mut st, refresh(lists(&dead, false)));
    let mut said = Vec::new();
    for _ in 0..2 {
        said.extend(logs(&message(&mut st, "moa:hook pane-died %7")));
    }
    assert_eq!(
        said,
        [(LogLevel::Info, "panel plan in %7 stopped".to_string())]
    );
}

/// The listing after a client attached: a user's terminal, and only a shell in the cockpit.
#[test]
fn the_first_attach_builds_the_cockpit() {
    let mut st = up();
    let n = the_listing(&message(
        &mut st,
        &format!("moa:hook client-attached {TTY}"),
    ));
    let fx = feed(&mut st, answer(n, lists(&[shown(1, "")], true)));
    let [(n, spawns)] = &queries(&fx)[..] else {
        panic!("{fx:?}")
    };
    let views: Vec<_> = spawns
        .iter()
        .map(|c| {
            let at = c.argv().iter().position(|a| a == "-n").unwrap();
            c.argv()[at + 1].clone()
        })
        .collect();
    assert_eq!(views, ["tree", "console", "plan"]);
    let fx = feed(
        &mut st,
        answer(
            *n,
            vec![
                Ok(vec!["%2".into()]),
                Ok(vec!["%3".into()]),
                Ok(vec!["%4".into()]),
            ],
        ),
    );
    assert_eq!(panel_starts(&st), 3);
    let n = the_listing(&fx);
    let now = vec![
        shown(1, ""),
        parked(2, "tree"),
        parked(3, "console"),
        parked(4, "plan"),
    ];
    let (n, lines) = the_chain(&feed(&mut st, answer(n, lists(&now, true))));
    assert!(!selected(&lines), "nothing is selected: {lines:?}");
    assert!(lines.contains(&"break-pane -d -s %1 -t =moa: -n ⌨ shell".to_string()));
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert!(notices(&fx).is_empty() && replies(&fx).is_empty() && queries(&fx).is_empty());
    assert_eq!(st.meta(CURRENT_KEY), None);
}

#[test]
fn two_attaches_build_the_cockpit_once() {
    let mut st = up();
    let attach = format!("moa:hook client-attached {TTY}");
    let n = the_listing(&message(&mut st, &attach));
    assert!(
        queries(&message(&mut st, &attach)).is_empty(),
        "one at a time"
    );
    let (n, _) = the_chain(&feed(&mut st, answer(n, lists(&shell_and_parked(), true))));
    let next = the_listing(&feed(&mut st, answer(n, vec![Ok(Vec::new())])));
    // The second finds the cockpit built and does nothing.
    let fx = feed(&mut st, answer(next, lists(&cockpit_built(), true)));
    assert!(queries(&fx).is_empty(), "{fx:?}");
    assert_eq!(st.tmux().queries().count(), 0);
}

#[test]
fn a_control_client_attaching_builds_nothing() {
    let mut st = up();
    let n = the_listing(&message(&mut st, "moa:hook client-attached client-9"));
    let fx = feed(&mut st, answer(n, lists(&shell_and_parked(), false)));
    assert!(queries(&fx).is_empty() && logs(&fx).is_empty(), "{fx:?}");
}

#[test]
fn an_attach_before_moa_knows_session_moa_still_builds() {
    let mut st = up();
    assert_eq!(st.tmux().topology.session_named("moa"), None);
    let n = the_listing(&message(
        &mut st,
        &format!("moa:hook client-attached {TTY}"),
    ));
    let (_, lines) = the_chain(&feed(&mut st, answer(n, lists(&shell_and_parked(), true))));
    assert!(
        lines.iter().any(|l| l.starts_with("join-pane")),
        "{lines:?}"
    );
}

#[test]
fn a_missing_cockpit_window_is_made_again() {
    let mut st = up();
    let n = the_listing(&apply(&mut st, 1, "cockpit"));
    // Session `moa` holds only the shell's tab, not named `moa`.
    let mut panes = shell_and_parked();
    panes[0] = pane(1, 6, 0, false, "", false);
    let (_, lines) = the_chain(&feed(&mut st, answer(n, lists(&panes, true))));
    assert_eq!(
        lines[..3],
        [
            "break-pane -d -s %2 -t =moa: -n moa",
            "resize-window -A -t %2",
            "set-option -w -u -t %2 window-size",
        ]
    );

    // With no session `moa` at all, nothing is done.
    let mut st = up();
    let n = the_listing(&apply(&mut st, 1, "cockpit"));
    let fx = feed(&mut st, answer(n, lists(&[parked(2, "tree")], true)));
    assert!(queries(&fx).is_empty());
    assert_eq!(reply_text(&fx), Err(NO_TERMINAL.into()));
}

#[test]
fn link_up_with_a_user_attached_builds_it() {
    let mut st = State::new(BrainName::default_brain(), Config::default());
    handle_checked(&mut st, Input::Startup(Box::default()), now());
    feed(&mut st, connected());
    let fx = feed(&mut st, refresh(lists(&[shown(1, "")], true)));
    let n = the_listing(&fx);
    let fx = feed(&mut st, answer(n, lists(&shell_and_parked(), true)));
    let (_, lines) = the_chain(&fx);
    assert!(!selected(&lines));

    // With the cockpit built, a new link builds nothing.
    let mut st = up();
    feed(&mut st, TmuxIn::Down(Down::Lost));
    feed(&mut st, connected());
    let fx = feed(&mut st, refresh(lists(&cockpit_built(), true)));
    assert!(queries(&fx).is_empty(), "{fx:?}");
}

#[test]
fn a_lost_link_drops_all_but_the_vacates() {
    let mut st = up();
    let n = the_listing(&apply(&mut st, 1, "focus"));
    assert!(queries(&apply(&mut st, 2, "triage")).is_empty());
    key(&mut st, "repair");
    let fx = feed(&mut st, TmuxIn::Down(Down::Lost));
    let mut got = replies(&fx);
    got.sort_by_key(|(r, _)| r.0);
    assert_eq!(
        got,
        [
            (ReqId(1), Err(OpError(LOST.into()))),
            (ReqId(2), Err(OpError(LOST.into()))),
        ]
    );
    assert!(
        notices(&fx).is_empty(),
        "a key's request is dropped with nothing said"
    );
    assert_eq!(
        logs(&fx),
        [(
            LogLevel::Info,
            "a cockpit change was dropped: moa lost its terminal".to_string()
        )]
    );
    // Its listing's late answer, on a connection gone, starts nothing.
    feed(&mut st, connected());
    let fx = feed(&mut st, answer(n, lists(&shell_and_parked(), true)));
    assert!(queries(&fx).is_empty(), "{fx:?}");
}

/// R2: a spawn the link lost under it: the operation is dropped, with one line said.
#[test]
fn a_spawn_whose_answer_never_comes_starts_nothing_else() {
    let mut st = up();
    let n = the_listing(&message(
        &mut st,
        &format!("moa:hook client-attached {TTY}"),
    ));
    let fx = feed(&mut st, answer(n, lists(&[shown(1, "")], true)));
    assert_eq!(queries(&fx).len(), 1, "the spawns");
    let fx = feed(&mut st, TmuxIn::Down(Down::Lost));
    assert!(queries(&fx).is_empty() && notices(&fx).is_empty(), "{fx:?}");
    assert_eq!(logs(&fx).len(), 1, "{fx:?}");
    assert_eq!(st.tmux().queries().count(), 0);
    assert_eq!(panel_starts(&st), 0);
}

/// R2: three spawns, the second refused: the operation plans again once, from a listing
/// that has the other two, and says which panel didn't start.
#[test]
fn one_failed_spawn_is_said_after_one_new_plan() {
    let mut st = up();
    let n = the_listing(&apply(&mut st, 1, "cockpit"));
    let fx = feed(&mut st, answer(n, lists(&[shown(1, "")], true)));
    let [(n, spawns)] = &queries(&fx)[..] else {
        panic!("{fx:?}")
    };
    assert_eq!(spawns.len(), 3);
    let fx = feed(
        &mut st,
        answer(
            *n,
            vec![
                Ok(vec!["%2".into()]),
                Err("create window failed".into()),
                Ok(vec!["%4".into()]),
            ],
        ),
    );
    assert_eq!(panel_starts(&st), 2);
    let n = the_listing(&fx);
    let now = vec![shown(1, ""), parked(2, "tree"), parked(4, "plan")];
    let fx = feed(&mut st, answer(n, lists(&now, true)));
    assert!(queries(&fx).is_empty(), "no second spawn: {fx:?}");
    assert_eq!(
        reply_text(&fx),
        Err("couldn't start the console panel; see panel.log".into())
    );
}

/// A name `layouts.json` doesn't have is said at once, with no listing.
#[test]
fn an_unknown_layout_is_refused_at_once() {
    let mut st = up();
    let fx = apply(&mut st, 1, "nope");
    assert!(queries(&fx).is_empty());
    assert_eq!(
        reply_text(&fx),
        Err("no layout 'nope' (have: cockpit, focus, classic, triage)".into())
    );
    // The queue goes on.
    the_listing(&apply(&mut st, 2, "focus"));
}

/// A goto never takes a waiting layout switch's place, nor a switch a goto's: only a build
/// of the same kind replaces another.
#[test]
fn a_goto_and_a_layout_key_never_replace_each_other() {
    let mut st = up();
    let first = the_listing(&key(&mut st, "layout-1"));
    for k in ["layout-2", "tree"] {
        let fx = key(&mut st, k);
        assert!(
            queries(&fx).is_empty() && notices(&fx).is_empty(),
            "{k}: {fx:?}"
        );
    }
    // Each kind replaces its own; a goto is told a later key took its place.
    for (k, said) in [
        ("layout-3", "moa: replaced by a later layout request"),
        ("console", "moa: replaced by a later key"),
    ] {
        let fx = key(&mut st, k);
        assert_eq!(notices(&fx), [said], "{k}");
    }
    // In order: `classic`, then the goto to the console.
    let (n, _) = the_chain(&feed(
        &mut st,
        answer(first, lists(&shell_and_parked(), true)),
    ));
    let next = the_listing(&feed(&mut st, answer(n, vec![Ok(Vec::new())])));
    let (n, _) = the_chain(&feed(
        &mut st,
        answer(next, lists(&shell_and_parked(), true)),
    ));
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(notices(&fx), ["moa: layout classic applied"]);
    let next = the_listing(&fx);
    let (n, lines) = the_chain(&feed(&mut st, answer(next, lists(&cockpit_built(), true))));
    assert_eq!(lines, selects("%3"));
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(notices(&fx), ["moa: console"]);
}

/// L2: a `cockpit` entry that `layouts.json` breaks falls back to the preset, for
/// `layout apply` with no name and for `goto`, as it does for the lazy build.
#[test]
fn a_broken_current_layout_falls_back_to_the_preset() {
    let deps = Deps {
        home: PathBuf::from("/h"),
        panel: PanelLaunch {
            exe: PathBuf::from("/x/moa"),
            env: Vec::new(),
        },
        read_text: |_| {
            Ok(Some(
                r#"{"layouts": {"cockpit": {"panel": "nope"}}}"#.into(),
            ))
        },
        ..Deps::default()
    };
    for op in [
        Op::LayoutApply { name: None },
        Op::Goto {
            panel: Leaf::Panel(View::Tree),
        },
    ] {
        let mut st =
            State::new(BrainName::default_brain(), Config::default()).with_deps(deps.clone());
        handle_checked(&mut st, Input::Startup(Box::default()), now());
        feed(&mut st, connected());
        feed(&mut st, refresh(lists(&[], false)));
        let n = the_listing(&send(&mut st, 1, op.clone()));
        let (n, lines) = the_chain(&feed(&mut st, answer(n, lists(&shell_and_parked(), true))));
        assert!(
            lines.iter().any(|l| l.starts_with("join-pane")),
            "{op:?}: {lines:?}"
        );
        let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
        assert!(reply_text(&fx).is_ok(), "{op:?}: {fx:?}");
    }
}

/// A chain's answer for an operation a reload dropped is ignored: nothing is saved or said,
/// and the operation in flight goes on.
#[test]
fn a_stale_chain_answer_is_ignored() {
    let mut st = up();
    let n = the_listing(&apply(&mut st, 1, "focus"));
    let (old, _) = the_chain(&feed(&mut st, answer(n, lists(&shell_and_parked(), true))));
    let fx = handle_checked(
        &mut st,
        Input::Reload {
            snapshot: Box::default(),
            refuse_writes: None,
        },
        now(),
    );
    assert_eq!(reply_text(&fx), Err(LOST.into()));
    let n = the_listing(&apply(&mut st, 2, "triage"));
    let fx = feed(&mut st, answer(old, vec![Ok(Vec::new())]));
    assert!(replies(&fx).is_empty() && queries(&fx).is_empty(), "{fx:?}");
    assert!(!fx.iter().any(|e| matches!(e, Effect::Persist(_))));
    assert_eq!(st.meta(CURRENT_KEY), None);
    // The one in flight still plans from its own listing.
    the_chain(&feed(&mut st, answer(n, lists(&shell_and_parked(), true))));
}

/// L13: `c t p g` say where they went, once there.
#[test]
fn the_goto_keys_say_where_they_went() {
    for (k, panes) in [
        ("console", cockpit_built()),
        ("tree", cockpit_built()),
        ("plan", cockpit_built()),
        ("agent", focus_built()),
    ] {
        let mut st = up();
        let n = the_listing(&key(&mut st, k));
        let (n, _) = the_chain(&feed(&mut st, answer(n, lists(&panes, true))));
        let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
        assert_eq!(notices(&fx), [format!("moa: {k}")], "{k}");
    }
}

/// A replaced build gives up its place: the newer one waits at the end, so keys of the two
/// kinds still run in the order they were pressed.
#[test]
fn keys_keep_their_order() {
    let mut st = up();
    let first = the_listing(&key(&mut st, "layout-1"));
    for k in ["tree", "layout-2"] {
        assert!(queries(&key(&mut st, k)).is_empty(), "{k}");
    }
    let fx = key(&mut st, "console");
    assert_eq!(notices(&fx), ["moa: replaced by a later key"]);
    // `focus` first, as it was pressed after the goto `console` replaced.
    let (n, _) = the_chain(&feed(
        &mut st,
        answer(first, lists(&shell_and_parked(), true)),
    ));
    let next = the_listing(&feed(&mut st, answer(n, vec![Ok(Vec::new())])));
    let (n, _) = the_chain(&feed(
        &mut st,
        answer(next, lists(&shell_and_parked(), true)),
    ));
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(notices(&fx), ["moa: layout focus applied"]);
    let next = the_listing(&fx);
    let (n, _) = the_chain(&feed(&mut st, answer(next, lists(&focus_built(), true))));
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(notices(&fx), ["moa: console"]);
}

/// A build whose brain commit fails still built the layout: the reply says so, and the log
/// says moa couldn't remember it.
#[test]
fn a_layout_built_but_not_saved_is_applied_all_the_same() {
    let mut st = up();
    handle_checked(
        &mut st,
        Input::Reload {
            snapshot: Box::default(),
            refuse_writes: Some(moa_core::effect::RefuseWrites {
                until: UtcMs(i64::MAX),
                reason: "the disk is full".into(),
            }),
        },
        now(),
    );
    let n = the_listing(&apply(&mut st, 1, "focus"));
    let (n, _) = the_chain(&feed(&mut st, answer(n, lists(&shell_and_parked(), true))));
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(reply_text(&fx), Ok("layout focus applied".into()));
    assert_eq!(st.meta(CURRENT_KEY), None);
    assert_eq!(
        logs(&fx),
        [(
            LogLevel::Warn,
            "moa couldn't remember focus as the current layout: moa can't save right now \
             (the disk is full); nothing was changed"
                .to_string()
        )]
    );
}

/// An operation whose own listing tmux refused says so plainly, and logs it: the link is
/// still up, so it isn't "lost".
#[test]
fn a_listing_tmux_refused_is_said_plainly() {
    let mut st = up();
    let n = the_listing(&apply(&mut st, 1, "focus"));
    let fx = feed(
        &mut st,
        answer(
            n,
            vec![
                Ok(vec!["S $0 moa".into()]),
                Err("server exited unexpectedly".into()),
                Ok(Vec::new()),
            ],
        ),
    );
    let said = "moa couldn't read the terminal's state; try again";
    assert_eq!(reply_text(&fx), Err(said.into()));
    assert_eq!(
        logs(&fx),
        [
            (
                LogLevel::Warn,
                "tmux couldn't list the terminal: server exited unexpectedly".to_string()
            ),
            (LogLevel::Warn, said.to_string())
        ]
    );
    assert!(queries(&fx).is_empty());
}

/// A listing that came back `Ok` but isn't the three lists moa asked for isn't tmux
/// refusing: the log says moa couldn't read it, and the reply is the same plain refusal.
#[test]
fn a_listing_that_does_not_parse_is_not_blamed_on_tmux() {
    let mut st = up();
    let n = the_listing(&apply(&mut st, 1, "focus"));
    let fx = feed(&mut st, answer(n, vec![Ok(vec!["S $0 moa".into()])]));
    let said = "moa couldn't read the terminal's state; try again";
    assert_eq!(reply_text(&fx), Err(said.into()));
    assert_eq!(
        logs(&fx),
        [
            (
                LogLevel::Warn,
                "moa couldn't read tmux's listing: it didn't parse".to_string()
            ),
            (LogLevel::Warn, said.to_string())
        ]
    );
    assert!(queries(&fx).is_empty());
}

/// L12: every listing that shows a stopped panel running again forgets it, so its next
/// death is logged too.
#[test]
fn each_death_of_a_panel_is_logged() {
    let mut st = up();
    let mut dead = cockpit_built();
    dead[3] = pane(7, 1, 0, true, "plan", true);
    let mut alive = cockpit_built();
    alive[3] = shown(7, "plan");
    let mut said = Vec::new();
    for panes in [&dead, &alive, &dead] {
        feed(&mut st, TmuxIn::Notification(Notification::SessionsChanged));
        feed(&mut st, refresh(lists(panes, false)));
        if panes[3].ends_with(" 1 plan") {
            said.extend(logs(&message(&mut st, "moa:hook pane-died %7")));
        }
    }
    let line = (LogLevel::Info, "panel plan in %7 stopped".to_string());
    assert_eq!(said, [line.clone(), line]);
}

/// The `run-shell true` nudges in `fx`: tmux reaps a pane's lost exit (tmux 3.4 and 3.5
/// with utempter).
fn reaps(fx: &[Effect]) -> usize {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Tmux { cmds, .. } => Some(cmds),
            _ => None,
        })
        .flatten()
        .flat_map(|c| c.parts())
        .filter(|c| c.name() == "run-shell")
        .inspect(|c| {
            assert_eq!(c.argv(), ["true"]);
            assert_eq!(c.check(), Ok(()));
        })
        .count()
}

/// Whether `fx` asks the link's own listing.
fn relists(fx: &[Effect]) -> bool {
    fx.iter().any(|e| {
        matches!(
            e,
            Effect::Tmux {
                token: Some(TmuxToken::Refresh),
                ..
            }
        )
    })
}

/// L12 on a tmux that loses a pane's exit: a panel moa placed whose connection goes has
/// ended, so moa lists again; one that the user started, or a connection that was no panel,
/// asks nothing.
#[test]
fn a_placed_panel_going_asks_a_listing() {
    for (placed, want) in [(true, true), (false, false)] {
        let mut st = up();
        send(
            &mut st,
            9,
            Op::UiPanel {
                pane: Some("%4".into()),
                view: Some(View::Plan),
                placed,
                once: false,
            },
        );
        let fx = handle_checked(&mut st, Input::ClientGone(ConnId(1)), now());
        assert_eq!(relists(&fx), want, "placed: {placed}: {fx:?}");
    }
    let mut st = up();
    let fx = handle_checked(&mut st, Input::ClientGone(ConnId(1)), now());
    assert!(!relists(&fx), "{fx:?}");
}

/// A listing that shows a panel dead with no `pane-died` for it nudges tmux to reap, once
/// per death; the `pane-died` that follows is logged as ever. Nothing dead, or a death
/// already said, nudges nothing.
#[test]
fn a_dead_panel_with_no_pane_died_is_nudged_once() {
    let mut st = up();
    let mut dead = cockpit_built();
    dead[3] = pane(4, 1, 0, true, "plan", true);
    let listed = |st: &mut State, panes: &[String]| {
        feed(st, TmuxIn::Notification(Notification::SessionsChanged));
        feed(st, refresh(lists(panes, false)))
    };
    assert_eq!(reaps(&listed(&mut st, &cockpit_built())), 0);
    assert_eq!(reaps(&listed(&mut st, &dead)), 1);
    assert_eq!(reaps(&listed(&mut st, &dead)), 0, "nudged again");
    assert_eq!(
        logs(&message(&mut st, "moa:hook pane-died %4")),
        [(LogLevel::Info, "panel plan in %4 stopped".to_string())]
    );
    assert_eq!(reaps(&listed(&mut st, &dead)), 0);

    // `pane-died` came first: tmux already reaped, so no nudge.
    let mut st = up();
    listed(&mut st, &cockpit_built());
    message(&mut st, "moa:hook pane-died %4");
    assert_eq!(reaps(&listed(&mut st, &dead)), 0);

    // An agent's dead pane is no panel's.
    let mut st = up();
    let mut agent = cockpit_built();
    agent.push(pane(8, 7, 0, false, "agent", true));
    assert_eq!(reaps(&listed(&mut st, &agent)), 0);
}

/// The nudge's mark goes once the panel runs again: when a listing shows it running, or
/// once Repair restarted it. Its next death is nudged too.
#[test]
fn the_nudge_mark_clears_when_the_panel_runs_again() {
    let mut st = up();
    let mut dead = cockpit_built();
    dead[3] = pane(4, 1, 0, true, "plan", true);
    let listed = |st: &mut State, panes: &[String]| {
        feed(st, TmuxIn::Notification(Notification::SessionsChanged));
        feed(st, refresh(lists(panes, false)))
    };
    assert_eq!(reaps(&listed(&mut st, &dead)), 1);
    assert_eq!(reaps(&listed(&mut st, &cockpit_built())), 0);
    assert_eq!(reaps(&listed(&mut st, &dead)), 1, "the next death");

    // Repair's own listing still shows it dead: it was nudged already, so only the respawn.
    let n = the_listing(&key(&mut st, "repair"));
    let fx = feed(&mut st, answer(n, lists(&dead, true)));
    assert_eq!(reaps(&fx), 0);
    let [(n, _)] = &queries(&fx)[..] else {
        panic!("{fx:?}")
    };
    let fx = feed(&mut st, answer(*n, vec![Ok(Vec::new())]));
    // Respawned, the mark is gone: a listing that shows it dead again nudges again.
    let n = the_listing(&fx);
    assert_eq!(reaps(&feed(&mut st, answer(n, lists(&dead, true)))), 1);
}

/// `panels` is published when a build gives a registered panel another view, and only then.
#[test]
fn panels_publish_only_when_a_view_changed() {
    let models = |fx: &[Effect]| {
        fx.iter()
            .filter(|e| matches!(e, Effect::Publish(Publish::Model(_))))
            .count()
    };
    let mut st = up();
    send(
        &mut st,
        9,
        Op::UiPanel {
            pane: Some("%2".into()),
            view: Some(View::Tree),
            placed: false,
            once: false,
        },
    );
    // `focus` keeps the tree a tree: only the commit's model.
    let n = the_listing(&apply(&mut st, 1, "focus"));
    let (n, _) = the_chain(&feed(&mut st, answer(n, lists(&cockpit_built(), true))));
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(models(&fx), 1, "{fx:?}");
    // `triage` makes it the status panel: its row changes, and `panels` says so.
    let n = the_listing(&apply(&mut st, 2, "triage"));
    let (n, _) = the_chain(&feed(&mut st, answer(n, lists(&cockpit_built(), true))));
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(models(&fx), 2, "{fx:?}");
    let Some(Effect::Publish(Publish::Model(m))) = fx
        .iter()
        .rfind(|e| matches!(e, Effect::Publish(Publish::Model(_))))
    else {
        panic!("{fx:?}")
    };
    assert_eq!(m.topics[&Topic::Panels]["c1"]["view"], "status");
}

// --- The agent spot (L11) ---

/// Lantern: live in `/r/work/a`, its agent in `%9`.
const L: &str = "00000000-0000-4000-8000-0000000000b1";
/// Kite: live, its agent in `%8`.
const K: &str = "00000000-0000-4000-8000-0000000000b2";

fn sid(s: &str) -> SessionId {
    s.parse().unwrap()
}

fn live(id: &str, title: &str) -> Session {
    Session {
        id: sid(id),
        agent_kind: AgentKind::Claude,
        account: Some("acct-a".into()),
        cwd: Some("/r/work/a".into()),
        start_cwd: Some("/r/work/a".into()),
        project_id: None,
        title: Some(title.into()),
        title_locked: false,
        group_path: None,
        lifecycle: Lifecycle::Live,
        activity: Activity::Idle,
        activity_at: Some(UtcMs(1)),
        activity_why: None,
        last_prompt: None,
        last_turn_end_at: None,
        seen_at: Some(UtcMs(1)),
        asleep_at: None,
        archived_at: None,
        location: Location::Here,
        resume_failed: false,
        created_at: UtcMs(1),
        last_seen_at: Some(UtcMs(1)),
    }
}

fn bound_to(id: &str, pane: &str) -> PaneBinding {
    PaneBinding {
        session_id: sid(id),
        server_pid: 10,
        server_start: 1000,
        socket: "moa".into(),
        pane_id: pane.into(),
        pane_pid: 4242,
        bound_at: UtcMs(1),
        tracked: true,
    }
}

/// The agent of session `id` in `%pane`, in a tab of its own (`@pane` in `moa`).
fn agent_tab(pane: u32, id: &str) -> String {
    format!("P %{pane} @{pane} $0 1 0 0 0 {id} 0 ")
}

/// The agent of session `id` in `%pane`, in the cockpit's spot.
fn agent_spot(pane: u32, id: &str) -> String {
    format!("P %{pane} @1 $0 1 1 0 1 {id} 0 agent")
}

/// `up()` with Lantern bound to `%9` and Kite to `%8`, the tabs reconciled, and the link's
/// listing showing `panes` (a user's terminal attached).
fn with_agents(panes: &[String]) -> State {
    agents_up(panes, true, |_| {})
}

/// [`with_agents`], with a user's terminal attached or not, loaded from the snapshot `tweak`
/// leaves.
fn agents_up(panes: &[String], user: bool, tweak: impl FnOnce(&mut Snapshot)) -> State {
    let deps = Deps {
        home: PathBuf::from("/h"),
        panel: PanelLaunch {
            exe: PathBuf::from("/x/moa"),
            env: Vec::new(),
        },
        ..Deps::default()
    };
    let mut snapshot = Snapshot {
        sessions: vec![live(L, "Lantern"), live(K, "Kite")],
        pane_bindings: vec![bound_to(L, "%9"), bound_to(K, "%8")],
        ..Snapshot::default()
    };
    tweak(&mut snapshot);
    let mut st = State::new(BrainName::default_brain(), Config::default()).with_deps(deps);
    handle_checked(&mut st, Input::Startup(Box::new(snapshot)), now());
    feed(&mut st, connected());
    feed(&mut st, refresh(lists(panes, user)));
    handle_checked(&mut st, Input::StartDrained, now());
    let asked: Vec<u64> = st.tmux().queries().collect();
    let [n] = asked[..] else {
        panic!("one pane query, not {asked:?}");
    };
    let info = |pane: &str, id: &str| format!("I\t{pane}\t4242\t0\t\t\t{id}\t/r/work/a");
    let start = |pane: &str| format!("S\t{pane}\t/opt/claude");
    feed(
        &mut st,
        answer(
            n,
            vec![
                Ok(vec![info("%9", L), info("%8", K)]),
                Ok(vec![start("%9"), start("%8")]),
            ],
        ),
    );
    assert!(st.tmux().reconciled());
    assert!(st.tmux().queries().next().is_none());
    st
}

/// `focus` built with the empty slot `%5` in the spot; Lantern `%9` and Kite `%8` in tabs.
fn focus_and_tabs() -> Vec<String> {
    let mut panes = focus_built();
    panes.push(agent_tab(9, L));
    panes.push(agent_tab(8, K));
    panes
}

fn focus(st: &mut State, req: u64, q: &str) -> Vec<Effect> {
    send(st, req, Op::SessionFocus { q: q.into() })
}

/// The tags of the agent in the spot: `agent`, `● <title>`, and no frame (L10).
fn agent_tags(pane: &str, title: &str) -> Vec<String> {
    vec![
        format!("set-option -p -t {pane} @moa_view agent"),
        format!("set-option -p -t {pane} @moa_label ● {title}"),
        format!("set-option -p -u -t {pane} @moa_framed"),
        format!("set-option -p -u -t {pane} window-style"),
        format!("set-option -p -u -t {pane} window-active-style"),
    ]
}

/// `focus` of a session in a tab of its own swaps it into the spot, the empty slot going
/// back to `_moa`, then selects it: one chain from a fresh listing, nothing started. The
/// topology knows the new spot as soon as the chain's `Ok` comes (L17).
#[test]
fn focus_swaps_into_the_spot() {
    let mut st = with_agents(&focus_and_tabs());
    let starts = panel_starts(&st);
    let fx = focus(&mut st, 1, L);
    let n = the_listing(&fx);
    assert!(replies(&fx).is_empty(), "{fx:?}");

    let fx = feed(&mut st, answer(n, lists(&focus_and_tabs(), true)));
    let (n, chain) = the_chain(&fx);
    let mut want = vec![
        "swap-pane -d -s %9 -t %5".to_string(),
        "break-pane -d -s %5 -t =_moa:".to_string(),
    ];
    want.extend(agent_tags("%9", "Lantern"));
    want.extend(selects("%9"));
    assert_eq!(chain, want);
    assert!(replies(&fx).is_empty(), "{fx:?}");

    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(
        replies(&fx),
        [(
            ReqId(1),
            Ok(Done {
                text: "brought it into the cockpit".into(),
                data: serde_json::json!({ "id": sid(L), "title": "Lantern" }),
            })
        )]
    );
    assert_eq!(panel_starts(&st), starts);
    assert!(st.tmux().queries().next().is_none(), "nothing waits");
    // Before any listing: Lantern is the spot's agent, and the slot is still the slot.
    assert_eq!(st.tmux().topology.view_of(PaneId(9)), Some("agent"));
    assert_eq!(st.tmux().topology.view_of(PaneId(5)), Some("empty-slot"));
    // And where the chain put them: Lantern in the spot, the slot out of the cockpit (its
    // new tab in `_moa` waits for a listing).
    let scene = Scene::read(&st.tmux().topology, |_| None);
    let spot = scene.spot().expect("a spot");
    assert_eq!(
        (spot.pane, spot.role),
        (PaneId(9), Role::Spot(Some(sid(L))))
    );
    assert!(
        scene
            .pane(PaneId(5))
            .is_none_or(|at| at.place != Place::Cockpit),
        "{scene:?}"
    );
    assert_eq!(st.tmux().topology.window_of(PaneId(9)), Some(WindowId(1)));
}

/// `Ctrl-a $` in a panel right after a focus, before any listing, opens in the folder of the
/// agent just swapped into the spot (L11, L17).
#[test]
fn the_terminal_key_follows_the_swap_at_once() {
    let mut st = with_agents(&focus_and_tabs());
    send(
        &mut st,
        9,
        Op::UiPanel {
            pane: Some("%2".into()),
            view: Some(View::Tree),
            placed: false,
            once: false,
        },
    );
    let n = the_listing(&focus(&mut st, 1, L));
    let (n, _) = the_chain(&feed(&mut st, answer(n, lists(&focus_and_tabs(), true))));
    feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    let fx = message(&mut st, &format!("moa:key terminal %2 $0 {TTY}"));
    let [(_, cmds)] = &queries(&fx)[..] else {
        panic!("one new tab: {fx:?}");
    };
    let argv = cmds[0].argv();
    assert_eq!(cmds[0].name(), "new-window");
    let at = argv.iter().position(|a| a == "-c").expect("a folder");
    assert_eq!(argv[at + 1], "/r/work/a");
}

/// The `spot` of the panel's `panels` row (conn 1) in each model `fx` publishes (`null`
/// when absent).
fn published_spots(fx: &[Effect]) -> Vec<serde_json::Value> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Publish(Publish::Model(m)) => Some(
                m.topics[&Topic::Panels]["c1"]
                    .get("spot")
                    .cloned()
                    .unwrap_or_default(),
            ),
            _ => None,
        })
        .collect()
}

/// The tree's `panels` row follows the spot as each swap's `Ok` comes, before any listing:
/// the empty slot, then Lantern, then Kite. A focus that leaves the spot as it was publishes
/// nothing for `panels`.
#[test]
fn a_swap_into_the_spot_republishes_the_panels_spot() {
    let mut st = with_agents(&focus_and_tabs());
    send(
        &mut st,
        9,
        Op::UiPanel {
            pane: Some("%2".into()),
            view: Some(View::Tree),
            placed: false,
            once: false,
        },
    );
    assert_eq!(
        st.model().topics[&Topic::Panels]["c1"].get("spot"),
        None,
        "the empty slot in the spot"
    );

    let n = the_listing(&focus(&mut st, 1, L));
    let (n, _) = the_chain(&feed(&mut st, answer(n, lists(&focus_and_tabs(), true))));
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(
        published_spots(&fx).last(),
        Some(&serde_json::json!(L)),
        "{fx:?}"
    );

    // Kite swapped in, Lantern back to the tab Kite leaves.
    let mut panes = focus_built();
    panes[3] = agent_spot(9, L);
    panes.push(parked(5, "empty-slot"));
    panes.push(agent_tab(8, K));
    let n = the_listing(&focus(&mut st, 2, K));
    let (n, chain) = the_chain(&feed(&mut st, answer(n, lists(&panes, true))));
    assert_eq!(chain[0], "swap-pane -d -s %8 -t %9");
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(
        published_spots(&fx).last(),
        Some(&serde_json::json!(K)),
        "{fx:?}"
    );

    // Kite again: it is already in the spot, so `panels` isn't published.
    let mut panes = focus_built();
    panes[3] = agent_spot(8, K);
    panes.push(parked(5, "empty-slot"));
    panes.push(agent_tab(9, L));
    let before = st.model().topics[&Topic::Panels].clone();
    let n = the_listing(&focus(&mut st, 3, K));
    let fx = feed(&mut st, answer(n, lists(&panes, true)));
    let (n, chain) = the_chain(&fx);
    assert_eq!(chain, selects("%8"));
    let mut fxs = fx;
    fxs.extend(feed(&mut st, answer(n, vec![Ok(Vec::new())])));
    for e in &fxs {
        if let Effect::Publish(Publish::Model(m)) = e {
            assert!(
                std::sync::Arc::ptr_eq(&m.topics[&Topic::Panels], &before),
                "{fxs:?}"
            );
        }
    }
}

/// Another agent in the spot goes back to the tab the newcomer leaves, named by its title,
/// and loses the spot's tags.
#[test]
fn focus_sends_the_spots_agent_back_to_a_tab() {
    let mut panes = focus_built();
    panes[3] = agent_spot(8, K);
    panes.push(parked(5, "empty-slot"));
    panes.push(agent_tab(9, L));
    let mut st = with_agents(&panes);
    let n = the_listing(&focus(&mut st, 1, L));
    let (n, chain) = the_chain(&feed(&mut st, answer(n, lists(&panes, true))));
    let mut want = vec![
        "swap-pane -d -s %9 -t %8".to_string(),
        "rename-window -t %8 -- Kite".to_string(),
        "set-option -p -u -t %8 @moa_view".to_string(),
        "set-option -p -u -t %8 @moa_label".to_string(),
    ];
    want.extend(agent_tags("%9", "Lantern"));
    want.extend(selects("%9"));
    assert_eq!(chain, want);
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(reply_text(&fx), Ok("brought it into the cockpit".into()));
    assert_eq!(st.tmux().topology.view_of(PaneId(9)), Some("agent"));
    assert_eq!(st.tmux().topology.view_of(PaneId(8)), None);
    // Kite is in the tab Lantern left, and Lantern in the spot, before any listing.
    let scene = Scene::read(&st.tmux().topology, |_| None);
    assert_eq!(scene.spot().map(|at| at.pane), Some(PaneId(9)));
    let kite = scene.pane(PaneId(8)).expect("Kite's tab");
    assert_eq!((kite.window, kite.place), (WindowId(9), Place::Moa));
    assert_eq!(kite.role, Role::Agent(sid(K)));
}

/// A layout with no spot: 4b's select and 4b's reply, from the operation's own listing.
#[test]
fn focus_with_no_spot_selects_its_tab() {
    let mut panes = cockpit_built();
    panes.push(agent_tab(9, L));
    let mut st = with_agents(&panes);
    let n = the_listing(&focus(&mut st, 1, L));
    let (n, chain) = the_chain(&feed(&mut st, answer(n, lists(&panes, true))));
    assert_eq!(chain, selects("%9"));
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(
        replies(&fx),
        [(
            ReqId(1),
            Ok(Done {
                text: "went to Lantern".into(),
                data: serde_json::json!({ "id": sid(L), "title": "Lantern" }),
            })
        )]
    );
    assert_eq!(st.tmux().topology.view_of(PaneId(9)), None);
}

#[test]
fn focusing_the_spots_agent_only_selects_it() {
    let mut panes = focus_built();
    panes[3] = agent_spot(9, L);
    panes.push(parked(5, "empty-slot"));
    let mut st = with_agents(&panes);
    let n = the_listing(&focus(&mut st, 1, L));
    let (n, chain) = the_chain(&feed(&mut st, answer(n, lists(&panes, true))));
    assert_eq!(chain, selects("%9"));
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(reply_text(&fx), Ok("went to Lantern".into()));
}

/// A focus waits behind a layout switch already queued and plans from the scene that switch
/// left; neither replaces the other.
#[test]
fn a_focus_waits_for_a_layout_switch() {
    let mut st = with_agents(&focus_and_tabs());
    let n = the_listing(&apply(&mut st, 1, "focus"));
    let fx = focus(&mut st, 2, L);
    assert!(queries(&fx).is_empty(), "{fx:?}");
    assert!(replies(&fx).is_empty(), "{fx:?}");
    let (n, _) = the_chain(&feed(&mut st, answer(n, lists(&focus_and_tabs(), true))));
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(reply_text(&fx), Ok("layout focus applied".into()));
    let n = the_listing(&fx);
    let (n, chain) = the_chain(&feed(&mut st, answer(n, lists(&focus_and_tabs(), true))));
    assert_eq!(chain[0], "swap-pane -d -s %9 -t %5");
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(reply_text(&fx), Ok("brought it into the cockpit".into()));
}

/// The session's tab closed before its turn came: said, and nothing is sent.
#[test]
fn a_focus_whose_tab_went_says_so() {
    let mut st = with_agents(&focus_and_tabs());
    let n = the_listing(&focus(&mut st, 1, L));
    let fx = feed(&mut st, answer(n, lists(&focus_built(), true)));
    assert!(queries(&fx).is_empty(), "{fx:?}");
    assert_eq!(
        reply_text(&fx),
        Err("its tab closed before moa could show it".into())
    );
}

/// tmux refusing the swap is said in plain words, and nothing is recorded.
#[test]
fn a_swap_tmux_refuses_says_why() {
    let mut st = with_agents(&focus_and_tabs());
    let n = the_listing(&focus(&mut st, 1, L));
    let (n, _) = the_chain(&feed(&mut st, answer(n, lists(&focus_and_tabs(), true))));
    let fx = feed(&mut st, answer(n, vec![Err("can't find pane: %9".into())]));
    assert_eq!(
        reply_text(&fx),
        Err(
            "moa couldn't bring it to the screen: something moa was moving closed meanwhile".into()
        )
    );
    assert!(
        logs(&fx).contains(&(
            LogLevel::Warn,
            "tmux refused a cockpit change: can't find pane: %9".to_string()
        )),
        "{fx:?}"
    );
    assert_eq!(st.tmux().topology.view_of(PaneId(9)), None);
}

// --- Taking an agent out of the spot (L11, L17) ---

/// `focus` built with Lantern's agent `%9` in the spot, and Kite `%8` in a tab of its own;
/// with a spare empty slot `%5` parked, or none.
fn lantern_in_the_spot(spare: bool) -> Vec<String> {
    let mut panes = focus_built();
    panes[3] = agent_spot(9, L);
    panes.push(agent_tab(8, K));
    if spare {
        panes.push(parked(5, "empty-slot"));
    }
    panes
}

/// [`lantern_in_the_spot`], off screen (no user's terminal attached), with Lantern heard
/// from since moa bound its tab: idle long enough, it sleeps on its own.
fn lantern_off_screen(spare: bool) -> State {
    agents_up(&lantern_in_the_spot(spare), false, |snap| {
        snap.sessions[0].last_seen_at = Some(UtcMs(2));
    })
}

/// Seven hours on: Lantern, idle since the start, is past the six-hour threshold.
fn hours_later() -> Now {
    Now::at(
        UtcMs(7 * 3_600_000),
        Duration::from_secs(1),
        TimeZone::posix("UTC0").unwrap(),
    )
}

/// The sessions `fx` saved asleep.
fn slept(fx: &[Effect]) -> Vec<SessionId> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Persist(c) => Some(c.iter()),
            _ => None,
        })
        .flatten()
        .filter_map(|c| match c {
            Change::Session(s) if s.asleep_at.is_some() => Some(s.id),
            _ => None,
        })
        .collect()
}

/// Whether `fx` sends a `kill-pane`, in a chain or not.
fn kills_any(fx: &[Effect]) -> bool {
    fx.iter().any(|e| match e {
        Effect::Tmux { cmds, .. } => cmds
            .iter()
            .flat_map(Cmd::parts)
            .any(|c| c.name() == "kill-pane"),
        _ => false,
    })
}

fn sleep(st: &mut State, req: u64, q: &str) -> Vec<Effect> {
    send(
        st,
        req,
        Op::SessionSleep {
            qs: vec![q.into()],
            idle_ms: None,
            dry_run: false,
        },
    )
}

/// The commit first, then the vacate's listing, and no kill before it: its number.
fn committed_then_listed(fx: &[Effect]) -> u64 {
    assert!(!kills_any(fx), "{fx:?}");
    let persist = fx.iter().position(|e| matches!(e, Effect::Persist(_)));
    let listing = fx.iter().position(|e| {
        matches!(e, Effect::Tmux { cmds, token: Some(TmuxToken::Query(_)), .. }
            if *cmds == refresh_cmds())
    });
    assert!(persist.is_some() && persist < listing, "{fx:?}");
    the_listing(fx)
}

/// L11: the spot's agent, asleep on its own, is taken out by swapping the spare empty slot
/// in and killing it, from the vacate's own listing; nothing starts.
#[test]
fn sleeping_the_spots_agent_with_a_spare_slot_swaps_it_in() {
    let mut st = lantern_off_screen(true);
    let starts = panel_starts(&st);
    let fx = handle_checked(&mut st, Input::Timer(TimerKey::Sleep), hours_later());
    assert_eq!(slept(&fx), [sid(L)]);
    let n = committed_then_listed(&fx);
    let fx = feed(&mut st, answer(n, lists(&lantern_in_the_spot(true), false)));
    let (n, chain) = the_chain(&fx);
    assert_eq!(chain, ["swap-pane -d -s %5 -t %9", "kill-pane -t %9"]);
    feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(panel_starts(&st), starts);
    assert!(st.tmux().queries().next().is_none(), "nothing waits");
}

/// L11: with no spare, the spot is respawned in place as the empty slot, untagged as a
/// session and tagged as the slot, kept on exit: one panel start.
#[test]
fn sleeping_the_spots_agent_with_no_spare_respawns_the_spot() {
    let mut st = lantern_off_screen(false);
    let starts = panel_starts(&st);
    let fx = handle_checked(&mut st, Input::Timer(TimerKey::Sleep), hours_later());
    assert_eq!(slept(&fx), [sid(L)]);
    let n = committed_then_listed(&fx);
    let fx = feed(
        &mut st,
        answer(n, lists(&lantern_in_the_spot(false), false)),
    );
    // The respawn takes the agent down, its session's marks off with it; the slot's tags go
    // once it is answered.
    let (n, chain) = the_chain(&fx);
    assert_eq!(
        chain,
        [
            "respawn-pane -k -t %9 -c /h -e MOA_BRAIN=default -e MOA_NO_AUTOSTART=1 /x/moa panel empty-slot --brain default",
            "set-option -p -u -t %9 @moa_session",
            "set-option -p -u -t %9 @moa_adopted",
            "set-option -p -u -t %9 @moa_term",
        ]
    );
    let (n, chain) = the_chain(&feed(&mut st, answer(n, vec![Ok(Vec::new())])));
    assert!(chain.contains(&"set-option -p -t %9 @moa_view empty-slot".to_string()));
    // Kept on exit, with its stopped line: a crashed slot stays for Repair (L11).
    let kept = chain
        .iter()
        .position(|l| l == "set-option -p -t %9 remain-on-exit on")
        .expect("kept on exit");
    assert!(
        chain[kept + 1].starts_with("set-option -p -t %9 remain-on-exit-format "),
        "{chain:?}"
    );
    assert!(
        !chain.iter().any(|l| l.starts_with("kill-pane")),
        "{chain:?}"
    );
    feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert_eq!(panel_starts(&st), starts + 1);
    let lantern = st.session(sid(L)).unwrap();
    assert!(lantern.asleep_at.is_some(), "{lantern:?}");
}

/// An agent typed into a terminal moa opened, in the spot: its tab carries the terminal mark
/// too, but it is Lantern's session, so it is no terminal. Slept with no spare, the respawn
/// takes the mark off with the session's: on the chain's `Ok` the empty slot is no terminal
/// either, before any listing.
#[test]
fn a_vacate_drops_the_terminal_mark_at_once() {
    let mut st = lantern_off_screen(false);
    let fx = handle_checked(&mut st, Input::Timer(TimerKey::Sleep), hours_later());
    let n = committed_then_listed(&fx);
    let mut listing = lists(&lantern_in_the_spot(false), false);
    listing[3] = Ok(vec![term_line("%9", "● lantern")]);
    let fx = feed(&mut st, answer(n, listing));
    let terms = |st: &State| st.model().topics[&Topic::Terms].clone();
    assert!(terms(&st).is_empty(), "the session's, not a terminal");
    let (n, chain) = the_chain(&fx);
    assert!(
        chain.contains(&"set-option -p -u -t %9 @moa_term".to_string()),
        "{chain:?}"
    );
    feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert!(st.tmux().topology.term_label(PaneId(9)).is_none());
    assert!(terms(&st).is_empty(), "{:?}", terms(&st));
}

/// `x` on the tree's row (`session.close`) of the spot's agent: closed at once, then the
/// empty slot takes its place.
#[test]
fn closing_the_spots_agent_leaves_the_empty_slot() {
    let mut st = with_agents(&lantern_in_the_spot(false));
    let fx = send(&mut st, 1, Op::SessionClose { q: L.into() });
    assert_eq!(reply_text(&fx), Ok("closed".into()));
    assert_eq!(st.session(sid(L)).unwrap().lifecycle, Lifecycle::Ended);
    let n = committed_then_listed(&fx);
    let fx = feed(&mut st, answer(n, lists(&lantern_in_the_spot(false), true)));
    let (n, chain) = the_chain(&fx);
    assert!(chain[0].starts_with("respawn-pane -k -t %9 "), "{chain:?}");
    let (_, chain) = the_chain(&feed(&mut st, answer(n, vec![Ok(Vec::new())])));
    assert!(chain.contains(&"set-option -p -t %9 @moa_view empty-slot".to_string()));
}

/// With a cockpit, an agent in a tab of its own goes through the queue too: its commit,
/// then a listing, then a plain kill.
#[test]
fn closing_an_agent_outside_the_spot_kills_it_after_a_listing() {
    let mut st = with_agents(&focus_and_tabs());
    let fx = send(&mut st, 1, Op::SessionClose { q: K.into() });
    assert_eq!(reply_text(&fx), Ok("closed".into()));
    let n = committed_then_listed(&fx);
    let (n, chain) = the_chain(&feed(&mut st, answer(n, lists(&focus_and_tabs(), true))));
    assert_eq!(chain, ["kill-pane -t %8"]);
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    assert!(replies(&fx).is_empty() && logs(&fx).is_empty(), "{fx:?}");
}

/// L11: the spot's agent ending by itself (its tag read before its binding goes) puts the
/// session to sleep and builds the current layout again, from a listing, selecting nothing.
#[test]
fn a_spot_whose_agent_ends_refills() {
    let mut st = agents_up(&lantern_in_the_spot(true), true, |snap| {
        snap.meta = vec![(CURRENT_KEY.to_string(), "focus".to_string())];
    });
    let fx = message(&mut st, "moa:hook pane-exited %9");
    assert_eq!(slept(&fx), [sid(L)]);
    let n = the_listing(&fx);
    let mut gone = lantern_in_the_spot(true);
    gone.remove(3);
    let (_, chain) = the_chain(&feed(&mut st, answer(n, lists(&gone, true))));
    assert!(
        chain.iter().any(|l| l.contains("-s %5")),
        "the spare slot joins: {chain:?}"
    );
    assert!(!selected(&chain), "{chain:?}");

    // Kite's agent, in a tab of its own, ending changes no layout.
    let mut st = with_agents(&focus_and_tabs());
    let fx = message(&mut st, "moa:hook pane-exited %8");
    assert_eq!(slept(&fx), [sid(K)]);
    assert!(queries(&fx).is_empty(), "{fx:?}");
}

/// L12: a stopped empty slot in the spot is logged, and left for Repair: no build.
#[test]
fn a_dead_empty_slot_in_the_spot_is_left_for_repair() {
    let mut st = with_agents(&focus_and_tabs());
    let fx = message(&mut st, "moa:hook pane-died %5");
    assert_eq!(
        logs(&fx),
        [(LogLevel::Info, "panel empty-slot in %5 stopped".to_string())]
    );
    assert!(queries(&fx).is_empty(), "{fx:?}");
}

/// R5: right after a show's chain is answered, with no listing in between, a sleep of the
/// session just shown takes it out of the spot by the spot's chain, never a bare kill.
#[test]
fn sleep_right_after_a_show_vacates_the_spot() {
    let mut st = with_agents(&focus_and_tabs());
    let n = the_listing(&focus(&mut st, 1, L));
    let (n, _) = the_chain(&feed(&mut st, answer(n, lists(&focus_and_tabs(), true))));
    feed(&mut st, answer(n, vec![Ok(Vec::new())]));

    let fx = sleep(&mut st, 2, L);
    assert_eq!(slept(&fx), [sid(L)]);
    let n = committed_then_listed(&fx);
    // tmux's listing: Lantern in the spot, the slot parked in `_moa`.
    let (_, chain) = the_chain(&feed(
        &mut st,
        answer(n, lists(&lantern_in_the_spot(true), true)),
    ));
    assert_eq!(chain, ["swap-pane -d -s %5 -t %9", "kill-pane -t %9"]);
}

/// M1: the agent's session tag never landed, and the sleep's commit deleted its binding, so
/// the vacate's listing shows a pane of no one's. The vacate still knows it as its own: a
/// sleep that says `asleep` never leaves the agent running.
#[test]
fn a_sleep_takes_down_its_agent_whose_tag_never_landed() {
    // Lantern in the spot (with a spare slot), then in a tab of its own.
    for (panes, pane) in [(lantern_in_the_spot(true), 3), (focus_and_tabs(), 5)] {
        let mut st = with_agents(&panes);
        let fx = sleep(&mut st, 1, L);
        assert!(
            reply_text(&fx).unwrap().starts_with("asleep: Lantern"),
            "{fx:?}"
        );
        let n = committed_then_listed(&fx);
        let mut untagged = panes.clone();
        untagged[pane] = untagged[pane].replace(&format!(" {L} "), "  ");
        let (_, chain) = the_chain(&feed(&mut st, answer(n, lists(&untagged, true))));
        assert!(
            chain.iter().any(|l| l == "kill-pane -t %9"),
            "{untagged:?}: {chain:?}"
        );
    }
}

/// M5: the respawned empty slot registers between the vacate's two chains, while its tab
/// still reads `agent`: unmanaged then. Once the slot's tags land, moa manages it, at once.
#[test]
fn an_empty_slot_registered_mid_vacate_is_managed_once_tagged() {
    let mut st = with_agents(&lantern_in_the_spot(false));
    let n = committed_then_listed(&sleep(&mut st, 1, L));
    let fx = feed(&mut st, answer(n, lists(&lantern_in_the_spot(false), true)));
    let (n, _) = the_chain(&fx);
    let (n, _) = the_chain(&feed(&mut st, answer(n, vec![Ok(Vec::new())])));
    let fx = send(
        &mut st,
        2,
        Op::UiPanel {
            pane: Some("%9".into()),
            view: Some(View::EmptySlot),
            placed: true,
            once: false,
        },
    );
    let [(_, Ok(done))] = &replies(&fx)[..] else {
        panic!("{fx:?}");
    };
    assert_eq!(done.data["managed"], false);
    let fx = feed(&mut st, answer(n, vec![Ok(Vec::new())]));
    let Some(Effect::Publish(Publish::Model(m))) = fx
        .iter()
        .rfind(|e| matches!(e, Effect::Publish(Publish::Model(_))))
    else {
        panic!("{fx:?}")
    };
    assert_eq!(m.topics[&Topic::Panels]["c1"]["managed"], true);
    assert_eq!(m.topics[&Topic::Panels]["c1"]["view"], "empty-slot");
}

/// L17: a vacate waits behind a build already running. When that build sent the agent home,
/// the vacate kills it plainly; when its pane is gone, it does nothing, and the queue moves
/// on to what waits behind it.
#[test]
fn a_vacate_whose_pane_left_the_spot_just_kills_it() {
    for gone in [false, true] {
        let mut st = with_agents(&lantern_in_the_spot(true));
        let build = the_listing(&apply(&mut st, 1, "cockpit"));
        let fx = sleep(&mut st, 2, L);
        assert!(queries(&fx).is_empty() && !kills_any(&fx), "{fx:?}");
        let fx = feed(
            &mut st,
            answer(build, lists(&lantern_in_the_spot(true), true)),
        );
        let (n, _) = the_chain(&fx);
        let vacate = the_listing(&feed(&mut st, answer(n, vec![Ok(Vec::new())])));
        // A key behind the vacate waits for it.
        assert!(queries(&key(&mut st, "layout-2")).is_empty());
        // The build sent Lantern home, to a tab of its own.
        let mut home = cockpit_built();
        home.push(agent_tab(8, K));
        if !gone {
            home.push(agent_tab(9, L));
        }
        let fx = feed(&mut st, answer(vacate, lists(&home, true)));
        if gone {
            assert!(!kills_any(&fx), "{fx:?}");
            // Nothing to do: the queue is free, and the key's listing goes out.
            the_listing(&fx);
        } else {
            assert_eq!(the_chain(&fx).1, ["kill-pane -t %9"]);
        }
    }
}
