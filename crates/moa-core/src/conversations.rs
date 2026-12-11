//! The index of the brain's Claude conversations: every one on disk this brain may list, so
//! the picker and `moactl conversations` can find and resume one moa never saw.
//!
//! The core asks for a scan of its Claude accounts' stores at start and every
//! [`SCAN_EVERY_MS`] ([`Effect::ScanConversations`]), and at once when a config read again
//! changes them; the daemon runs it off the core task and hands back everything it found
//! ([`Input::Conversations`]). A brain with no Claude account scans nothing and arms no
//! timer: an idle brain still wakes only for its backup. The core keeps that in
//! memory, never in the store, and lists from it ([`State::conversation_index`]) only what
//! this brain may:
//!
//! - its store is a listed `kind = "claude"` account's;
//! - its folder isn't under a hidden one (`[conversations] hide`), nor moa's own agents' (its
//!   console's, in any brain: `<data>/<brain>/agent`), which are moa's, not the user's;
//! - this brain has a session on it, or the account routes its folder to this brain
//!   ([`route`]) with no opener, as the hook routes a session started outside moa: so a
//!   private brain never lists work conversations, nor the other way round, and an account
//!   with no `brain` is listed by `default` alone.
//!
//! One id found twice (one store under two paths, or two slots) is listed once, the newest.
//! The `conversations` topic publishes the index, keyed by id, when it changes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{AccountName, Config};
use crate::effect::{Effect, Publish, TimerKey};
use crate::model::{AgentKind, FoundConversation};
use crate::op::Done;
use crate::publish::Topic;
use crate::route::{Route, is_under_any, route};
use crate::state::{Deps, State};
use crate::text::clean_line;
use crate::time::age;
use crate::{Now, UtcMs};

/// How often the stores are scanned again, in milliseconds.
pub const SCAN_EVERY_MS: i64 = 30_000;

/// One conversation of the index: a `conversations` row, keyed by `id`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexRow {
    pub id: String,
    /// The account whose store holds it.
    pub account: String,
    pub folder: String,
    /// Its title, else its folder's last part.
    pub title: String,
    pub last_used: UtcMs,
    pub transcript: String,
    pub store: String,
    /// The handle of the session that already holds this conversation, if one does.
    pub session: Option<String>,
}

/// The stores a scan reads: every listed Claude account's, in the config's order.
pub fn stores(config: &Config) -> Vec<PathBuf> {
    config
        .accounts
        .values()
        .filter(|a| a.kind == AgentKind::Claude)
        .map(|a| a.store.clone())
        .collect()
}

/// The scan timer, armed [`SCAN_EVERY_MS`] from `now`, while the config has a store to scan.
pub(crate) fn timer(state: &State, now: UtcMs) -> Option<Effect> {
    (!stores(state.config()).is_empty()).then_some(Effect::SetTimer {
        key: TimerKey::Conversations,
        at: UtcMs(now.0 + SCAN_EVERY_MS),
    })
}

/// At start and each time the timer fires: a scan of the stores the config has now, and the
/// timer again. Nothing when it has none.
pub(crate) fn scan(state: &State, now: UtcMs) -> Vec<Effect> {
    let stores = stores(state.config());
    if stores.is_empty() {
        return Vec::new();
    }
    vec![
        Effect::ScanConversations { stores },
        Effect::SetTimer {
            key: TimerKey::Conversations,
            at: UtcMs(now.0 + SCAN_EVERY_MS),
        },
    ]
}

/// A config read again whose stores differ from `before`'s: a scan of the new ones at once,
/// and the timer from now; with none left, the timer is cancelled.
pub(crate) fn config_changed(state: &State, before: &[PathBuf], now: UtcMs) -> Vec<Effect> {
    let after = stores(state.config());
    if after == before {
        return Vec::new();
    }
    if after.is_empty() {
        return vec![Effect::CancelTimer(TimerKey::Conversations)];
    }
    scan(state, now)
}

/// `Input::Conversations`: what a scan found replaces what the last one did, and the views
/// hear of the index when it changed.
pub(crate) fn found(state: &mut State, rows: Vec<FoundConversation>) -> Vec<Effect> {
    if rows == state.found {
        return Vec::new();
    }
    state.found = rows;
    state
        .publish_changed(Topic::Conversations)
        .map(|m| Effect::Publish(Publish::Model(m)))
        .into_iter()
        .collect()
}

impl State {
    /// The conversations this brain lists, newest first, a tie going to the greater id: those
    /// of its Claude accounts, in folders they route here and that aren't hidden, each id
    /// once (its newest).
    pub fn conversation_index(&self) -> Vec<IndexRow> {
        let config = self.config();
        let brain = self.brain();
        // A scan finds many conversations in few stores: each store's account is looked up
        // once.
        let mut accounts: BTreeMap<&Path, Option<AccountName>> = BTreeMap::new();
        let mut newest: BTreeMap<&str, (&FoundConversation, AccountName)> = BTreeMap::new();
        // Resolved only when there is something to list: a start with nothing found
        // resolves no path.
        let moas = (!self.found.is_empty())
            .then(|| moas_own(self.deps()))
            .flatten();
        for f in &self.found {
            let account = accounts
                .entry(&f.store)
                .or_insert_with(|| {
                    self.account_of_store(&f.store).filter(|name| {
                        config
                            .accounts
                            .get(name)
                            .is_some_and(|a| a.kind == AgentKind::Claude)
                    })
                })
                .clone();
            let Some(account) = account else {
                continue;
            };
            if is_under_any(&f.folder, &config.conversations.hide) {
                continue;
            }
            // Routed as a resume routes it: the canonical folder, which the config's folders
            // are too. A transcript's `cwd` may be a symlink's spelling.
            let routed = (self.deps().canonical)(&f.folder);
            if moas.as_ref().is_some_and(|data| is_moas_own(data, &routed)) {
                continue;
            }
            // A conversation this brain has a session on is its own. Any other is routed as
            // the hook routes a session started outside moa, with no opener: an account with
            // no `brain` goes to `default`, so no two brains list it.
            let held = self
                .conversation_of_agent(AgentKind::Claude, &f.id)
                .is_some();
            if !held {
                match route(config, Some(&account), &routed, None) {
                    Route::Brain(b) if b == *brain => {}
                    _ => continue,
                }
            }
            let wins = newest
                .get(f.id.as_str())
                .is_none_or(|(kept, _)| newer(f, kept));
            if wins {
                newest.insert(&f.id, (f, account));
            }
        }
        let mut rows: Vec<IndexRow> = newest
            .into_values()
            .map(|(f, account)| IndexRow {
                id: f.id.clone(),
                account: account.to_string(),
                folder: f.folder.display().to_string(),
                title: title_of(f),
                last_used: f.last_used,
                transcript: f.transcript.display().to_string(),
                store: f.store.display().to_string(),
                session: self
                    .conversation_of_agent(AgentKind::Claude, &f.id)
                    .map(|c| self.handle_of(c.session_id)),
            })
            .collect();
        rows.sort_by(|a, b| b.last_used.cmp(&a.last_used).then_with(|| b.id.cmp(&a.id)));
        rows
    }
}

/// moa's data folder, canonical: it holds every brain's folder. Read off `agent_dir`, which
/// `Paths::agent_dir` makes `<data>/<brain>/agent`; that layout changing must change this.
fn moas_own(deps: &Deps) -> Option<PathBuf> {
    let data = deps.agent_dir.parent()?.parent()?;
    Some((deps.canonical)(data))
}

/// Whether `folder` is in a brain's own agent's folder, `<data>/<brain>/agent`: moa's
/// console, in this brain or another.
fn is_moas_own(data: &Path, folder: &Path) -> bool {
    let Ok(rel) = folder.strip_prefix(data) else {
        return false;
    };
    let mut parts = rel.components();
    parts.next().is_some() && parts.next().is_some_and(|c| c.as_os_str() == AGENT_DIR)
}

/// A brain's own agent's folder's name, in the brain's folder (`Paths::agent_dir`).
const AGENT_DIR: &str = "agent";

/// Whether `a` wins over `b`, the same id found twice: the newer, and between two as new,
/// the one in the greater store, then transcript, so the pick never depends on the scan's
/// order.
fn newer(a: &FoundConversation, b: &FoundConversation) -> bool {
    (a.last_used, &a.store, &a.transcript) > (b.last_used, &b.store, &b.transcript)
}

/// A conversation's title, else its folder's last part (else the folder, `/`).
fn title_of(f: &FoundConversation) -> String {
    if !f.title.is_empty() {
        return f.title.clone();
    }
    match f.folder.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => f.folder.display().to_string(),
    }
}

/// The rows each of `words` is in, ignoring case: in the title or in the folder, each word
/// on its own. No words keeps every row.
pub fn search<'a>(rows: &'a [IndexRow], words: &[String]) -> Vec<&'a IndexRow> {
    let words: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    rows.iter()
        .filter(|r| {
            let title = r.title.to_lowercase();
            let folder = r.folder.to_lowercase();
            words
                .iter()
                .all(|w| title.contains(w.as_str()) || folder.contains(w.as_str()))
        })
        .collect()
}

/// The most rows `moactl conversations` writes a line for.
pub const LIST_SHOWN: usize = 30;

/// `moactl conversations WORDS…`: the rows that hold every word ([`search`]), newest first,
/// as data, and as one line each, up to [`LIST_SHOWN`] and then how many more. A line shows
/// the title and folder cleaned ([`clean_line`]): a folder may be named with anything, and
/// a title falls back to it. The data keeps them as they are.
pub(crate) fn list(state: &State, now: &Now, words: &[String]) -> Done {
    let rows = state.conversation_index();
    let hits = search(&rows, words);
    if hits.is_empty() {
        return Done {
            text: "no conversation matches".into(),
            data: serde_json::Value::Array(Vec::new()),
        };
    }
    let mut lines: Vec<String> = hits
        .iter()
        .take(LIST_SHOWN)
        .map(|r| {
            let short: String = r.id.chars().take(PREFIX_CHARS).collect();
            let mut line = format!(
                "{short}  {}  {} · {} · {}",
                age(Some(r.last_used), now.wall),
                clean_line(&r.title),
                clean_line(&r.folder),
                r.account
            );
            if let Some(handle) = &r.session {
                line.push_str(&format!(" · session {handle}"));
            }
            line
        })
        .collect();
    if hits.len() > LIST_SHOWN {
        lines.push(format!("{} more", hits.len() - LIST_SHOWN));
    }
    Done {
        text: lines.join("\n"),
        data: serde_json::to_value(&hits).unwrap_or_default(),
    }
}

/// What an id, or the start of one, names among the rows.
#[derive(Debug, PartialEq, Eq)]
pub enum Found<'a> {
    One(&'a IndexRow),
    /// Every row it starts, in the rows' order.
    Many(Vec<&'a IndexRow>),
    None,
}

/// The shortest start of an id [`find`] takes for the id.
pub const PREFIX_CHARS: usize = 8;

/// The row whose id is `q`, else the rows whose id starts with `q` when `q` has at least
/// [`PREFIX_CHARS`] chars, ignoring case as a session's name does.
pub fn find<'a>(rows: &'a [IndexRow], q: &str) -> Found<'a> {
    if let Some(row) = rows.iter().find(|r| r.id == q) {
        return Found::One(row);
    }
    if q.chars().count() < PREFIX_CHARS {
        return Found::None;
    }
    let q = q.to_lowercase();
    let mut hits: Vec<&IndexRow> = rows
        .iter()
        .filter(|r| r.id.to_lowercase().starts_with(&q))
        .collect();
    match hits.len() {
        0 => Found::None,
        1 => Found::One(hits.remove(0)),
        _ => Found::Many(hits),
    }
}
