//! Which agent store a spike `account` value means, and the stable `#n` numbers reports use
//! in place of account names.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};

use moa_core::config::Config;
use moa_core::model::AgentKind;

/// An account as moa knows it. `store` is the agent's data directory when there is one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ResolvedAccount {
    pub name: String,
    pub store: Option<PathBuf>,
    pub kind: AgentKind,
}

/// The accounts the user named, the home directory to look in, the numbers given out in
/// advance, and the order in which accounts were first mentioned.
#[derive(Debug)]
pub struct AccountMap {
    home: PathBuf,
    explicit: Vec<(String, PathBuf, AgentKind)>,
    /// Names numbered before any mention ([`AccountMap::with_numbering`]): `#1` is the first.
    numbering: Vec<String>,
    seen: RefCell<Vec<String>>,
}

fn same_path(a: &Path, b: &Path) -> bool {
    a == b
        || match (fs::canonicalize(a), fs::canonicalize(b)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
}

impl AccountMap {
    pub fn new(home: PathBuf) -> Self {
        Self {
            home,
            explicit: Vec::new(),
            numbering: Vec::new(),
            seen: RefCell::new(Vec::new()),
        }
    }

    /// One explicit entry per account in `moa.toml`.
    pub fn from_config(config: &Config, home: &Path) -> Self {
        config
            .accounts
            .iter()
            .fold(Self::new(home.to_path_buf()), |m, (name, a)| {
                m.with_kind(name.as_str(), a.store.clone(), a.kind)
            })
    }

    /// Adds an explicit `name` for the agent store at `store`.
    pub fn with(self, name: impl Into<String>, store: PathBuf) -> Self {
        self.with_kind(name, store, AgentKind::Claude)
    }

    /// Adds an explicit `name` for the store at `store`, run by an agent of `kind`.
    pub fn with_kind(mut self, name: impl Into<String>, store: PathBuf, kind: AgentKind) -> Self {
        self.explicit.push((name.into(), store, kind));
        self
    }

    /// Parses a `NAME=STORE` flag, expanding a leading `~`. The error never echoes the input.
    pub fn parse_flag(s: &str, home: &Path) -> Result<(String, PathBuf), String> {
        let Some((name, store)) = s.split_once('=') else {
            return Err("an account is written NAME=STORE".to_string());
        };
        if name.is_empty() || store.is_empty() {
            return Err("an account needs both a name and a store".to_string());
        }
        Ok((name.to_string(), expand_tilde(store, home)))
    }

    fn explicit_owning(&self, dir: &Path) -> Option<&(String, PathBuf, AgentKind)> {
        self.explicit.iter().find(|(_, s, _)| same_path(s, dir))
    }

    /// Works out which account a spike `account` value means.
    pub fn resolve(&self, spike_account: &str) -> ResolvedAccount {
        let claude = |name: &str, store: Option<PathBuf>| ResolvedAccount {
            name: name.to_string(),
            store,
            kind: AgentKind::Claude,
        };
        let explicit = |(name, store, kind): &(String, PathBuf, AgentKind)| ResolvedAccount {
            name: name.clone(),
            store: Some(store.clone()),
            kind: *kind,
        };
        if spike_account == "codex" {
            return ResolvedAccount {
                name: "codex".into(),
                store: None,
                kind: AgentKind::Codex,
            };
        }
        if let Some(e) = self.explicit.iter().find(|(n, _, _)| n == spike_account) {
            return explicit(e);
        }
        if spike_account.starts_with('/') || spike_account.starts_with('~') {
            let path = expand_tilde(spike_account, &self.home);
            if let Some(e) = self.explicit_owning(&path) {
                return explicit(e);
            }
            let base = path
                .file_name()
                .map(|b| b.to_string_lossy().into_owned())
                .unwrap_or_default();
            let name = base.strip_prefix('.').unwrap_or(&base);
            let store = path.is_dir().then_some(path.clone());
            return claude(name, store);
        }
        let dotted = self.home.join(format!(".{spike_account}"));
        if dotted.is_dir() {
            if let Some(e) = self.explicit_owning(&dotted) {
                return explicit(e);
            }
            return claude(spike_account, Some(dotted));
        }
        claude(spike_account, None)
    }

    /// The agent store of an account name: an explicit entry, else `<home>/.<name>` if it
    /// is a directory.
    pub fn store_for(&self, name: &str) -> Option<PathBuf> {
        if let Some((_, s, _)) = self.explicit.iter().find(|(n, _, _)| n == name) {
            return Some(s.clone());
        }
        let dotted = self.home.join(format!(".{name}"));
        dotted.is_dir().then_some(dotted)
    }

    /// Numbers these names `#1`, `#2`, … in this order before any is mentioned, so reports
    /// from several maps agree. A name not among them is numbered after them, in first-seen
    /// order. Only a mention puts a name in [`AccountMap::seen`].
    pub fn with_numbering<S: Into<String>>(mut self, order: impl IntoIterator<Item = S>) -> Self {
        for name in order {
            let name = name.into();
            if !self.numbering.contains(&name) {
                self.numbering.push(name);
            }
        }
        self
    }

    /// The 1-based number reports use for an account name: its place in the numbering given
    /// in advance, else after those, in first-seen order. Records the mention.
    pub fn index_of(&self, name: &str) -> usize {
        let mut seen = self.seen.borrow_mut();
        if !seen.iter().any(|n| n == name) {
            seen.push(name.to_string());
        }
        self.number(&seen, name)
    }

    fn number(&self, seen: &[String], name: &str) -> usize {
        if let Some(i) = self.numbering.iter().position(|n| n == name) {
            return i + 1;
        }
        let after = seen
            .iter()
            .filter(|n| !self.numbering.contains(n))
            .position(|n| n == name)
            .unwrap_or(0);
        self.numbering.len() + after + 1
    }

    /// The account names mentioned so far, in the order first mentioned.
    pub fn seen(&self) -> Vec<String> {
        self.seen.borrow().clone()
    }

    /// The accounts mentioned so far with their numbers, by number.
    pub fn seen_numbered(&self) -> Vec<(usize, String)> {
        let seen = self.seen.borrow();
        let mut out: Vec<(usize, String)> = seen
            .iter()
            .map(|n| (self.number(&seen, n), n.clone()))
            .collect();
        out.sort();
        out
    }
}

/// Expands a leading `~` or `~/` against `home`; any other text is a path as it is.
pub fn expand_tilde(s: &str, home: &Path) -> PathBuf {
    if s == "~" {
        home.to_path_buf()
    } else if let Some(rest) = s.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(s)
    }
}
