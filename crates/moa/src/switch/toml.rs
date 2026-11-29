//! The moa.toml the switch proposes, from the spike's config (L4).
//!
//! - **Accounts** are the spike DBs' `sessions.account` strings, the brains' `MOA_ACCOUNT`
//!   and `MOA_OPEN_ACCOUNT`, and every store the spike's hook is installed in, each found
//!   by `AccountMap::resolve`, with the `--account` overrides as its explicit entries. One
//!   store is one account. Limits come from the store's `settings.json` `env`; the launcher
//!   is the account's name on `PATH`.
//! - **Brains** are the spike's: each has its DB as `spike_db`, and its moa's account from
//!   its `.env` file or `--moa-account`. The default brain's folders are the accounts'
//!   `except` folders (the spike's private roots); `--folders` replaces a brain's.
//! - **`setup.skipped`** is the union of the DBs' skipped accounts.
//!
//! Anything that can't be carried over is a refusal, one line each. Accounts are
//! `account #n` in refusals and in the view unless names are asked for.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use moa_core::config::{AccountName, BrainName, Config};
use moa_core::model::AgentKind;
use moa_platform::canonical;
use moa_store::accounts::{AccountMap, ResolvedAccount};
use moa_store::file_name_of;
use serde::Serialize;
use serde::ser::{SerializeMap, Serializer};

use super::Overrides;
use super::spike::{SpikeBrainAt, SpikeHome, read_db_accounts, read_env_file, read_settings};

#[derive(Clone, Debug)]
pub struct ProposedBrain {
    pub name: BrainName,
    pub folders: Vec<PathBuf>,
    pub moa_account: AccountName,
    pub open_account: Option<AccountName>,
    pub spike_db: PathBuf,
}

#[derive(Clone, Debug)]
pub struct ProposedAccount {
    pub name: AccountName,
    pub kind: AgentKind,
    pub store: PathBuf,
    pub launcher: Option<PathBuf>,
    pub brain: Option<BrainName>,
    pub except: Vec<PathBuf>,
    pub only: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct Proposal {
    pub brains: Vec<ProposedBrain>,
    pub accounts: Vec<ProposedAccount>,
    pub skipped: Vec<String>,
}

/// An account as first found: the name `resolve` gave it and its store, if any.
struct Found {
    name: String,
    kind: AgentKind,
    store: Option<PathBuf>,
}

/// The accounts found so far, in the order they were first mentioned: `account #n` is the
/// n-th.
struct Accounts {
    map: AccountMap,
    found: Vec<Found>,
    /// Two stores that would both be named the same: indexes into `found`.
    clashes: Vec<(usize, usize)>,
}

impl Accounts {
    fn new(home: &Path, overrides: &Overrides) -> Accounts {
        let map = overrides.accounts.iter().fold(
            AccountMap::new(home.to_path_buf()),
            |m, (name, store)| {
                let kind = if name == "codex" {
                    AgentKind::Codex
                } else {
                    AgentKind::Claude
                };
                m.with_kind(name.clone(), store.clone(), kind)
            },
        );
        Accounts {
            map,
            found: Vec::new(),
            clashes: Vec::new(),
        }
    }

    /// The account a spike account string (a name or a store's path) means, by index.
    fn mention(&mut self, spike_account: &str) -> usize {
        let r = self.map.resolve(spike_account);
        // `codex` resolves before any explicit entry: an override still gives it a store.
        let store = r.store.or_else(|| self.map.store_for(&r.name));
        let same_store = |f: &Found| match (&f.store, &store) {
            (Some(a), Some(b)) => canonical(a) == canonical(b),
            _ => false,
        };
        if let Some(i) = self.found.iter().position(same_store) {
            return i;
        }
        if let Some(i) = self.found.iter().position(|f| f.name == r.name) {
            match (&self.found[i].store, store) {
                (None, Some(s)) => self.found[i].store = Some(s),
                (Some(_), Some(s)) => {
                    self.found.push(Found {
                        name: r.name,
                        kind: r.kind,
                        store: Some(s),
                    });
                    let j = self.found.len() - 1;
                    self.clashes.push((i, j));
                    return j;
                }
                _ => {}
            }
            return i;
        }
        self.found.push(Found {
            name: r.name,
            kind: r.kind,
            store,
        });
        self.found.len() - 1
    }
}

/// `account #n`, or the account's name when names are shown.
fn label(names: bool, i: usize, name: &str) -> String {
    if names {
        name.to_string()
    } else {
        format!("account #{}", i + 1)
    }
}

/// A brain's facts from its `.env` file and DB, before the accounts are known.
struct BrainSeen<'a> {
    at: &'a SpikeBrainAt,
    moa_account: Option<usize>,
    open_account: Option<usize>,
}

/// What the spike's DBs, `.env` files and hooked stores mention, before any account is
/// checked: the accounts in the order they are first mentioned, each brain's, the skipped
/// accounts, and what couldn't be read.
struct Gathered<'a> {
    accounts: Accounts,
    seen: Vec<BrainSeen<'a>>,
    skipped: BTreeSet<String>,
    refusals: Vec<String>,
}

fn gather<'a>(home: &SpikeHome, brains: &'a [SpikeBrainAt], overrides: &Overrides) -> Gathered<'a> {
    let mut accounts = Accounts::new(&home.home, overrides);
    let mut seen = Vec::new();
    let mut skipped: BTreeSet<String> = BTreeSet::new();
    let mut refusals = Vec::new();
    for at in brains {
        match read_db_accounts(&at.db) {
            Ok(db) => {
                for a in &db.sessions {
                    accounts.mention(a);
                }
                skipped.extend(db.skipped);
            }
            Err(e) => refusals.push(e),
        }
        let file = file_name_of(&at.env_file);
        let env = match std::fs::read_to_string(&at.env_file) {
            Ok(text) => match read_env_file(&text) {
                Ok(env) => env,
                Err(n) => {
                    refusals.push(format!("{file} line {n} isn't understood"));
                    continue;
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
            Err(_) => {
                refusals.push(format!("{file} couldn't be read"));
                continue;
            }
        };
        let given = |k: &str| env.get(k).filter(|v| !v.is_empty()).cloned();
        let moa = overrides
            .moa_account
            .get(&at.name)
            .cloned()
            .or_else(|| given("MOA_ACCOUNT"));
        seen.push(BrainSeen {
            at,
            moa_account: moa.map(|a| accounts.mention(&a)),
            open_account: given("MOA_OPEN_ACCOUNT").map(|a| accounts.mention(&a)),
        });
    }
    for store in home.hooked_stores() {
        accounts.mention(&store.to_string_lossy());
    }
    for (name, _) in &overrides.accounts {
        accounts.mention(name);
    }
    Gathered {
        accounts,
        seen,
        skipped,
        refusals,
    }
}

impl Gathered<'_> {
    /// The accounts in `account #n` order, with the stores they were found at.
    fn numbering(&self) -> Vec<ResolvedAccount> {
        self.accounts
            .found
            .iter()
            .map(|f| ResolvedAccount {
                name: f.name.clone(),
                store: f.store.clone(),
                kind: f.kind,
            })
            .collect()
    }
}

/// What [`Proposal::build`] found: the proposal, or every reason the switch can't carry the
/// spike's config over; and the accounts in `account #n` order either way.
pub struct Built {
    pub proposal: Result<Proposal, Vec<String>>,
    /// The accounts the spike mentions, in `account #n` order, each with the store it was
    /// found at (if any): the numbers the refusals use, known even when the proposal is
    /// refused. A proposal's accounts are these, in this order.
    pub numbering: Vec<ResolvedAccount>,
}

impl Proposal {
    /// The moa.toml for the spike at `home` with these `brains`, or every reason the switch
    /// can't carry the spike's config over, with the accounts' numbering. `path_env` is where
    /// launchers are looked for; `names` shows account names in the refusals.
    pub fn build(
        home: &SpikeHome,
        brains: &[SpikeBrainAt],
        overrides: &Overrides,
        path_env: Option<&OsStr>,
        names: bool,
    ) -> Built {
        let gathered = gather(home, brains, overrides);
        let numbering = gathered.numbering();
        Built {
            proposal: Self::from_gathered(gathered, home, brains, overrides, path_env, names),
            numbering,
        }
    }

    fn from_gathered(
        gathered: Gathered<'_>,
        home: &SpikeHome,
        brains: &[SpikeBrainAt],
        overrides: &Overrides,
        path_env: Option<&OsStr>,
        names: bool,
    ) -> Result<Proposal, Vec<String>> {
        if brains.is_empty() {
            return Err(vec![
                "the spike has no brains: no brain.db in its master-chat folder or in ~/.local/share/moa"
                    .into(),
            ]);
        }
        let mut refusals = Vec::new();
        let known: BTreeSet<&BrainName> = brains.iter().map(|b| &b.name).collect();
        for (flag, b) in overrides
            .folders
            .keys()
            .map(|b| ("--folders", b))
            .chain(overrides.moa_account.keys().map(|b| ("--moa-account", b)))
        {
            if !known.contains(b) {
                refusals.push(format!(
                    "{flag} names the {b} brain, which the spike doesn't have"
                ));
            }
        }

        let Gathered {
            accounts,
            seen,
            skipped,
            refusals: more,
        } = gathered;
        refusals.extend(more);

        for &(i, j) in &accounts.clashes {
            refusals.push(format!(
                "{} and {} have different folders but the same name; pass --account NAME=STORE for one",
                label(names, i, &accounts.found[i].name),
                label(names, j, &accounts.found[j].name),
            ));
        }
        let mut proposed: Vec<ProposedAccount> = Vec::new();
        for (i, f) in accounts.found.iter().enumerate() {
            let who = label(names, i, &f.name);
            let flag_name = if names { f.name.as_str() } else { "NAME" };
            let hint = if names {
                ""
            } else {
                " (--names shows the name)"
            };
            let Some(store) = &f.store else {
                refusals.push(format!(
                    "{who} has no folder moa can find; pass --account {flag_name}=STORE{hint}"
                ));
                continue;
            };
            let Ok(name) = AccountName::parse(&f.name) else {
                refusals.push(format!(
                    "{who}'s name can't be used in moa.toml; pass --account NAME=STORE for its folder"
                ));
                continue;
            };
            let settings = match read_settings(store, &home.home) {
                Ok(s) => s,
                Err(e) => {
                    // The store's path only with names: it carries the login name.
                    let whose = if names {
                        format!("{who} ({})", store.display())
                    } else {
                        who
                    };
                    refusals.push(format!("{whose}: {}", e.says()));
                    continue;
                }
            };
            let brain = match settings.brain.as_deref().map(BrainName::parse) {
                None => None,
                Some(Ok(b)) if known.contains(&b) || b == BrainName::default_brain() => Some(b),
                Some(_) => {
                    refusals.push(format!(
                        "{who} sends its sessions to a brain the spike doesn't have (MOA_ACCOUNT_BRAIN in its settings.json)"
                    ));
                    continue;
                }
            };
            // The spike's hook reads MOA_EXCEPT_UNDER only with MOA_ACCOUNT_BRAIN, and
            // MOA_ONLY_UNDER only without it.
            let (except, only) = match brain {
                Some(_) => (settings.except, Vec::new()),
                None => (Vec::new(), settings.only),
            };
            proposed.push(ProposedAccount {
                launcher: moa_platform::which(name.as_str(), path_env),
                name,
                kind: f.kind,
                store: store.clone(),
                brain,
                except,
                only,
            });
        }

        let mut default_folders: Vec<PathBuf> = Vec::new();
        for f in proposed.iter().flat_map(|a| &a.except) {
            if !default_folders.contains(f) {
                default_folders.push(f.clone());
            }
        }
        let name_of = |i: usize| AccountName::parse(&accounts.found[i].name).ok();
        let mut proposed_brains = Vec::new();
        for s in &seen {
            let b = &s.at.name;
            let Some(moa_account) = s.moa_account.and_then(name_of) else {
                if s.moa_account.is_none() {
                    refusals.push(format!(
                        "the {b} brain's {} has no MOA_ACCOUNT; pass --moa-account {b}=NAME",
                        file_name_of(&s.at.env_file)
                    ));
                }
                continue;
            };
            let folders = match overrides.folders.get(b) {
                Some(f) => f.clone(),
                None if *b == BrainName::default_brain() => default_folders.clone(),
                None => Vec::new(),
            };
            proposed_brains.push(ProposedBrain {
                name: b.clone(),
                folders,
                moa_account,
                open_account: s.open_account.and_then(name_of),
                spike_db: s.at.db.clone(),
            });
        }

        if !refusals.is_empty() {
            return Err(refusals);
        }
        let proposal = Proposal {
            brains: proposed_brains,
            accounts: proposed,
            // A name moa can't use is only the setup's memory of a question: left out.
            skipped: skipped
                .into_iter()
                .filter(|n| AccountName::parse(n).is_ok())
                .collect(),
        };
        if proposal.paths().any(|p| p.to_str().is_none()) {
            return Err(vec![
                "a folder in the spike's config has a name moa.toml can't hold".into(),
            ]);
        }
        if let Err(e) = Config::parse(&proposal.to_toml(), &home.home) {
            let mut line = format!("the moa.toml it would write doesn't load: {e}");
            if !names {
                line = proposal.hide_names(&line);
            }
            return Err(vec![line]);
        }
        Ok(proposal)
    }

    fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.brains
            .iter()
            .flat_map(|b| b.folders.iter().chain([&b.spike_db]))
            .chain(self.accounts.iter().flat_map(|a| {
                [&a.store]
                    .into_iter()
                    .chain(&a.launcher)
                    .chain(&a.except)
                    .chain(&a.only)
            }))
    }

    /// The account names in `account #n` order: `accounts`, then the `skipped` names that
    /// are no account.
    pub fn numbered(&self) -> Vec<&str> {
        let extra = self
            .skipped
            .iter()
            .filter(|n| !self.accounts.iter().any(|a| a.name.as_str() == *n));
        self.accounts
            .iter()
            .map(|a| a.name.as_str())
            .chain(extra.map(String::as_str))
            .collect()
    }

    /// `account #n` for an account name: its place in [`Proposal::numbered`].
    fn label_of(&self, name: &str) -> String {
        let numbered = self.numbered();
        let i = numbered
            .iter()
            .position(|n| *n == name)
            .unwrap_or(numbered.len());
        label(false, i, name)
    }

    /// The folders the proposal names (brains' `folders`, then accounts' `except` and
    /// `only`), each once: `folder #n` is the n-th.
    fn folders(&self) -> Vec<&PathBuf> {
        let mut out: Vec<&PathBuf> = Vec::new();
        let all = self.brains.iter().flat_map(|b| &b.folders).chain(
            self.accounts
                .iter()
                .flat_map(|a| a.except.iter().chain(&a.only)),
        );
        for f in all {
            if !out.contains(&f) {
                out.push(f);
            }
        }
        out
    }

    /// `folder #n` for a folder of the proposal's.
    fn folder_label(&self, f: &Path) -> String {
        let n = self.folders().iter().position(|x| x.as_path() == f);
        format!("folder #{}", n.map_or(0, |n| n + 1))
    }

    /// `text` with every account name, store, launcher, folder and spike DB in it replaced
    /// by its label, longest first.
    fn hide_names(&self, text: &str) -> String {
        let shown = |p: &Path| p.display().to_string();
        let mut words: Vec<(String, String)> = self
            .accounts
            .iter()
            .flat_map(|a| {
                let l = self.label_of(a.name.as_str());
                [
                    Some((shown(&a.store), format!("{l}'s store"))),
                    a.launcher
                        .as_deref()
                        .map(|p| (shown(p), format!("{l}'s launcher"))),
                    Some((a.name.as_str().to_string(), l)),
                ]
                .into_iter()
                .flatten()
            })
            .chain(self.skipped.iter().map(|n| (n.clone(), self.label_of(n))))
            .chain(
                self.folders()
                    .into_iter()
                    .map(|f| (shown(f), self.folder_label(f))),
            )
            .chain(
                self.brains
                    .iter()
                    .map(|b| (shown(&b.spike_db), "(the spike's DB)".to_string())),
            )
            .collect();
        words.retain(|(w, _)| !w.is_empty());
        words.sort_by_key(|(w, _)| std::cmp::Reverse(w.len()));
        // One pass, longest match first at each place: a label put in is never matched
        // again, so a name that is part of a label (or of another name) can't garble it.
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            match words.iter().find(|(w, _)| rest.starts_with(w.as_str())) {
                Some((w, l)) => {
                    out.push_str(l);
                    rest = &rest[w.len()..];
                }
                None => {
                    out.push(c);
                    rest = &rest[c.len_utf8()..];
                }
            }
        }
        out
    }

    /// The moa.toml text, as the switch writes it.
    pub fn to_toml(&self) -> String {
        self.file(&|n| n.to_string(), true).to_toml()
    }

    /// The moa.toml for the user to read. Without `names`, accounts are `account #n`,
    /// folders `folder #n`, and stores, launchers and spike DBs are hidden: that view can be
    /// shared, and a path carries the login name.
    pub fn render(&self, names: bool) -> String {
        if names {
            return format!("# moa.toml, from the spike's config\n{}", self.to_toml());
        }
        let text = self.file(&|n| self.label_of(n), false).to_toml();
        format!(
            "# moa.toml, from the spike's config\n\
             # accounts and folders are numbered and paths hidden; --names shows them\n{text}"
        )
    }

    fn file(&self, name: &dyn Fn(&str) -> String, shown: bool) -> FileOut {
        let path = |p: &Path| p.to_string_lossy().into_owned();
        let folder = |p: &Path| {
            if shown { path(p) } else { self.folder_label(p) }
        };
        let paths = |v: &[PathBuf]| v.iter().map(|p| folder(p)).collect();
        FileOut {
            brains: Ordered(
                self.brains
                    .iter()
                    .map(|b| {
                        let out = BrainOut {
                            folders: paths(&b.folders),
                            moa_account: name(b.moa_account.as_str()),
                            open_account: b.open_account.as_ref().map(|a| name(a.as_str())),
                            spike_db: if shown {
                                path(&b.spike_db)
                            } else {
                                "(the spike's DB)".into()
                            },
                        };
                        (b.name.to_string(), out)
                    })
                    .collect(),
            ),
            accounts: Ordered(
                self.accounts
                    .iter()
                    .map(|a| {
                        let out = AccountOut {
                            kind: a.kind.as_str(),
                            store: if shown {
                                path(&a.store)
                            } else {
                                "(hidden)".into()
                            },
                            launcher: a.launcher.as_ref().map(|l| {
                                if shown {
                                    path(l)
                                } else {
                                    "(on PATH, hidden)".into()
                                }
                            }),
                            brain: a.brain.as_ref().map(ToString::to_string),
                            except: paths(&a.except),
                            only: paths(&a.only),
                        };
                        (name(a.name.as_str()), out)
                    })
                    .collect(),
            ),
            setup: (!self.skipped.is_empty()).then(|| SetupOut {
                skipped: self.skipped.iter().map(|n| name(n)).collect(),
            }),
        }
    }
}

#[derive(Serialize)]
struct FileOut {
    brains: Ordered<BrainOut>,
    accounts: Ordered<AccountOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    setup: Option<SetupOut>,
}

impl FileOut {
    fn to_toml(&self) -> String {
        ::toml::to_string(self).expect("moa.toml holds only strings, arrays and tables")
    }
}

#[derive(Serialize)]
struct BrainOut {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    folders: Vec<String>,
    moa_account: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    open_account: Option<String>,
    spike_db: String,
}

#[derive(Serialize)]
struct AccountOut {
    kind: &'static str,
    store: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    launcher: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    brain: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    except: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    only: Vec<String>,
}

#[derive(Serialize)]
struct SetupOut {
    skipped: Vec<String>,
}

/// A table whose keys keep their order: the default brain first, accounts by `#n`.
struct Ordered<T>(Vec<(String, T)>);

impl<T: Serialize> Serialize for Ordered<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in &self.0 {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}
