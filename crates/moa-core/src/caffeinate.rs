//! The machine-wide keep-awake switch's decisions. Every brain shares one switch, kept in a
//! small folder under moa's state dir: `on` (holding `hand` when switched on by hand while
//! nothing worked), `declined` ("not now" for this stretch of work), `asked` (a brain has
//! toasted the question this stretch) and a `busy/<brain>` file per brain with working
//! agents. Each brain's daemon reads the folder into a [`Shared`], feeds it and its own busy
//! state here, and carries out the [`Do`]s that come back. Pure: no IO and no clock reads.
//!
//! A *stretch of work* runs from the moment any brain starts working until every brain has
//! been idle for `idle_minutes`. moa asks (or in `auto` turns the switch on) once at its start,
//! and turns the switch off at its end. An `on` by hand while nothing works holds until the
//! next stretch has ended: its marker stops every brain's countdown until work starts, and
//! goes once it has.
//!
//! [`run`] and [`by_hand`] are the core's side: they feed [`Caffeinate`] after every input and
//! turn what it says into effects.

use serde::{Deserialize, Serialize};

use crate::central::Phase;
pub use crate::config::{CaffeinateConfig, CaffeinateMode};
use crate::effect::{CaffeinateFile, Effect, TimerKey, rearm};
use crate::live::{DisplayState, display_state};
use crate::op::{Done, OpError};
use crate::publish::Topic;
use crate::state::State;
use crate::tmux::toast;
use crate::{Now, UtcMs};

/// The toast when work starts in `ask`. The toast's frame adds where to answer (`Ctrl-a i`).
pub const TOAST_ASK: &str = "agents are working: keep the machine awake?";
/// The toast when `auto` turns the switch on.
pub const TOAST_AUTO: &str = "keeping the machine awake while agents work";
/// The toast when the switch turns off after the work.
pub const TOAST_OFF: &str = "agents are idle: the machine may sleep again";
/// Why the switch can't be turned on: no keep-awake program here.
pub const UNAVAILABLE: &str = "can't keep this machine awake here";
/// What `/caffeinate` and `moactl caffeinate` say to a word that isn't one.
pub const USAGE: &str = "usage: caffeinate [on|off|no]";
/// What a hand on the switch answers once it is on.
pub const SAID_ON: &str = "the machine stays awake while agents work";
/// Once it is off.
pub const SAID_OFF: &str = "the machine may sleep";
/// Once "not now" holds.
pub const SAID_NO: &str = "not now: moa won't ask again until agents are idle";

/// What the shared folder says, as this brain's daemon read it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shared {
    /// The switch is on.
    pub on: bool,
    /// It was switched on by hand while nothing worked, and no work has started since: it
    /// holds until the next stretch of work has ended. Only with `on`.
    pub on_by_hand: bool,
    /// "Not now" holds for this stretch of work.
    pub declined: bool,
    /// A brain has toasted the question this stretch.
    pub asked: bool,
    /// A live brain other than this one has its busy file.
    pub others_busy: bool,
    /// This machine has a keep-awake program.
    pub available: bool,
}

/// A thing for the daemon to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Do {
    WriteOn,
    /// Write `on` marked as by hand while nothing worked.
    WriteOnByHand,
    /// Remove `on`, marked or not.
    RemoveOn,
    WriteDeclined,
    RemoveDeclined,
    WriteAsked,
    RemoveAsked,
    /// Write this brain's `busy/<brain>` file.
    WriteBusy,
    RemoveBusy,
    /// Start the keep-awake process.
    Hold,
    /// Stop it.
    Release,
    Toast(&'static str),
    /// Call [`Caffeinate::idle_due`] at this instant, in place of any earlier deadline.
    ArmIdle(UtcMs),
    /// Drop the idle deadline.
    CancelIdle,
}

/// A hand on the switch: `/caffeinate` and `moactl caffeinate`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hand {
    Toggle,
    On,
    Off,
    /// "Not now", for this stretch of work.
    No,
}

impl Hand {
    /// The hand the word after `caffeinate` asks for: none toggles; `on`, `off` and `no` set
    /// it. Any other word is told [`USAGE`].
    pub fn from_word(word: Option<&str>) -> Result<Hand, &'static str> {
        match word {
            None => Ok(Hand::Toggle),
            Some("on") => Ok(Hand::On),
            Some("off") => Ok(Hand::Off),
            Some("no") => Ok(Hand::No),
            Some(_) => Err(USAGE),
        }
    }
}

/// What the status line and the inbox show.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(default)]
pub struct CaffeinateView {
    pub on: bool,
    /// The question is out, unanswered.
    pub asking: bool,
    pub available: bool,
}

/// One brain's view of the switch, and what it remembers between inputs.
#[derive(Default)]
pub struct Caffeinate {
    shared: Shared,
    /// This brain has working agents.
    busy: bool,
    /// Work has been seen this stretch, so all-idle counts down to the stretch's end.
    worked: bool,
    /// When the all-idle countdown started; `None` while none runs.
    idle_since: Option<UtcMs>,
    asking: bool,
    /// The shared folder has been read once.
    seen: bool,
}

/// What changes are measured against.
#[derive(Clone, Copy)]
struct Before {
    any: bool,
    holding: bool,
}

impl Caffeinate {
    /// The shared folder, read again.
    pub fn shared(&mut self, s: Shared, cfg: &CaffeinateConfig, now: UtcMs) -> Vec<Do> {
        let before = self.before();
        // Answered elsewhere, or no longer answerable here.
        if s.on || s.declined || !s.available {
            self.asking = false;
        }
        let idle = !self.busy && !s.others_busy;
        // An `on`, `declined` or `asked` found at start while nobody works is left over from a
        // stretch that ended (a crash, a reboot, a quit mid-countdown): it counts down like
        // one. An `on` by hand isn't: it waits for a stretch of work.
        if !self.seen {
            self.seen = true;
            if idle && ((s.on && !s.on_by_hand) || s.declined || s.asked) {
                self.worked = true;
            }
        }
        let mut out = Vec::new();
        // On by hand while nothing works: whatever stretch this brain was counting down is
        // over, and the next one has yet to start.
        if idle && s.on && s.on_by_hand {
            self.worked = false;
            if self.idle_since.take().is_some() {
                out.push(Do::CancelIdle);
            }
        }
        self.shared = s;
        self.settle(before, cfg, now, &mut out);
        out
    }

    /// Whether this brain has working agents.
    pub fn local(&mut self, busy: bool, cfg: &CaffeinateConfig, now: UtcMs) -> Vec<Do> {
        let before = self.before();
        let mut out = Vec::new();
        if busy != self.busy {
            self.busy = busy;
            out.push(if busy { Do::WriteBusy } else { Do::RemoveBusy });
        }
        self.settle(before, cfg, now, &mut out);
        out
    }

    /// The idle deadline came. Early (it moved on since it was armed), it says the deadline
    /// that stands.
    pub fn idle_due(&mut self, cfg: &CaffeinateConfig, now: UtcMs) -> Vec<Do> {
        let Some(since) = self.idle_since else {
            return Vec::new();
        };
        let due = deadline(since, cfg);
        if now < due {
            return vec![Do::ArmIdle(due)];
        }
        let before = self.before();
        let mut out = Vec::new();
        self.idle_since = None;
        self.worked = false;
        // An unanswered question is a "not now" for the stretch that just ended.
        self.asking = false;
        if self.shared.on {
            self.shared.on = false;
            out.push(Do::RemoveOn);
            out.push(Do::Toast(TOAST_OFF));
        }
        self.shared.on_by_hand = false;
        self.shared.declined = false;
        self.shared.asked = false;
        out.push(Do::RemoveDeclined);
        out.push(Do::RemoveAsked);
        self.hold(before, &mut out);
        out
    }

    /// A hand on the switch. On can't be had where there's no keep-awake program. It takes
    /// the config and the time like every input, though no hand needs them yet.
    pub fn by_hand(
        &mut self,
        to: Hand,
        _cfg: &CaffeinateConfig,
        _now: UtcMs,
    ) -> Result<Vec<Do>, &'static str> {
        let before = self.before();
        let mut out = Vec::new();
        match to {
            Hand::On => self.switch_on(&mut out)?,
            Hand::Toggle if !self.shared.on => self.switch_on(&mut out)?,
            Hand::Off | Hand::Toggle => {
                self.shared.on = false;
                self.shared.on_by_hand = false;
                out.push(Do::RemoveOn);
                // Off during work is "not now" for this stretch.
                if self.any() {
                    self.shared.declined = true;
                    out.push(Do::WriteDeclined);
                }
                self.asking = false;
            }
            // "Not now" while it's on is off for this stretch. While nothing works there is
            // no stretch to hold it for: only off, so the next stretch still asks.
            Hand::No => {
                if self.shared.on {
                    self.shared.on = false;
                    self.shared.on_by_hand = false;
                    out.push(Do::RemoveOn);
                }
                if self.any() {
                    self.shared.declined = true;
                    out.push(Do::WriteDeclined);
                }
                self.asking = false;
            }
        }
        self.hold(before, &mut out);
        Ok(out)
    }

    /// The shared folder has been read once.
    pub fn read(&self) -> bool {
        self.seen
    }

    /// Any brain has working agents, as this brain last heard.
    pub fn working(&self) -> bool {
        self.any()
    }

    pub fn view(&self) -> CaffeinateView {
        CaffeinateView {
            on: self.shared.on,
            asking: self.asking,
            available: self.shared.available,
        }
    }

    fn switch_on(&mut self, out: &mut Vec<Do>) -> Result<(), &'static str> {
        if !self.shared.available {
            return Err(UNAVAILABLE);
        }
        // On while nothing works holds until the next stretch of work has ended, in every
        // brain: the last stretch's countdown stops, here and (through the marker) in every
        // brain that reads it, and the last stretch's question goes with it.
        let idle = !self.any();
        if idle {
            self.worked = false;
            if self.idle_since.take().is_some() {
                out.push(Do::CancelIdle);
            }
        }
        self.shared.on = true;
        self.shared.on_by_hand = idle;
        self.shared.declined = false;
        self.asking = false;
        out.push(if idle { Do::WriteOnByHand } else { Do::WriteOn });
        out.push(Do::RemoveDeclined);
        if idle {
            self.shared.asked = false;
            out.push(Do::RemoveAsked);
        }
        Ok(())
    }

    /// Any brain has working agents.
    fn any(&self) -> bool {
        self.busy || self.shared.others_busy
    }

    fn holding(&self) -> bool {
        self.shared.on && self.shared.available
    }

    fn before(&self) -> Before {
        Before {
            any: self.any(),
            holding: self.holding(),
        }
    }

    /// Work starting, work going on, and all-idle, after an input.
    fn settle(&mut self, before: Before, cfg: &CaffeinateConfig, now: UtcMs, out: &mut Vec<Do>) {
        if self.any() {
            self.worked = true;
            if self.idle_since.take().is_some() {
                out.push(Do::CancelIdle);
            }
            // Work has started since the switch went on by hand: from here it is this
            // stretch's `on`, and goes at its end like any other.
            if self.shared.on && self.shared.on_by_hand {
                self.shared.on_by_hand = false;
                out.push(Do::WriteOn);
            }
            if !before.any {
                self.work_starts(cfg, out);
            }
        } else if self.worked && self.idle_since.is_none() {
            self.idle_since = Some(now);
            out.push(Do::ArmIdle(deadline(now, cfg)));
        }
        self.hold(before, out);
    }

    fn work_starts(&mut self, cfg: &CaffeinateConfig, out: &mut Vec<Do>) {
        let s = &self.shared;
        // On already, "not now" for this stretch, or nothing to keep it awake with.
        if s.on || s.declined || !s.available {
            return;
        }
        match cfg.mode {
            CaffeinateMode::Auto => {
                self.shared.on = true;
                out.push(Do::WriteOn);
                out.push(Do::Toast(TOAST_AUTO));
            }
            // The question shows in every brain; only the first to ask toasts it.
            CaffeinateMode::Ask if !self.asking => {
                self.asking = true;
                if !s.asked {
                    self.shared.asked = true;
                    out.push(Do::WriteAsked);
                    out.push(Do::Toast(TOAST_ASK));
                }
            }
            CaffeinateMode::Ask | CaffeinateMode::Off => {}
        }
    }

    /// The keep-awake process follows `on` where it can run.
    fn hold(&self, before: Before, out: &mut Vec<Do>) {
        match (before.holding, self.holding()) {
            (false, true) => out.push(Do::Hold),
            (true, false) => out.push(Do::Release),
            _ => {}
        }
    }
}

fn deadline(since: UtcMs, cfg: &CaffeinateConfig) -> UtcMs {
    UtcMs(since.0.saturating_add(cfg.idle_ms))
}

/// Whether this brain has working agents: a session working, quiet or not, or moa's own turn
/// under way. A session waiting on you, or asking you something, isn't working.
fn busy(state: &State) -> bool {
    state.central.phase == Phase::Thinking
        || state.sessions().any(|s| {
            matches!(
                display_state(s, state.now).0,
                DisplayState::Working | DisplayState::Quiet
            )
        })
}

/// After every input: the shared folder it read (`read`), the idle deadline that fired
/// (`fired`), and this brain's work as the input left it, fed to the switch; what it says
/// added to `fx`, and the status topic published when the view moved since `shown`. This
/// brain's work counts only once the folder has been read: work under way then starts a
/// stretch, and asks. After every commit, so the status topic's publish follows the `Persist`.
pub(crate) fn run(
    state: &mut State,
    now: &Now,
    read: Option<Shared>,
    fired: bool,
    shown: &CaffeinateView,
    fx: &mut Vec<Effect>,
) {
    let cfg = state.config().caffeinate;
    let mut dos = Vec::new();
    if let Some(s) = read {
        dos.extend(state.caffeinate.shared(s, &cfg, now.wall));
    }
    if fired {
        dos.extend(state.caffeinate.idle_due(&cfg, now.wall));
    }
    if state.caffeinate.read() {
        let busy = busy(state);
        dos.extend(state.caffeinate.local(busy, &cfg, now.wall));
    }
    carry_out(state, dos, fired, fx);
    if state.caffeinate.view() != *shown {
        fx.extend(
            state
                .publish_changed(Topic::Status)
                .map(|m| Effect::Publish(crate::effect::Publish::Model(m))),
        );
    }
}

/// `caffeinate [on|off|no]`: a hand on the switch, its effects added to `fx`. It saves
/// nothing of the brain's. The answer says the state it leaves.
pub(crate) fn by_hand(
    state: &mut State,
    now: &Now,
    word: Option<&str>,
    fx: &mut Vec<Effect>,
) -> Result<Done, OpError> {
    let hand = Hand::from_word(word).map_err(|why| OpError(why.into()))?;
    let cfg = state.config().caffeinate;
    let dos = state
        .caffeinate
        .by_hand(hand, &cfg, now.wall)
        .map_err(|why| OpError(why.into()))?;
    carry_out(state, dos, false, fx);
    let view = state.caffeinate.view();
    // "Not now" while nothing works holds for no stretch: it is only off.
    let text = match hand {
        Hand::No if state.caffeinate.working() => SAID_NO,
        _ if view.on => SAID_ON,
        _ => SAID_OFF,
    };
    Ok(Done {
        text: text.into(),
        data: serde_json::to_value(&view).unwrap_or_default(),
    })
}

/// A reload may have lost the idle timer: it is armed again while the countdown runs. A
/// panic that led to it may have lost the switch's effects of an input whose state it kept:
/// the keep-awake process and this brain's busy file are put as the switch says again,
/// once the folder has been read.
pub(crate) fn reload(state: &State) -> Vec<Effect> {
    let c = &state.caffeinate;
    let mut fx: Vec<Effect> = state
        .caffeinate_at
        .map(|at| Effect::SetTimer {
            key: TimerKey::Caffeinate,
            at,
        })
        .into_iter()
        .collect();
    if c.seen {
        fx.push(Effect::KeepAwake(c.holding()));
        fx.push(Effect::CaffeinateFile {
            file: CaffeinateFile::Busy,
            present: c.busy,
        });
    }
    fx
}

/// `dos` as effects, in order: the shared folder's files, the keep-awake process and the
/// toasts as they come, and the idle timer once, as the last of them leaves it. A deadline
/// that `fired` is spent.
fn carry_out(state: &mut State, dos: Vec<Do>, fired: bool, fx: &mut Vec<Effect>) {
    let file = |file, present| Effect::CaffeinateFile { file, present };
    let mut next = if fired { None } else { state.caffeinate_at };
    for d in dos {
        match d {
            Do::WriteOn => fx.push(file(CaffeinateFile::On, true)),
            Do::WriteOnByHand => fx.push(file(CaffeinateFile::OnByHand, true)),
            Do::RemoveOn => fx.push(file(CaffeinateFile::On, false)),
            Do::WriteDeclined => fx.push(file(CaffeinateFile::Declined, true)),
            Do::RemoveDeclined => fx.push(file(CaffeinateFile::Declined, false)),
            Do::WriteAsked => fx.push(file(CaffeinateFile::Asked, true)),
            Do::RemoveAsked => fx.push(file(CaffeinateFile::Asked, false)),
            Do::WriteBusy => fx.push(file(CaffeinateFile::Busy, true)),
            Do::RemoveBusy => fx.push(file(CaffeinateFile::Busy, false)),
            Do::Hold => fx.push(Effect::KeepAwake(true)),
            Do::Release => fx.push(Effect::KeepAwake(false)),
            Do::Toast(headline) => toast::push(state, headline.to_string()),
            Do::ArmIdle(at) => next = Some(at),
            Do::CancelIdle => next = None,
        }
    }
    fx.extend(rearm(
        &mut state.caffeinate_at,
        TimerKey::Caffeinate,
        next,
        fired,
    ));
}
