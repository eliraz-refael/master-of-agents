//! The machine-wide keep-awake switch's decisions. Every brain shares one switch, kept in a
//! small folder under moa's state dir: `on`, `declined` ("not now" for this stretch of work)
//! and a `busy/<brain>` file per brain with working agents. Each brain's daemon reads the
//! folder into a [`Shared`], feeds it and its own busy state here, and carries out the
//! [`Do`]s that come back. Pure: no IO and no clock reads.
//!
//! A *stretch of work* runs from the moment any brain starts working until every brain has
//! been idle for `idle_minutes`. moa asks (or in `auto` turns the switch on) once at its start,
//! and turns the switch off at its end.

use serde::{Deserialize, Serialize};

use crate::UtcMs;
pub use crate::config::{CaffeinateConfig, CaffeinateMode};

/// The toast when work starts in `ask`.
pub const TOAST_ASK: &str = "agents are working: keep the machine awake? (Ctrl-a i)";
/// The toast when `auto` turns the switch on.
pub const TOAST_AUTO: &str = "keeping the machine awake while agents work";
/// The toast when the switch turns off after the work.
pub const TOAST_OFF: &str = "agents are idle: the machine may sleep again";
/// Why the switch can't be turned on: no keep-awake program here.
pub const UNAVAILABLE: &str = "can't keep this machine awake here";

/// What the shared folder says, as this brain's daemon read it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shared {
    /// The switch is on.
    pub on: bool,
    /// "Not now" holds for this stretch of work.
    pub declined: bool,
    /// A live brain other than this one has its busy file.
    pub others_busy: bool,
    /// This machine has a keep-awake program.
    pub available: bool,
}

/// A thing for the daemon to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Do {
    WriteOn,
    RemoveOn,
    WriteDeclined,
    RemoveDeclined,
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

/// What the status line and the inbox show.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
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
        // An `on` found at start while nobody works is left over from a stretch that ended
        // (a crash, a reboot, a quit mid-countdown): it counts down like one.
        if !self.seen {
            self.seen = true;
            if s.on && !self.busy && !s.others_busy {
                self.worked = true;
            }
        }
        self.shared = s;
        let mut out = Vec::new();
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
        self.shared.declined = false;
        out.push(Do::RemoveDeclined);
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
                out.push(Do::RemoveOn);
                // Off during work is "not now" for this stretch.
                if self.any() {
                    self.shared.declined = true;
                    out.push(Do::WriteDeclined);
                }
                self.asking = false;
            }
            Hand::No => {
                self.shared.declined = true;
                self.asking = false;
                out.push(Do::WriteDeclined);
            }
        }
        self.hold(before, &mut out);
        Ok(out)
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
        // On while nothing works holds until the next stretch of work has ended, so the last
        // stretch's countdown stops.
        if !self.any() {
            self.worked = false;
            if self.idle_since.take().is_some() {
                out.push(Do::CancelIdle);
            }
        }
        self.shared.on = true;
        self.shared.declined = false;
        self.asking = false;
        out.push(Do::WriteOn);
        out.push(Do::RemoveDeclined);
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
            CaffeinateMode::Ask if !self.asking => {
                self.asking = true;
                out.push(Do::Toast(TOAST_ASK));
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
