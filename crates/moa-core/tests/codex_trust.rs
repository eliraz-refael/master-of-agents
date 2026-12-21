//! A Codex tab in a folder Codex hasn't a trust entry for shows as needing you: Codex asks,
//! and sends no event while it does. moa reads the account's `config.toml` through
//! `Deps::codex_trust` (never in the core) when the tab is bound, and again every two
//! seconds while the need shows.

mod common;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

use moa_core::UtcMs;
use moa_core::codex::{TRUST_NEED, TRUST_POLL_MS};
use moa_core::config::Config;
use moa_core::effect::{Effect, Input, TimerKey, TmuxIn, TmuxToken, handle_checked};
use moa_core::hook::{HookKind, StartSource};
use moa_core::live::{DisplayState, display_state};
use moa_core::model::{Activity, Lifecycle, SessionId, Trust};
use moa_core::state::{Deps, EventWhat, State};
use moa_core::tmux::notify::Notification;
use moa_testkit::brain::TypicalBrain;

use common::codex::{codex_hook, lantern, open_with, world_with};
use common::*;

const C1: &str = "01b0c000-0000-7000-8000-000000000001";
const WAITING: (DisplayState, &str) = (DisplayState::Waiting, TRUST_NEED);
const NOT_STARTED: (DisplayState, &str) = (DisplayState::Idle, "not started yet");

thread_local! {
    /// What `config.toml` says now, and the folder it was last asked about.
    static SAYS: Cell<Trust> = const { Cell::new(Trust::Unknown) };
    static ASKED: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

fn codex_trust(_store: &Path, root: &Path) -> Trust {
    ASKED.with(|a| *a.borrow_mut() = Some(root.to_path_buf()));
    SAYS.with(Cell::get)
}

/// `config.toml` as Codex would have it now.
fn says(trust: Trust) {
    SAYS.with(|s| s.set(trust));
}

fn asked() -> Option<PathBuf> {
    ASKED.with(|a| a.borrow().clone())
}

/// A brain that reads trust through [`codex_trust`], with a Codex tab opened in `folder`
/// (the typical brain's Lantern when `None`), the pane not yet answered.
fn opened_in(
    account: &str,
    folder: impl Fn(&TypicalBrain) -> PathBuf,
    tweak: impl FnOnce(&mut Deps),
) -> (TypicalBrain, State, SessionId) {
    let (b, mut st) = world_with("acct-a", |d| {
        d.codex_trust = codex_trust;
        tweak(d);
    });
    let fx = send(&b, &mut st, 1, open_with(&folder(&b), Some(account), None));
    let (id, _) = the_open(&fx);
    (b, st, id)
}

/// The pane answer: the tab is bound to its session.
fn bind(b: &TypicalBrain, st: &mut State, id: SessionId) -> Vec<Effect> {
    feed(
        b,
        st,
        TmuxIn::Replies {
            conn: 1,
            token: TmuxToken::Open(id),
            results: vec![Ok(vec!["P %7 4242".into()])],
        },
    )
}

/// A Codex tab opened and bound while `config.toml` says `trust`: its binding's effects.
fn bound(trust: Trust) -> (TypicalBrain, State, SessionId, Vec<Effect>) {
    says(trust);
    let (b, mut st, id) = opened_in("acct-c", lantern, |_| {});
    let fx = bind(&b, &mut st, id);
    (b, st, id, fx)
}

fn shown(b: &TypicalBrain, st: &State, id: SessionId) -> (DisplayState, String) {
    display_state(st.session(id).unwrap(), b.now().wall)
}

fn is(shown: (DisplayState, String), want: (DisplayState, &str)) -> bool {
    shown == (want.0, want.1.to_string())
}

fn needs_you(st: &State) -> usize {
    st.session_events()
        .filter(|e| e.what == EventWhat::NeedsYou)
        .count()
}

fn finished(st: &State) -> usize {
    st.session_events()
        .filter(|e| e.what == EventWhat::Finished)
        .count()
}

/// The trust timer fires `ms` after the brain's now.
fn fires(b: &TypicalBrain, st: &mut State, ms: i64) -> Vec<Effect> {
    handle_checked(
        st,
        Input::Timer(TimerKey::Trust),
        at(UtcMs(b.now().wall.0 + ms)),
    )
}

fn set_at(fx: &[Effect]) -> Vec<UtcMs> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::SetTimer {
                key: TimerKey::Trust,
                at,
            } => Some(*at),
            _ => None,
        })
        .collect()
}

#[test]
fn an_untrusted_folder_needs_you_once_bound_with_a_toast() {
    says(Trust::NoEntry);
    let (b, mut st, id) = opened_in("acct-c", lantern, |_| {});
    assert!(is(shown(&b, &st, id), NOT_STARTED));
    assert_eq!(asked(), None, "open reads nothing: the tab isn't there yet");

    let fx = bind(&b, &mut st, id);
    assert!(is(shown(&b, &st, id), WAITING));
    assert_eq!(st.session(id).unwrap().activity, Activity::NeedsPermission);
    assert_eq!(needs_you(&st), 1);
    assert_eq!(st.conversations_of(id).count(), 0);
    assert_eq!(set_at(&fx), [UtcMs(b.now().wall.0 + TRUST_POLL_MS)]);
}

#[test]
fn a_trusted_folder_or_an_unreadable_config_reads_not_started_yet() {
    for trust in [Trust::Trusted, Trust::Unknown] {
        let (b, st, id, fx) = bound(trust);
        assert!(is(shown(&b, &st, id), NOT_STARTED), "{trust:?}");
        assert_eq!(needs_you(&st), 0, "{trust:?}");
        assert!(set_at(&fx).is_empty(), "{trust:?}: {fx:?}");
    }
}

#[test]
fn the_root_is_the_main_checkout_for_a_worktree() {
    says(Trust::Trusted);
    // A recognisable spelling, so the root is shown to go through `Deps::canonical`.
    fn spelled(p: &Path) -> PathBuf {
        PathBuf::from(format!("/spelled{}", p.display()))
    }
    let in_lantern = |d: &mut Deps| {
        d.is_dir = |p| p.ends_with("private/lantern/.git");
        d.canonical = spelled;
    };
    let worktree = |b: &TypicalBrain| lantern(b).join(".claude/worktrees/x");
    let (b, mut st, id) = opened_in("acct-c", worktree, in_lantern);
    bind(&b, &mut st, id);
    assert_eq!(asked(), Some(spelled(&lantern(&b))));

    let outside = |d: &mut Deps| {
        d.is_dir = |_| false;
        d.canonical = spelled;
    };
    let (b, mut st, id) = opened_in("acct-c", worktree, outside);
    bind(&b, &mut st, id);
    assert_eq!(asked(), Some(spelled(&worktree(&b))));
}

#[test]
fn once_codex_writes_the_entry_the_need_turns_into_not_started_yet() {
    let (b, mut st, id, _) = bound(Trust::NoEntry);
    says(Trust::Trusted);
    let fx = fires(&b, &mut st, TRUST_POLL_MS);
    assert!(is(shown(&b, &st, id), NOT_STARTED));
    assert_eq!(finished(&st), 0);
    assert_eq!(timers(&fx, TimerKey::Trust).len(), 1);
    assert!(
        matches!(timers(&fx, TimerKey::Trust)[0], Effect::CancelTimer(_)),
        "{fx:?}"
    );
}

#[test]
fn while_the_entry_is_missing_the_timer_reads_again() {
    let (b, mut st, id, _) = bound(Trust::NoEntry);
    let fx = fires(&b, &mut st, TRUST_POLL_MS);
    assert!(is(shown(&b, &st, id), WAITING));
    assert_eq!(set_at(&fx), [UtcMs(b.now().wall.0 + 2 * TRUST_POLL_MS)]);
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::Persist(_) | Effect::Log(_))),
        "a tick that changes nothing commits and logs nothing: {fx:?}"
    );
    assert_eq!(needs_you(&st), 1);
}

#[test]
fn an_input_that_isnt_the_timer_reads_nothing_and_keeps_the_timer() {
    let (b, mut st, id, _) = bound(Trust::NoEntry);
    says(Trust::Trusted);
    ASKED.with(|a| *a.borrow_mut() = None);
    let fx = handle_checked(&mut st, Input::ZoneChanged, at(UtcMs(b.now().wall.0 + 500)));
    assert_eq!(asked(), None);
    assert!(timers(&fx, TimerKey::Trust).is_empty(), "{fx:?}");
    assert!(is(shown(&b, &st, id), WAITING));
}

#[test]
fn a_need_whose_account_is_gone_clears_when_the_timer_fires() {
    let (b, mut st, id, _) = bound(Trust::NoEntry);
    let without = common::codex::TOML.replace(
        "[accounts.acct-c]\nkind = \"codex\"\nstore = \"~/.codex-c\"\nlauncher = \"/opt/codex\"\n",
        "",
    );
    let config = Config::from_file_text(Some(&without), &b.home, |p| p.to_path_buf()).unwrap();
    handle_checked(&mut st, Input::Config(Ok(config)), b.now());
    assert!(is(shown(&b, &st, id), WAITING));
    let fx = fires(&b, &mut st, TRUST_POLL_MS);
    assert!(is(shown(&b, &st, id), NOT_STARTED));
    assert_eq!(finished(&st), 0);
    assert!(
        matches!(timers(&fx, TimerKey::Trust)[..], [Effect::CancelTimer(_)]),
        "{fx:?}"
    );
}

fn started() -> HookKind {
    HookKind::SessionStarted {
        source: StartSource::Startup,
    }
}

#[test]
fn the_first_event_clears_the_need_quietly() {
    let (b, mut st, id, _) = bound(Trust::NoEntry);
    let fx = handle_checked(
        &mut st,
        codex_hook(&b, id, C1, 1, 3000, started()),
        at(UtcMs(b.now().wall.0 + 3000)),
    );
    let s = st.session(id).unwrap();
    assert_eq!(s.activity, Activity::Idle);
    assert_eq!(finished(&st), 0);
    assert!(
        matches!(timers(&fx, TimerKey::Trust)[..], [Effect::CancelTimer(_)]),
        "{fx:?}"
    );

    let (b, mut st, id, _) = bound(Trust::NoEntry);
    let prompted = HookKind::Prompted {
        turn: "t1".into(),
        prompt: "tidy the notes".into(),
    };
    handle_checked(
        &mut st,
        codex_hook(&b, id, C1, 1, 3000, prompted),
        at(UtcMs(b.now().wall.0 + 3000)),
    );
    assert_eq!(st.session(id).unwrap().activity, Activity::Working);
    assert_eq!(finished(&st), 0);
}

#[test]
fn the_tabs_end_leaves_it_asleep() {
    let (b, mut st, id, _) = bound(Trust::NoEntry);
    let gone = Notification::Message("moa:hook pane-exited %7".into());
    let fx = feed(&b, &mut st, TmuxIn::Notification(gone));
    let s = st.session(id).unwrap();
    assert_eq!(s.lifecycle, Lifecycle::Ended);
    assert!(s.asleep_at.is_some());
    assert!(
        matches!(timers(&fx, TimerKey::Trust)[..], [Effect::CancelTimer(_)]),
        "{fx:?}"
    );
}

#[test]
fn nothing_is_read_for_claude() {
    let (b, mut st) = world_with("acct-a", |d| {
        d.codex_trust = |_, _| panic!("Claude's session reads no Codex config");
    });
    let fx = send(
        &b,
        &mut st,
        1,
        open_with(&lantern(&b), Some("acct-a"), None),
    );
    let (id, _) = the_open(&fx);
    let fx = bind(&b, &mut st, id);
    assert!(set_at(&fx).is_empty());
    assert_eq!(needs_you(&st), 0);
}
