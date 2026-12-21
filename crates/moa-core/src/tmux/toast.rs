//! Toasts: one centred line on tmux's message line of every user client, for what needs the
//! user and isn't in front of them. Decided here after every input from what is new since
//! the last one, as the status line is, and shown a second after the first is due, merged
//! with any that came meanwhile.

use std::collections::BTreeSet;

use jiff::civil::Date;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::cmd::{Cmd, literal_format};
use super::focus::visible_sessions;
use super::link::Link;
use crate::central::console_visible;
use crate::day::{self, DayState};
use crate::effect::{Effect, TimerKey};
use crate::live::{DisplayState, display_state};
use crate::model::{SessionId, SuggestionId, SuggestionStatus};
use crate::ops::launch::title_of;
use crate::state::{EventWhat, SessionEvent, State, Table};
use crate::text::one_line;
use crate::{Now, UtcMs};

/// How long a toast due waits for others to merge with.
const MERGE_MS: i64 = 1_000;

/// What the toast draws before its headline: `⚠ moa · `.
const BEFORE: &str = "#[align=centre]#[fg=#ebcb8b,bold]⚠ moa#[nobold,fg=#eceff4] · ";
/// What it draws after, before the key: ` · `.
const AFTER: &str = " · #[fg=#88c0d0]";

/// The key of what needs you: the inbox.
pub const INBOX_KEY: &str = "Ctrl-a i";
/// The key of the day's plan.
pub const DAY_KEY: &str = "Ctrl-a y";

/// The headline of the day's toast.
const DAY_HEADLINE: &str = "moa drafted your day";

/// The columns the toast draws around its headline: `⚠ moa · ` and ` · {key}`.
fn frame(key: &str) -> usize {
    "⚠ moa · ".width() + " · ".width() + key.width()
}

/// What the toasts know between inputs. Kept in memory: a daemon start sets the marks again
/// without toasting what it finds.
#[derive(Debug, Default)]
pub(crate) struct Toasts {
    /// The marks below are set: the first run after a daemon start sets them.
    started: bool,
    /// The last session event's `seq` seen.
    event: u64,
    /// The highest open card's id seen.
    card: i64,
    /// moa's permission requests seen waiting, by row id.
    asking: BTreeSet<i64>,
    /// The day a ready draft was last told, or seen at the start.
    day_told: Option<Date>,
    /// The headlines due, oldest first, each with the key it names.
    pending: Vec<(String, &'static str)>,
    /// When the timer fires, while it is armed.
    armed: Option<UtcMs>,
    /// The timer fired: what is due is shown.
    fired: bool,
}

impl Toasts {
    /// The timer fired: what is due is shown at the end of this input.
    pub(crate) fn fired(&mut self) {
        self.armed = None;
        self.fired = true;
    }

    /// A reload may have lost the timer: it is armed again while something is due.
    pub(crate) fn reload(&mut self) {
        self.armed = None;
    }
}

/// The first line of `text`, trimmed: a card's headline, or moa's reply's.
pub(crate) fn first_line(text: &str) -> &str {
    text.trim().lines().next().unwrap_or_default().trim()
}

/// The toast's whole format for `headline` on a client `width` columns wide: the inbox's key.
pub fn toast_line(headline: &str, width: u16) -> String {
    toast_line_with(headline, INBOX_KEY, width)
}

/// [`toast_line`] naming `key`: the headline cut with `…` so that `⚠ moa · HEADLINE · KEY`
/// fits, and escaped so that it shows as it is. tmux runs strftime over the message, then
/// expands it as a format: every `%` and `#` is doubled.
pub fn toast_line_with(headline: &str, key: &str, width: u16) -> String {
    let room = usize::from(width).saturating_sub(frame(key)).max(1);
    let headline = one_line(headline);
    // Cut by the columns a character takes, so a wide one (CJK, emoji) doesn't push the
    // line past the client's width.
    let cut: String = if headline.width() > room {
        let mut used = 0;
        let kept: String = headline
            .chars()
            .take_while(|c| {
                used += c.width().unwrap_or(0);
                used < room
            })
            .collect();
        kept + "…"
    } else {
        headline
    };
    let escaped = literal_format(&cut).replace('%', "%%");
    format!("{BEFORE}{escaped}{AFTER}{key}")
}

/// Adds `headline` to the toasts due: moa's reply to the popup (`central::turn::ended`).
/// The end of the input decides whether it shows.
pub(crate) fn push(state: &mut State, headline: String) {
    state.tmux.toast.pending.push((headline, INBOX_KEY));
}

/// The headlines of what is new since the last run, by the "no toast" rules, each with its
/// key; the marks move past it all.
fn news(state: &mut State) -> Vec<(String, &'static str)> {
    let t = &state.tmux.toast;
    // Only what is past the marks is looked at: the newest events, the cards above the mark.
    let mut events: Vec<&SessionEvent> = state
        .session_events
        .iter()
        .rev()
        .take_while(|e| e.seq > t.event)
        .filter(|e| e.what == EventWhat::NeedsYou)
        .collect();
    events.reverse();
    let mut headlines = Vec::new();
    if !events.is_empty() {
        let on_screen: BTreeSet<SessionId> = visible_sessions(state).into_iter().collect();
        for e in events {
            if on_screen.contains(&e.session) {
                continue;
            }
            let Some(s) = state.session(e.session) else {
                continue;
            };
            let title = title_of(state, s);
            headlines.push(match display_state(s, state.now).0 {
                DisplayState::Question => format!("{title} asks you something"),
                _ => format!("{title} is waiting on you"),
            });
        }
    }
    // A card rolled back by a reload may give its id to the next one.
    let card_mark = t.card.min(state.next_id(Table::Suggestion) - 1);
    let cards: Vec<_> = state
        .suggestions
        .range(SuggestionId(card_mark.saturating_add(1))..)
        .map(|(_, c)| c)
        .filter(|c| c.status == SuggestionStatus::Open)
        .collect();
    let asking: BTreeSet<i64> = state.central.asking.keys().copied().collect();
    if !console_visible(state) {
        // A card with no words still says it's there.
        headlines.extend(cards.iter().map(|c| match first_line(&c.text) {
            "" => "moa has a question for you".to_string(),
            line => line.to_string(),
        }));
        let asked = asking.difference(&t.asking).count();
        headlines.extend(std::iter::repeat_n(
            "moa needs your answer".to_string(),
            asked,
        ));
    }
    let mut headlines: Vec<(String, &'static str)> =
        headlines.into_iter().map(|h| (h, INBOX_KEY)).collect();
    // A ready draft is told once a day, whoever drafted it and wherever the user is.
    let day = day::row(state);
    let day_due = day.state == DayState::Ready && state.tmux.toast.day_told != Some(day.day);
    if day_due {
        headlines.push((DAY_HEADLINE.to_string(), DAY_KEY));
    }
    let event = state.event_mark();
    let card = cards.iter().map(|c| c.id.0).fold(card_mark, i64::max);
    let t = &mut state.tmux.toast;
    t.event = event;
    t.card = card;
    t.asking = asking;
    if day_due {
        t.day_told = Some(day.day);
    }
    if !std::mem::replace(&mut t.started, true) {
        return Vec::new();
    }
    headlines
}

/// Adds what the toasts need after an input to `fx`: what is new is due, the first due arms
/// the timer, and the timer's firing shows them all, as one line per user client. Nothing is
/// due while no user client is attached or toasts are off. It comes after the status line.
pub(crate) fn run(state: &mut State, now: &Now, fx: &mut Vec<Effect>) {
    let news = news(state);
    let ms = state.config().ui.toast_ms;
    let tmux = &mut state.tmux;
    let conn = match tmux.link {
        Link::Up { conn, .. } if tmux.topology.users_attached() && ms > 0 => conn,
        _ => {
            let t = &mut tmux.toast;
            // The day's draft nobody could be told of is still to tell, once someone can.
            if news.iter().chain(&t.pending).any(|(_, k)| *k == DAY_KEY) {
                t.day_told = None;
            }
            t.pending.clear();
            t.fired = false;
            if t.armed.take().is_some() {
                fx.push(Effect::CancelTimer(TimerKey::Toast));
            }
            return;
        }
    };
    let t = &mut tmux.toast;
    t.pending.extend(news);
    if std::mem::take(&mut t.fired) && !t.pending.is_empty() {
        // Merged toasts name a key only when they all share it.
        let key = match t.pending.as_slice() {
            [(_, key), rest @ ..] if rest.iter().all(|(_, k)| k == key) => *key,
            _ => INBOX_KEY,
        };
        let text = match t.pending.as_slice() {
            [(one, _)] => one.clone(),
            all => format!("{} things need you", all.len()),
        };
        t.pending.clear();
        let ms = ms.min(i64::from(u32::MAX)).to_string();
        let cmds = tmux
            .topology
            .user_clients()
            .map(|(c, width)| {
                let line = toast_line_with(&text, key, width);
                Cmd::new("display-message").args(["-c", &c.0, "-d", &ms, &line])
            })
            .collect();
        fx.push(Effect::Tmux {
            conn,
            cmds,
            token: None,
        });
    }
    let t = &mut tmux.toast;
    if !t.pending.is_empty() && t.armed.is_none() {
        let at = UtcMs(now.wall.0 + MERGE_MS);
        t.armed = Some(at);
        fx.push(Effect::SetTimer {
            key: TimerKey::Toast,
            at,
        });
    }
}
