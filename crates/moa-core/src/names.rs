//! How people refer to sessions: the label, the live-state filter, and name resolution (spec
//! §6.10). Case is ignored in every match.

use std::cmp::Reverse;

use crate::codex;
use crate::live::spike_state;
use crate::model::{
    Activity, AgentKind, Ask, AskStatus, AskTarget, Lifecycle, Location, Session, SessionId,
};
use crate::op::OpError;
use crate::state::State;
use crate::text::{cut, one_line};

/// How many lines of an ambiguous match are listed.
const LISTED: usize = 8;

/// The spike states that count as live: a session someone might be talking to.
pub fn is_live_spike(s: &Session) -> bool {
    matches!(spike_state(s), "working" | "idle" | "waiting" | "elsewhere")
}

/// The title, else the first `cut` characters of the last prompt (empty when neither).
pub fn title_or_prompt(s: &Session, cut: usize) -> String {
    match s.title.as_deref().filter(|t| !t.is_empty()) {
        Some(t) => t.to_string(),
        None => s
            .last_prompt
            .as_deref()
            .unwrap_or("")
            .chars()
            .take(cut)
            .collect(),
    }
}

/// The group, else the project's name, else `-`.
pub fn place(state: &State, s: &Session) -> String {
    s.group_path
        .clone()
        .filter(|g| !g.is_empty())
        .or_else(|| {
            s.project_id
                .and_then(|p| state.projects.get(&p))
                .map(|p| p.name.clone())
        })
        .unwrap_or_else(|| "-".to_string())
}

/// `title | first <cut> chars of last_prompt | handle`, then ` [group|project|-]`.
pub fn label(state: &State, s: &Session, cut: usize) -> String {
    let name = title_or_prompt(s, cut);
    let name = if name.is_empty() {
        state.handle_of(s.id)
    } else {
        name
    };
    format!("{name} [{}]", place(state, s))
}

/// Newest `last_seen_at` first, `None` last, then by id so the order is stable.
pub(crate) fn newest_first(list: &mut [&Session]) {
    list.sort_by_key(|s| (s.last_seen_at.is_none(), Reverse(s.last_seen_at), s.id));
}

impl State {
    /// Sessions a name can mean, as the spike's `candidates` did: first by prefix of the moa
    /// id or of any conversation id (archived ones too); failing that by substring of the
    /// title, project name or group of a non-archived session, where an exact title wins.
    pub fn candidates(&self, q: &str) -> Vec<SessionId> {
        // An empty name is a prefix of everything: it never means anyone.
        if q.trim().is_empty() {
            return Vec::new();
        }
        let q = q.to_lowercase();
        let ids = |mut list: Vec<&Session>| {
            newest_first(&mut list);
            list.into_iter().map(|s| s.id).collect::<Vec<_>>()
        };
        let by_prefix: Vec<&Session> = self
            .sessions()
            .filter(|s| {
                s.id.to_string().starts_with(&q)
                    || self
                        .conversations_of(s.id)
                        .any(|c| c.conversation_id.to_lowercase().starts_with(&q))
            })
            .collect();
        if !by_prefix.is_empty() {
            return ids(by_prefix);
        }
        let has = |text: Option<&str>| text.is_some_and(|t| t.to_lowercase().contains(&q));
        let by_text: Vec<&Session> = self
            .sessions()
            .filter(|s| s.archived_at.is_none())
            .filter(|s| {
                has(s.title.as_deref())
                    || has(s
                        .project_id
                        .and_then(|p| self.projects.get(&p))
                        .map(|p| p.name.as_str()))
                    || has(s.group_path.as_deref())
            })
            .collect();
        let exact: Vec<&Session> = by_text
            .iter()
            .copied()
            .filter(|s| s.title.as_deref().is_some_and(|t| t.to_lowercase() == q))
            .collect();
        ids(if exact.is_empty() { by_text } else { exact })
    }

    /// The one session `q` means, or why not.
    pub fn resolve(&self, q: &str) -> Result<SessionId, OpError> {
        if q.trim().is_empty() {
            return Err(OpError("a session name can't be empty".into()));
        }
        let found = self.candidates(q);
        match found.as_slice() {
            [one] => Ok(*one),
            [] => Err(no_match(q)),
            many => Err(self.ambiguous(q, many)),
        }
    }

    /// `q` names more than one session: `many`, listed for the asker to pick from.
    fn ambiguous(&self, q: &str, many: &[SessionId]) -> OpError {
        let mut text = format!("{} sessions match '{q}'; be more specific:", many.len());
        for id in many.iter().take(LISTED) {
            let Some(s) = self.session(*id) else { continue };
            let title = s.title.as_deref().filter(|t| !t.is_empty()).unwrap_or("-");
            text.push_str(&format!(
                "\n  {}  {title}  ({}, {})",
                self.handle_of(*id),
                place(self, s),
                spike_state(s)
            ));
        }
        OpError(text)
    }

    /// Who an ask to `q` is for (A2): `moa` is moa. Otherwise names prefer live sessions
    /// ([`State::is_live`]) over ended ones: of the sessions `q` can mean, the one live one;
    /// with none live, the only one there is (an ask to it is refused as not running), and
    /// with more than one, `no live session matches`. More than one live is listed, as
    /// [`State::resolve`] lists them.
    pub fn peer(&self, q: &str) -> Result<AskTarget, OpError> {
        if q.trim().eq_ignore_ascii_case("moa") {
            return Ok(AskTarget::Moa);
        }
        if q.trim().is_empty() {
            return self.resolve(q).map(AskTarget::Session);
        }
        let all = self.candidates(q);
        let live: Vec<SessionId> = all.iter().copied().filter(|id| self.is_live(*id)).collect();
        match (live.as_slice(), all.as_slice()) {
            ([one], _) | ([], [one]) => Ok(AskTarget::Session(*one)),
            ([], []) => Err(no_match(q)),
            ([], _) => Err(OpError(format!("no live session matches '{q}'"))),
            (many, _) => Err(self.ambiguous(q, many)),
        }
    }

    /// What an ask calls `who` (A11): moa is `moa`; a session its title, else its handle. One
    /// line, without `]` (it ends an ask's marker), at most [`LABEL_MAX`] characters.
    pub fn label_of(&self, who: AskTarget) -> String {
        let id = match who {
            AskTarget::Moa => return "moa".into(),
            AskTarget::Session(id) => id,
        };
        let title = self
            .session(id)
            .and_then(|s| s.title.as_deref())
            .map(|t| one_line(t).replace(']', ""))
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        let label = title.unwrap_or_else(|| self.handle_of(id));
        cut(&label, LABEL_MAX).trim_end().to_string()
    }

    /// Whether session `id` is live (A3): not archived, here, not ended or asleep, and bound
    /// to a tab. Only a live session can be asked.
    pub fn is_live(&self, id: SessionId) -> bool {
        self.session(id).is_some_and(|s| {
            s.archived_at.is_none()
                && s.location != Location::Elsewhere
                && s.lifecycle != Lifecycle::Ended
                && s.asleep_at.is_none()
        }) && self.binding(id).is_some()
    }

    /// Whether live session `id` can take an ask or a `send` now (A3): it is idle (or its
    /// turn failed), no ask (`sent` or `received`) is in flight to it, no text pasted there
    /// waits for its Enter or its turn, and its last ask or send didn't go unreceived since
    /// moa last heard from it.
    pub fn is_free(&self, id: SessionId) -> bool {
        self.is_free_once(id, |_| false)
    }

    /// [`State::is_free`], once the asks in flight to `id` that `going` picks are gone (a
    /// claim fails its stale ones first). The one definition of free.
    pub(crate) fn is_free_once(&self, id: SessionId, going: impl Fn(&Ask) -> bool) -> bool {
        self.is_live(id)
            && self.takes_text(id)
            && !self.asks_mem.unheard.contains(&id)
            && !self.asks_mem.typed.iter().any(|t| t.to == id)
            && self.in_flight_to(id).all(going)
    }

    /// Whether session `id`'s tab is where text may go in: a Claude session is idle or its
    /// turn failed; a Codex session is at its prompt after a turn ([`codex::at_prompt`]),
    /// read from its saved row and its binding alone, so a restart of moa keeps the answer.
    /// An ask's paste and its Enter go by this one rule.
    pub(crate) fn takes_text(&self, id: SessionId) -> bool {
        self.session(id).is_some_and(|s| match s.agent_kind {
            AgentKind::Codex => self.binding(id).is_some_and(|b| codex::at_prompt(s, b)),
            AgentKind::Claude => matches!(s.activity, Activity::Idle | Activity::Failed),
        })
    }

    /// The asks in flight to session `id`: `sent` or `received`.
    pub(crate) fn in_flight_to(&self, id: SessionId) -> impl Iterator<Item = &Ask> {
        let to = Some(AskTarget::Session(id));
        self.asks().filter(move |a| {
            a.to_session == to && matches!(a.status, AskStatus::Sent | AskStatus::Received)
        })
    }
}

/// How long a label is at most, in characters (A11).
pub const LABEL_MAX: usize = 40;

fn no_match(q: &str) -> OpError {
    OpError(format!("no session matches '{q}'"))
}
