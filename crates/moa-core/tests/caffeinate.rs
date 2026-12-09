//! The keep-awake switch's decisions: when moa asks, turns it on, lets it go, and what a hand
//! on the switch does. Pure: every input comes through the arguments.

use std::path::Path;

use moa_core::UtcMs;
use moa_core::caffeinate::{
    Caffeinate, CaffeinateConfig, CaffeinateMode, CaffeinateView, Do, Hand, Shared, TOAST_ASK,
    TOAST_AUTO, TOAST_OFF, UNAVAILABLE,
};
use moa_core::config::Config;

const IDLE: i64 = 600_000;

fn cfg(mode: CaffeinateMode) -> CaffeinateConfig {
    CaffeinateConfig {
        mode,
        idle_ms: IDLE,
    }
}

fn at(ms: i64) -> UtcMs {
    UtcMs(1_000_000 + ms)
}

/// The switch can work here; nothing else is on.
fn here() -> Shared {
    Shared {
        available: true,
        ..Shared::default()
    }
}

fn on() -> Shared {
    Shared { on: true, ..here() }
}

/// A fresh decider that has seen the shared folder once, holding nothing yet.
fn fresh(s: Shared, c: &CaffeinateConfig) -> Caffeinate {
    let mut k = Caffeinate::default();
    k.shared(s, c, at(0));
    k
}

#[test]
fn ask_asks_once_when_work_starts() {
    let c = cfg(CaffeinateMode::Ask);
    let mut k = Caffeinate::default();
    assert_eq!(k.shared(here(), &c, at(0)), vec![]);
    assert_eq!(
        k.local(true, &c, at(1)),
        vec![Do::WriteBusy, Do::WriteAsked, Do::Toast(TOAST_ASK)]
    );
    assert_eq!(
        k.view(),
        CaffeinateView {
            on: false,
            asking: true,
            available: true
        }
    );
    // Another brain joining the work doesn't ask again.
    let others = Shared {
        others_busy: true,
        ..here()
    };
    assert_eq!(k.shared(others.clone(), &c, at(2)), vec![]);
    // Nor does this brain stopping and starting while the other still works.
    assert_eq!(k.local(false, &c, at(3)), vec![Do::RemoveBusy]);
    assert_eq!(k.local(true, &c, at(4)), vec![Do::WriteBusy]);
    assert!(k.view().asking);
}

#[test]
fn auto_turns_on_when_work_starts() {
    let c = cfg(CaffeinateMode::Auto);
    let mut k = fresh(here(), &c);
    assert_eq!(
        k.local(true, &c, at(1)),
        vec![Do::WriteBusy, Do::WriteOn, Do::Toast(TOAST_AUTO), Do::Hold]
    );
    assert!(k.view().on);
    assert!(!k.view().asking);
    // The folder catching up says nothing new.
    assert_eq!(k.shared(on(), &c, at(2)), vec![]);

    // Already on: work starting only marks this brain busy (and stops the leftover's
    // countdown).
    let mut k = fresh(on(), &c);
    assert_eq!(
        k.local(true, &c, at(1)),
        vec![Do::WriteBusy, Do::CancelIdle]
    );
}

#[test]
fn off_never_asks_or_turns_on() {
    let c = cfg(CaffeinateMode::Off);
    let mut k = fresh(here(), &c);
    assert_eq!(k.local(true, &c, at(1)), vec![Do::WriteBusy]);
    assert_eq!(
        k.view(),
        CaffeinateView {
            on: false,
            asking: false,
            available: true
        }
    );
    assert_eq!(
        k.local(false, &c, at(2)),
        vec![Do::RemoveBusy, Do::ArmIdle(at(2 + IDLE))]
    );

    // Switched on by hand, it still goes off once the work has been idle a while.
    let mut k = Caffeinate::default();
    assert_eq!(
        k.shared(on(), &c, at(0)),
        vec![Do::ArmIdle(at(IDLE)), Do::Hold]
    );
    assert_eq!(
        k.local(true, &c, at(1)),
        vec![Do::WriteBusy, Do::CancelIdle]
    );
    assert_eq!(
        k.local(false, &c, at(2)),
        vec![Do::RemoveBusy, Do::ArmIdle(at(2 + IDLE))]
    );
    assert_eq!(
        k.idle_due(&c, at(2 + IDLE)),
        vec![
            Do::RemoveOn,
            Do::Toast(TOAST_OFF),
            Do::RemoveDeclined,
            Do::RemoveAsked,
            Do::Release
        ]
    );
}

#[test]
fn an_answer_elsewhere_clears_the_question() {
    let c = cfg(CaffeinateMode::Ask);

    // Another brain said keep awake.
    let mut k = fresh(here(), &c);
    k.local(true, &c, at(1));
    assert!(k.view().asking);
    assert_eq!(k.shared(on(), &c, at(2)), vec![Do::Hold]);
    assert!(!k.view().asking);

    // Another brain said not now: the question goes and doesn't come back this stretch.
    let mut k = fresh(here(), &c);
    k.local(true, &c, at(1));
    let declined = Shared {
        declined: true,
        ..here()
    };
    assert_eq!(k.shared(declined, &c, at(2)), vec![]);
    assert!(!k.view().asking);
    k.local(false, &c, at(3));
    assert_eq!(
        k.local(true, &c, at(4)),
        vec![Do::WriteBusy, Do::CancelIdle]
    );
    assert!(!k.view().asking);
}

#[test]
fn declined_holds_until_the_stretch_ends() {
    let c = cfg(CaffeinateMode::Ask);
    let mut k = fresh(here(), &c);
    k.local(true, &c, at(1));
    assert_eq!(k.by_hand(Hand::No, &c, at(2)), Ok(vec![Do::WriteDeclined]));
    assert!(!k.view().asking);
    assert_eq!(
        k.local(false, &c, at(3)),
        vec![Do::RemoveBusy, Do::ArmIdle(at(3 + IDLE))]
    );
    // Work again within the stretch: no question.
    assert_eq!(
        k.local(true, &c, at(4)),
        vec![Do::WriteBusy, Do::CancelIdle]
    );
    assert_eq!(
        k.local(false, &c, at(5)),
        vec![Do::RemoveBusy, Do::ArmIdle(at(5 + IDLE))]
    );
    // The stretch ends: the "not now" goes with it.
    assert_eq!(
        k.idle_due(&c, at(5 + IDLE)),
        vec![Do::RemoveDeclined, Do::RemoveAsked]
    );
    // The next stretch asks again.
    assert_eq!(
        k.local(true, &c, at(6 + IDLE)),
        vec![Do::WriteBusy, Do::WriteAsked, Do::Toast(TOAST_ASK)]
    );
}

/// "Not now" while the switch is on is off for this stretch: the switch goes, and the
/// stretch asks nothing more.
#[test]
fn no_while_on_turns_it_off_for_the_stretch() {
    let c = cfg(CaffeinateMode::Ask);
    let mut k = fresh(here(), &c);
    k.local(true, &c, at(1));
    k.by_hand(Hand::On, &c, at(2)).unwrap();
    assert!(k.view().on);
    assert_eq!(
        k.by_hand(Hand::No, &c, at(3)),
        Ok(vec![Do::RemoveOn, Do::WriteDeclined, Do::Release])
    );
    assert_eq!(
        k.view(),
        CaffeinateView {
            on: false,
            asking: false,
            available: true
        }
    );
    // Work stops and starts again within the stretch: no question.
    k.local(false, &c, at(4));
    assert_eq!(
        k.local(true, &c, at(5)),
        vec![Do::WriteBusy, Do::CancelIdle]
    );
    assert!(!k.view().asking);
}

/// "Not now" while nothing works is only off: no `declined` is left behind for a stretch that
/// hasn't started, so the next one asks.
#[test]
fn no_while_idle_does_not_silence_the_next_stretch() {
    let c = cfg(CaffeinateMode::Ask);
    let mut k = fresh(here(), &c);
    k.by_hand(Hand::On, &c, at(1)).unwrap();
    assert_eq!(
        k.by_hand(Hand::No, &c, at(2)),
        Ok(vec![Do::RemoveOn, Do::Release])
    );
    assert!(!k.view().on);
    // Off already and nothing working: nothing to do.
    assert_eq!(k.by_hand(Hand::No, &c, at(3)), Ok(vec![]));
    assert_eq!(
        k.local(true, &c, at(4)),
        vec![Do::WriteBusy, Do::WriteAsked, Do::Toast(TOAST_ASK)]
    );
}

#[test]
fn idle_minutes_after_the_last_work_turns_it_off() {
    let c = cfg(CaffeinateMode::Auto);
    let mut k = fresh(here(), &c);
    k.local(true, &c, at(1));
    assert_eq!(
        k.local(false, &c, at(2)),
        vec![Do::RemoveBusy, Do::ArmIdle(at(2 + IDLE))]
    );
    // Early: not yet, and the deadline stands.
    assert_eq!(
        k.idle_due(&c, at(1 + IDLE)),
        vec![Do::ArmIdle(at(2 + IDLE))]
    );
    assert!(k.view().on);
    assert_eq!(
        k.idle_due(&c, at(2 + IDLE)),
        vec![
            Do::RemoveOn,
            Do::Toast(TOAST_OFF),
            Do::RemoveDeclined,
            Do::RemoveAsked,
            Do::Release
        ]
    );
    assert!(!k.view().on);
    // Nothing more is due.
    assert_eq!(k.idle_due(&c, at(3 + IDLE)), vec![]);
    // The next stretch turns it on again.
    assert_eq!(
        k.local(true, &c, at(4 + IDLE)),
        vec![Do::WriteBusy, Do::WriteOn, Do::Toast(TOAST_AUTO), Do::Hold]
    );
}

#[test]
fn flapping_within_idle_minutes_keeps_it_on() {
    let c = cfg(CaffeinateMode::Auto);
    let mut k = fresh(here(), &c);
    k.local(true, &c, at(1));
    assert_eq!(
        k.local(false, &c, at(2)),
        vec![Do::RemoveBusy, Do::ArmIdle(at(2 + IDLE))]
    );
    // Back to work halfway: no toast, nothing turned on again.
    assert_eq!(
        k.local(true, &c, at(2 + IDLE / 2)),
        vec![Do::WriteBusy, Do::CancelIdle]
    );
    let last = 3 + IDLE / 2;
    assert_eq!(
        k.local(false, &c, at(last)),
        vec![Do::RemoveBusy, Do::ArmIdle(at(last + IDLE))]
    );
    // The first deadline passing is no reason to stop: the countdown started again.
    assert_eq!(
        k.idle_due(&c, at(2 + IDLE)),
        vec![Do::ArmIdle(at(last + IDLE))]
    );
    assert!(k.view().on);
    assert_eq!(
        k.idle_due(&c, at(last + IDLE)),
        vec![
            Do::RemoveOn,
            Do::Toast(TOAST_OFF),
            Do::RemoveDeclined,
            Do::RemoveAsked,
            Do::Release
        ]
    );

    // In ask, an unanswered question isn't asked again while the work flaps.
    let c = cfg(CaffeinateMode::Ask);
    let mut k = fresh(here(), &c);
    assert_eq!(
        k.local(true, &c, at(1)),
        vec![Do::WriteBusy, Do::WriteAsked, Do::Toast(TOAST_ASK)]
    );
    k.local(false, &c, at(2));
    assert_eq!(
        k.local(true, &c, at(3)),
        vec![Do::WriteBusy, Do::CancelIdle]
    );
    assert!(k.view().asking);
    // Unanswered, the stretch's end is a "not now": the question goes.
    k.local(false, &c, at(4));
    assert_eq!(
        k.idle_due(&c, at(4 + IDLE)),
        vec![Do::RemoveDeclined, Do::RemoveAsked]
    );
    assert!(!k.view().asking);
}

#[test]
fn on_by_hand_while_idle_waits_for_work_to_end() {
    let c = cfg(CaffeinateMode::Ask);
    let mut k = fresh(here(), &c);
    assert_eq!(
        k.by_hand(Hand::On, &c, at(1)),
        Ok(vec![
            Do::WriteOnByHand,
            Do::RemoveDeclined,
            Do::RemoveAsked,
            Do::Hold
        ])
    );
    assert!(k.view().on);
    // Nothing has worked yet, so nothing counts down.
    assert_eq!(k.idle_due(&c, at(1 + IDLE)), vec![]);
    // Work starts: it's on already, so no question; the by-hand marker goes.
    assert_eq!(
        k.local(true, &c, at(2 + IDLE)),
        vec![Do::WriteBusy, Do::WriteOn]
    );
    let end = 3 + IDLE;
    assert_eq!(
        k.local(false, &c, at(end)),
        vec![Do::RemoveBusy, Do::ArmIdle(at(end + IDLE))]
    );
    assert_eq!(
        k.idle_due(&c, at(end + IDLE)),
        vec![
            Do::RemoveOn,
            Do::Toast(TOAST_OFF),
            Do::RemoveDeclined,
            Do::RemoveAsked,
            Do::Release
        ]
    );

    // On by hand while the last stretch's countdown runs: the countdown stops, and it
    // waits for the next stretch to end.
    let mut k = fresh(here(), &c);
    k.local(true, &c, at(1));
    k.local(false, &c, at(2));
    assert_eq!(
        k.by_hand(Hand::On, &c, at(3)),
        Ok(vec![
            Do::CancelIdle,
            Do::WriteOnByHand,
            Do::RemoveDeclined,
            Do::RemoveAsked,
            Do::Hold
        ])
    );
    assert!(!k.view().asking);
    assert_eq!(k.idle_due(&c, at(2 + IDLE)), vec![]);
    assert!(k.view().on);
}

#[test]
fn off_by_hand_during_work_is_not_now() {
    let c = cfg(CaffeinateMode::Auto);
    let mut k = fresh(here(), &c);
    k.local(true, &c, at(1));
    assert_eq!(
        k.by_hand(Hand::Off, &c, at(2)),
        Ok(vec![Do::RemoveOn, Do::WriteDeclined, Do::Release])
    );
    assert!(!k.view().on);
    // Within the stretch, auto doesn't turn it back on.
    k.local(false, &c, at(3));
    assert_eq!(
        k.local(true, &c, at(4)),
        vec![Do::WriteBusy, Do::CancelIdle]
    );

    // Toggle is Off when on, On when off.
    let mut k = fresh(here(), &c);
    k.local(true, &c, at(1));
    assert_eq!(
        k.by_hand(Hand::Toggle, &c, at(2)),
        Ok(vec![Do::RemoveOn, Do::WriteDeclined, Do::Release])
    );
    assert_eq!(
        k.by_hand(Hand::Toggle, &c, at(3)),
        Ok(vec![Do::WriteOn, Do::RemoveDeclined, Do::Hold])
    );

    // Off while nothing works is just off.
    let mut k = fresh(on(), &c);
    assert_eq!(
        k.by_hand(Hand::Off, &c, at(1)),
        Ok(vec![Do::RemoveOn, Do::Release])
    );
}

#[test]
fn unavailable_never_asks_and_refuses_on() {
    let none = Shared::default();
    for mode in [CaffeinateMode::Ask, CaffeinateMode::Auto] {
        let c = cfg(mode);
        let mut k = fresh(none.clone(), &c);
        assert_eq!(k.local(true, &c, at(1)), vec![Do::WriteBusy]);
        assert_eq!(
            k.view(),
            CaffeinateView {
                on: false,
                asking: false,
                available: false
            }
        );
        assert_eq!(k.by_hand(Hand::On, &c, at(2)), Err(UNAVAILABLE));
        assert_eq!(k.by_hand(Hand::Toggle, &c, at(2)), Err(UNAVAILABLE));
        assert!(!k.view().on);
    }
    // A stray `on` holds nothing here, and counts down all the same.
    let c = cfg(CaffeinateMode::Ask);
    let mut k = Caffeinate::default();
    let stray = Shared {
        on: true,
        ..Shared::default()
    };
    assert_eq!(k.shared(stray, &c, at(0)), vec![Do::ArmIdle(at(IDLE))]);
    assert_eq!(UNAVAILABLE, "can't keep this machine awake here");
}

#[test]
fn another_brain_busy_keeps_it_on() {
    let c = cfg(CaffeinateMode::Auto);
    let mut k = fresh(on(), &c);
    let others = Shared {
        others_busy: true,
        ..on()
    };
    assert_eq!(k.shared(others.clone(), &c, at(1)), vec![Do::CancelIdle]);
    assert_eq!(k.local(true, &c, at(2)), vec![Do::WriteBusy]);
    // This brain is done; the other still works: no countdown.
    assert_eq!(k.local(false, &c, at(3)), vec![Do::RemoveBusy]);
    assert_eq!(k.idle_due(&c, at(3 + IDLE)), vec![]);
    assert!(k.view().on);
    // The other brain stops (or its daemon died, so its busy file counts as absent).
    let t = 4 + IDLE;
    assert_eq!(k.shared(on(), &c, at(t)), vec![Do::ArmIdle(at(t + IDLE))]);
    assert_eq!(
        k.idle_due(&c, at(t + IDLE)),
        vec![
            Do::RemoveOn,
            Do::Toast(TOAST_OFF),
            Do::RemoveDeclined,
            Do::RemoveAsked,
            Do::Release
        ]
    );

    // Work starting in another brain is work starting here too.
    let mut k = fresh(here(), &c);
    let others = Shared {
        others_busy: true,
        ..here()
    };
    assert_eq!(
        k.shared(others, &c, at(1)),
        vec![Do::WriteOn, Do::Toast(TOAST_AUTO), Do::Hold]
    );
}

#[test]
fn hold_and_release_follow_on() {
    let c = cfg(CaffeinateMode::Off);
    let mut k = Caffeinate::default();
    assert_eq!(k.shared(here(), &c, at(0)), vec![]);
    assert_eq!(k.shared(on(), &c, at(1)), vec![Do::Hold]);
    assert_eq!(k.shared(on(), &c, at(2)), vec![]);
    let gone = Shared {
        available: false,
        ..on()
    };
    assert_eq!(k.shared(gone, &c, at(3)), vec![Do::Release]);
    assert_eq!(k.shared(on(), &c, at(4)), vec![Do::Hold]);
    assert_eq!(k.shared(here(), &c, at(5)), vec![Do::Release]);
}

fn parse(text: &str) -> Result<CaffeinateConfig, String> {
    Config::parse(text, Path::new("/h"))
        .map(|c| c.caffeinate)
        .map_err(|e| e.0)
}

#[test]
fn caffeinate_defaults_to_ask_10() {
    let ask10 = CaffeinateConfig {
        mode: CaffeinateMode::Ask,
        idle_ms: 600_000,
    };
    assert_eq!(parse(""), Ok(ask10));
    assert_eq!(parse("[caffeinate]\n"), Ok(ask10));
    assert_eq!(CaffeinateConfig::default(), ask10);
    assert_eq!(
        parse("[caffeinate]\nmode = \"auto\"\nidle_minutes = 3\n"),
        Ok(CaffeinateConfig {
            mode: CaffeinateMode::Auto,
            idle_ms: 180_000
        })
    );
    assert_eq!(
        parse("[caffeinate]\nmode = \"off\"\nidle_minutes = 1\n"),
        Ok(CaffeinateConfig {
            mode: CaffeinateMode::Off,
            idle_ms: 60_000
        })
    );
}

#[test]
fn a_bad_mode_names_the_key() {
    let mode = r#"moa.toml: mode in [caffeinate] must be "ask", "auto" or "off""#;
    for bad in [r#""sometimes""#, r#""Ask""#, "1", "true"] {
        assert_eq!(
            parse(&format!("[caffeinate]\nmode = {bad}\n")),
            Err(mode.to_string()),
            "{bad}"
        );
    }
    let idle =
        "moa.toml: idle_minutes in [caffeinate] must be a whole number of minutes, 1 or more";
    for bad in ["0", "-1", "1.5", r#""10""#] {
        assert_eq!(
            parse(&format!("[caffeinate]\nidle_minutes = {bad}\n")),
            Err(idle.to_string()),
            "{bad}"
        );
    }
    // A misspelt table is caught, not skipped.
    assert!(
        parse("[cafeinate]\nmode = \"auto\"\n")
            .unwrap_err()
            .contains("did you mean [caffeinate]?")
    );
}

#[test]
fn a_leftover_on_at_start_counts_down() {
    // A crash, reboot or quit left `on` behind: the first read counts it down.
    let c = cfg(CaffeinateMode::Ask);
    let mut k = Caffeinate::default();
    assert_eq!(
        k.shared(on(), &c, at(0)),
        vec![Do::ArmIdle(at(IDLE)), Do::Hold]
    );
    assert!(!k.view().asking);
    assert_eq!(
        k.idle_due(&c, at(IDLE)),
        vec![
            Do::RemoveOn,
            Do::Toast(TOAST_OFF),
            Do::RemoveDeclined,
            Do::RemoveAsked,
            Do::Release
        ]
    );
    // Only the first read: an `on` that shows up later, while nothing works, holds until the
    // next stretch of work has ended.
    let mut k = fresh(here(), &c);
    assert_eq!(k.shared(on(), &c, at(1)), vec![Do::Hold]);
    assert_eq!(k.idle_due(&c, at(1 + IDLE)), vec![]);
    // With work under way at start, the stretch is still running: no countdown.
    let mut k = Caffeinate::default();
    let busy = Shared {
        others_busy: true,
        ..on()
    };
    assert_eq!(k.shared(busy, &c, at(0)), vec![Do::Hold]);
    assert_eq!(k.idle_due(&c, at(IDLE)), vec![]);
}

#[test]
fn losing_the_program_withdraws_the_question() {
    let c = cfg(CaffeinateMode::Ask);
    let mut k = fresh(here(), &c);
    k.local(true, &c, at(1));
    assert!(k.view().asking);
    assert_eq!(k.shared(Shared::default(), &c, at(2)), vec![]);
    assert_eq!(
        k.view(),
        CaffeinateView {
            on: false,
            asking: false,
            available: false
        }
    );
    // It coming back mid-stretch doesn't ask again.
    assert_eq!(k.shared(here(), &c, at(3)), vec![]);
    assert!(!k.view().asking);
}

/// The `on` a hand writes while nothing works, carrying the by-hand marker.
fn on_by_hand() -> Shared {
    Shared {
        on_by_hand: true,
        ..on()
    }
}

/// On by hand while nothing works holds until the next stretch of work has ended, in every
/// brain: one still counting down from the last stretch stops its countdown.
#[test]
fn on_by_hand_holds_in_every_brain() {
    let c = cfg(CaffeinateMode::Ask);
    // B's stretch of work has ended: it counts down.
    let mut b = fresh(here(), &c);
    b.local(true, &c, at(1));
    assert_eq!(
        b.local(false, &c, at(2)),
        vec![Do::RemoveBusy, Do::ArmIdle(at(2 + IDLE))]
    );
    // A, where nothing works either, switches it on by hand: `on` carries the marker.
    let mut a = fresh(here(), &c);
    assert_eq!(
        a.by_hand(Hand::On, &c, at(3)),
        Ok(vec![
            Do::WriteOnByHand,
            Do::RemoveDeclined,
            Do::RemoveAsked,
            Do::Hold
        ])
    );
    // B reads it: its countdown stops, and its deadline removes nothing.
    assert_eq!(
        b.shared(on_by_hand(), &c, at(4)),
        vec![Do::CancelIdle, Do::Hold]
    );
    assert_eq!(b.idle_due(&c, at(2 + IDLE)), vec![]);
    assert!(b.view().on);
    // Work starts in B: the marker goes, and `on` is the stretch's like any other.
    assert_eq!(b.local(true, &c, at(5)), vec![Do::WriteBusy, Do::WriteOn]);
    let busy = Shared {
        others_busy: true,
        ..on()
    };
    assert_eq!(a.shared(busy, &c, at(6)), vec![]);
    // Once the stretch has ended, both count down as usual.
    assert_eq!(
        b.local(false, &c, at(7)),
        vec![Do::RemoveBusy, Do::ArmIdle(at(7 + IDLE))]
    );
    assert_eq!(a.shared(on(), &c, at(8)), vec![Do::ArmIdle(at(8 + IDLE))]);
    assert_eq!(
        b.idle_due(&c, at(7 + IDLE)),
        vec![
            Do::RemoveOn,
            Do::Toast(TOAST_OFF),
            Do::RemoveDeclined,
            Do::RemoveAsked,
            Do::Release
        ]
    );
}

/// A marked `on` found at start while nothing works isn't left over from a stretch: it
/// waits for work to start and end, then counts down.
#[test]
fn a_marked_leftover_on_waits_for_a_stretch() {
    let c = cfg(CaffeinateMode::Ask);
    let mut k = Caffeinate::default();
    assert_eq!(k.shared(on_by_hand(), &c, at(0)), vec![Do::Hold]);
    assert_eq!(k.idle_due(&c, at(IDLE)), vec![]);
    assert!(k.view().on);
    // Read again, still marked and nothing working: still nothing counts down.
    assert_eq!(k.shared(on_by_hand(), &c, at(1 + IDLE)), vec![]);
    assert_eq!(
        k.local(true, &c, at(2 + IDLE)),
        vec![Do::WriteBusy, Do::WriteOn]
    );
    let end = 3 + IDLE;
    assert_eq!(
        k.local(false, &c, at(end)),
        vec![Do::RemoveBusy, Do::ArmIdle(at(end + IDLE))]
    );
    // The folder catching up (unmarked now) changes nothing.
    assert_eq!(k.shared(on(), &c, at(end + 1)), vec![]);
    assert_eq!(
        k.idle_due(&c, at(end + IDLE)),
        vec![
            Do::RemoveOn,
            Do::Toast(TOAST_OFF),
            Do::RemoveDeclined,
            Do::RemoveAsked,
            Do::Release
        ]
    );
}

/// Two brains in `ask` whose work starts in one stretch: both show the question, but only
/// the first to ask toasts.
#[test]
fn two_brains_toast_once() {
    let c = cfg(CaffeinateMode::Ask);
    let mut a = fresh(here(), &c);
    let mut b = fresh(here(), &c);
    assert_eq!(
        a.local(true, &c, at(1)),
        vec![Do::WriteBusy, Do::WriteAsked, Do::Toast(TOAST_ASK)]
    );
    // B hears A at work, and that A has asked: it shows the question without a toast.
    let folder = Shared {
        others_busy: true,
        asked: true,
        ..here()
    };
    assert_eq!(b.shared(folder.clone(), &c, at(2)), vec![]);
    assert!(b.view().asking);
    assert_eq!(b.local(true, &c, at(3)), vec![Do::WriteBusy]);
    // The same when B's own work is what it hears first.
    let mut b = fresh(here(), &c);
    let asked = Shared {
        asked: true,
        ..here()
    };
    assert_eq!(b.shared(asked.clone(), &c, at(2)), vec![]);
    assert_eq!(b.local(true, &c, at(3)), vec![Do::WriteBusy]);
    assert!(b.view().asking);
    // The stretch's end takes `asked` with `declined`; the next stretch toasts again.
    b.local(false, &c, at(4));
    assert_eq!(
        b.idle_due(&c, at(4 + IDLE)),
        vec![Do::RemoveDeclined, Do::RemoveAsked]
    );
    assert_eq!(
        b.local(true, &c, at(5 + IDLE)),
        vec![Do::WriteBusy, Do::WriteAsked, Do::Toast(TOAST_ASK)]
    );
}

/// An `asked` or `declined` found at start while nothing works is left over from a stretch
/// too: it counts down, so it can't silence the next stretch.
#[test]
fn a_leftover_asked_counts_down() {
    let c = cfg(CaffeinateMode::Ask);
    for left in [
        Shared {
            asked: true,
            ..here()
        },
        Shared {
            declined: true,
            ..here()
        },
    ] {
        let mut k = Caffeinate::default();
        assert_eq!(
            k.shared(left.clone(), &c, at(0)),
            vec![Do::ArmIdle(at(IDLE))],
            "{left:?}"
        );
        assert_eq!(
            k.idle_due(&c, at(IDLE)),
            vec![Do::RemoveDeclined, Do::RemoveAsked]
        );
    }
}
