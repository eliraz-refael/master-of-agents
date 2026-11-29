//! The spike's own config, read and never changed: where the spike is, its brains, their
//! `.env` files, the account strings in their tables, and the account stores its hook is
//! installed in. Messages name files by file name only.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::str::Chars;

use moa_core::config::BrainName;
use moa_store::file_name_of;
use moa_store::import::{ImportError, read_spike};

/// Where the spike is, and the home its brains and accounts live in.
#[derive(Clone, Debug)]
pub struct SpikeHome {
    pub spike: PathBuf,
    pub home: PathBuf,
}

/// One of the spike's brains: its DB, its `.env` file and its scope file.
#[derive(Clone, Debug)]
pub struct SpikeBrainAt {
    pub name: BrainName,
    pub db: PathBuf,
    pub env_file: PathBuf,
    pub scope: PathBuf,
}

/// The spike's launcher, inside its folder.
const LAUNCHER: &str = "moa-proto/moa";

/// What every hook command the spike's setup installs ends with (`setup_hooks.py`).
const MARK: &str = "# moa-spike";

/// The spike's hook, as found in a command installed by hand before there was a marker.
const TRACK: &str = "master-chat/hooks/track.sh";

impl SpikeHome {
    /// The spike at `--spike DIR` (the folder holding `moa-proto/` and `master-chat/`), else
    /// the one whose launcher is the `moa` on `PATH`, links followed.
    pub fn find(
        spike: Option<&Path>,
        home: &Path,
        path_env: Option<&OsStr>,
    ) -> Result<SpikeHome, String> {
        let spike = match spike {
            Some(dir) => {
                if !dir.join(LAUNCHER).is_file() {
                    return Err(format!(
                        "{} isn't the spike's folder: it has no {LAUNCHER}",
                        file_name_of(dir)
                    ));
                }
                std::fs::canonicalize(dir)
                    .map_err(|_| format!("{} couldn't be read", file_name_of(dir)))?
            }
            None => {
                let moa = moa_platform::which("moa", path_env)
                    .ok_or("can't find the spike: no moa on your PATH; pass --spike DIR")?;
                let real = std::fs::canonicalize(&moa).unwrap_or(moa);
                real.parent()
                    .filter(|p| p.file_name() == Some(OsStr::new("moa-proto")))
                    .and_then(Path::parent)
                    .filter(|_| real.file_name() == Some(OsStr::new("moa")))
                    .map(Path::to_path_buf)
                    .ok_or("can't find the spike: the moa on your PATH isn't the spike's; pass --spike DIR")?
            }
        };
        Ok(SpikeHome {
            spike,
            home: home.to_path_buf(),
        })
    }

    /// The spike's brains that have a DB: the default brain, in the spike's own folder, then
    /// each `~/.local/share/moa/<b>/brain.db`, by name.
    pub fn brains(&self) -> Vec<SpikeBrainAt> {
        let config = self.home.join(".config/moa");
        let chat = self.spike.join("master-chat");
        let mut brains = vec![SpikeBrainAt {
            name: BrainName::default_brain(),
            db: chat.join("brain.db"),
            env_file: config.join("default.env"),
            scope: chat.join("private-scope.md"),
        }];
        let mut named: Vec<SpikeBrainAt> = std::fs::read_dir(self.home.join(".local/share/moa"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = BrainName::parse(e.file_name().to_str()?).ok()?;
                (name != BrainName::default_brain()).then(|| SpikeBrainAt {
                    db: e.path().join("brain.db"),
                    env_file: config.join(format!("{name}.env")),
                    scope: config.join(format!("{name}.md")),
                    name,
                })
            })
            .collect();
        named.sort_by(|a, b| a.name.cmp(&b.name));
        brains.extend(named);
        brains.retain(|b| b.db.is_file());
        brains
    }

    /// The account stores the spike's hook is installed in: `~/.claude` and each
    /// `~/.claude-*` folder whose `settings.json` has a hook command of the spike's, by path.
    pub fn hooked_stores(&self) -> Vec<PathBuf> {
        let mut stores: Vec<PathBuf> = std::fs::read_dir(&self.home)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| {
                let n = e.file_name();
                let n = n.to_string_lossy();
                n == ".claude" || n.starts_with(".claude-")
            })
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .filter(|p| match read_settings(p, &self.home) {
                Ok(s) => s.hooked,
                Err(e) => e.hooked(),
            })
            .collect();
        stores.sort();
        stores
    }
}

/// What a store's `settings.json` says about the spike: whether its hook is installed, and
/// the folder limits its hook runs with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoreSettings {
    pub hooked: bool,
    /// `MOA_ACCOUNT_BRAIN`: the brain the account's sessions go to.
    pub brain: Option<String>,
    /// `MOA_EXCEPT_UNDER`: the folders that stay with the moa that opens them.
    pub except: Vec<PathBuf>,
    /// `MOA_ONLY_UNDER`: the only folders the account's sessions are reported from.
    pub only: Vec<PathBuf>,
}

/// Why a store's `settings.json` can't say what its limits are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsError {
    Unreadable,
    NotJson,
    /// A hook command of the spike's that isn't plain enough to read its limits from.
    HookUnreadable,
    /// The hook command and `env` give different limits.
    Disagree,
}

impl SettingsError {
    pub fn says(self) -> &'static str {
        match self {
            SettingsError::Unreadable => "its settings.json couldn't be read",
            SettingsError::NotJson => "its settings.json isn't JSON",
            SettingsError::HookUnreadable => {
                "its moa hook command can't be read; set it up again with moactl setup"
            }
            SettingsError::Disagree => {
                "its moa hook command and its settings.json env give different folder limits; \
                 set it up again with moactl setup"
            }
        }
    }

    /// Whether the store has the spike's hook, though its limits can't be read.
    pub fn hooked(self) -> bool {
        matches!(
            self,
            SettingsError::HookUnreadable | SettingsError::Disagree
        )
    }
}

/// The limits one place gives: `MOA_ACCOUNT_BRAIN`, `MOA_EXCEPT_UNDER`, `MOA_ONLY_UNDER`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Limits {
    brain: Option<String>,
    except: Vec<PathBuf>,
    only: Vec<PathBuf>,
}

impl Limits {
    /// Sets `key` from its value, as `setup_hooks.py`'s `hook_state` reads it. Folders are
    /// colon-separated; an empty entry matches nothing in the spike (`moa_under`). `false`
    /// for another key.
    fn set(&mut self, key: &str, value: &str) -> bool {
        let folders = || {
            value
                .split(':')
                .filter(|f| !f.is_empty())
                .map(PathBuf::from)
                .collect()
        };
        match key {
            "MOA_ACCOUNT_BRAIN" => self.brain = Some(value.to_string()).filter(|b| !b.is_empty()),
            "MOA_EXCEPT_UNDER" => self.except = folders(),
            "MOA_ONLY_UNDER" => self.only = folders(),
            _ => return false,
        }
        true
    }
}

/// Reads `<store>/settings.json`. No file is no hook and no limits.
///
/// The limits are read where the spike's hook gets them: the `VAR=…` words before the
/// marker in its command, which is what `track.sh` runs with (`$HOME` expanded as bash
/// does). Only a command with none of them falls back to the copy in `env`, which setups
/// before the plugin didn't write. When both are there they must agree.
pub fn read_settings(store: &Path, home: &Path) -> Result<StoreSettings, SettingsError> {
    let file = store.join("settings.json");
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(StoreSettings::default()),
        Err(_) => return Err(SettingsError::Unreadable),
    };
    let s: serde_json::Value = serde_json::from_str(&text).map_err(|_| SettingsError::NotJson)?;
    let commands: Vec<&str> = s["hooks"]
        .as_object()
        .into_iter()
        .flat_map(|events| events.values())
        .filter_map(|groups| groups.as_array())
        .flatten()
        .filter_map(|g| g["hooks"].as_array())
        .flatten()
        .filter_map(|h| h["command"].as_str())
        .filter(|c| c.contains(MARK) || c.contains(TRACK))
        .collect();
    let mut from_command: Option<Limits> = None;
    for c in &commands {
        let prefix = c.split(MARK).next().unwrap_or_default();
        let words = shell_words(prefix, Some(home), false).ok_or(SettingsError::HookUnreadable)?;
        let mut limits = Limits::default();
        let mut any = false;
        for w in &words {
            if let Some((k, v)) = w.split_once('=') {
                any |= limits.set(k, v);
            }
        }
        if !any {
            continue;
        }
        match &from_command {
            Some(earlier) if *earlier != limits => return Err(SettingsError::Disagree),
            _ => from_command = Some(limits),
        }
    }
    let mut from_env = Limits::default();
    let mut env_any = false;
    for (k, v) in s["env"].as_object().into_iter().flatten() {
        if let Some(v) = v.as_str() {
            env_any |= from_env.set(k, v);
        }
    }
    let limits = match from_command {
        Some(c) if env_any && c != from_env => return Err(SettingsError::Disagree),
        Some(c) => c,
        None => from_env,
    };
    Ok(StoreSettings {
        hooked: !commands.is_empty(),
        brain: limits.brain,
        except: limits.except,
        only: limits.only,
    })
}

/// What one spike brain DB says about accounts: the `sessions.account` strings, in the
/// order they first appear, and the accounts its setup skipped (`meta.setup_skipped`).
#[derive(Clone, Debug, Default)]
pub struct DbAccounts {
    pub sessions: Vec<String>,
    pub skipped: Vec<String>,
}

/// Reads [`DbAccounts`] from a spike DB, opened read-only through `read_spike`, which leaves
/// no file beside it.
pub fn read_db_accounts(db: &Path) -> Result<DbAccounts, String> {
    read_spike(db, |conn, _| {
        let sessions = conn
            .prepare(
                "SELECT account FROM sessions WHERE trim(coalesce(account, '')) <> '' \
                 GROUP BY account ORDER BY min(rowid)",
            )?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        // A brain from before the meta table, or with no setup yet, skipped nobody.
        let skipped = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'setup_skipped'",
                [],
                |r| r.get::<_, String>(0),
            )
            .ok()
            .and_then(|v| serde_json::from_str::<Vec<String>>(&v).ok())
            .unwrap_or_default();
        Ok(DbAccounts { sessions, skipped })
    })
    .map_err(|e| match e {
        ImportError::Changed => e.to_string(),
        _ => format!("{} couldn't be read", file_name_of(db)),
    })
}

/// Reads a `<brain>.env` file as the spike's launcher wrote it (`printf 'K=%q\n'`, then
/// sourced by bash): `KEY=VALUE` lines whose value is plain text, `\` escapes, `'…'` and
/// `$'…'`, in any mix. Blank lines and `#` comments are skipped, and `export ` is allowed.
/// Anything bash would run or expand is refused: the error is the line's number, from 1.
pub fn read_env_file(text: &str) -> Result<BTreeMap<String, String>, usize> {
    let mut out = BTreeMap::new();
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        let line = line.trim_start_matches([' ', '\t']);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let (key, value) = line.split_once('=').ok_or(n)?;
        if !is_name(key) {
            return Err(n);
        }
        let mut words = shell_words(value, None, true).ok_or(n)?;
        if words.len() != 1 {
            return Err(n);
        }
        out.insert(key.to_string(), words.remove(0));
    }
    Ok(out)
}

/// A shell variable's name.
fn is_name(s: &str) -> bool {
    s.chars()
        .next()
        .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
        && s.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// Splits `s` into shell words as bash would: blanks between words, `\\` escapes, `'…'`,
/// `$'…'` and, from `#` at a word's start, a comment. `in_word` starts inside a word, as an
/// assignment's value does (`A=` is one empty word, `A=#x` is `#x`).
///
/// With `home`, `"…"` and `$HOME` (or `${HOME}`) are read too, as in a hook command; without
/// it, as in an `.env` file, they are refused. Anything else bash would run or expand is
/// refused: `None`.
fn shell_words(s: &str, home: Option<&Path>, in_word: bool) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut cur: Option<Vec<u8>> = in_word.then(Vec::new);
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            ' ' | '\t' => {
                if let Some(w) = cur.take() {
                    words.push(String::from_utf8(w).ok()?);
                }
            }
            '#' if cur.is_none() => break,
            c => {
                let w = cur.get_or_insert_with(Vec::new);
                match c {
                    '\\' => push(w, it.next()?),
                    '\'' => loop {
                        match it.next()? {
                            '\'' => break,
                            c => push(w, c),
                        }
                    },
                    '$' if it.peek() == Some(&'\'') => {
                        it.next();
                        ansi_c(&mut it, w)?;
                    }
                    '$' => w.extend_from_slice(dollar_home(&mut it, home?)?.as_bytes()),
                    '"' => double_quoted(&mut it, w, home?)?,
                    '`' | ';' | '&' | '|' | '<' | '>' | '(' | ')' => return None,
                    c => push(w, c),
                }
            }
        }
    }
    if let Some(w) = cur {
        words.push(String::from_utf8(w).ok()?);
    }
    Some(words)
}

fn push(out: &mut Vec<u8>, c: char) {
    let mut buf = [0; 4];
    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
}

/// After a `$`: `HOME` or `{HOME}`, as `home`. Any other expansion is `None`.
fn dollar_home<'h>(it: &mut Peekable<Chars<'_>>, home: &'h Path) -> Option<&'h str> {
    let braced = it.peek() == Some(&'{');
    if braced {
        it.next();
    }
    let mut name = String::new();
    while let Some(&c) = it
        .peek()
        .filter(|c| c.is_ascii_alphanumeric() || **c == '_')
    {
        name.push(c);
        it.next();
    }
    if braced && it.next() != Some('}') {
        return None;
    }
    (name == "HOME").then(|| home.to_str()).flatten()
}

/// The rest of a `"…"` word, up to its closing quote: `\\` escapes only `$`, `` ` ``, `"`
/// and itself, and `$HOME` expands.
fn double_quoted(it: &mut Peekable<Chars<'_>>, w: &mut Vec<u8>, home: &Path) -> Option<()> {
    loop {
        match it.next()? {
            '"' => return Some(()),
            '\\' => match it.next()? {
                c @ ('$' | '`' | '"' | '\\') => push(w, c),
                c => {
                    push(w, '\\');
                    push(w, c);
                }
            },
            '$' => w.extend_from_slice(dollar_home(it, home)?.as_bytes()),
            '`' => return None,
            c => push(w, c),
        }
    }
}

/// The rest of a `$'…'` word, up to its closing quote, with bash's escapes.
fn ansi_c(it: &mut Peekable<Chars<'_>>, out: &mut Vec<u8>) -> Option<()> {
    // Up to `max` digits of `radix` that follow.
    fn digits(
        it: &mut Peekable<Chars<'_>>,
        radix: u32,
        max: usize,
        first: Option<u32>,
    ) -> Option<u32> {
        let mut n = first;
        let mut count = usize::from(first.is_some());
        while count < max {
            let Some(d) = it.peek().and_then(|c| c.to_digit(radix)) else {
                break;
            };
            it.next();
            n = Some(n.unwrap_or(0) * radix + d);
            count += 1;
        }
        n
    }
    loop {
        match it.next()? {
            '\'' => return Some(()),
            '\\' => match it.next()? {
                'a' => out.push(0x07),
                'b' => out.push(0x08),
                'e' | 'E' => out.push(0x1b),
                'f' => out.push(0x0c),
                'n' => out.push(b'\n'),
                'r' => out.push(b'\r'),
                't' => out.push(b'\t'),
                'v' => out.push(0x0b),
                c @ ('\\' | '\'' | '"' | '?') => push(out, c),
                c @ '0'..='7' => {
                    let n = digits(it, 8, 3, c.to_digit(8))?;
                    out.push((n & 0xff) as u8);
                }
                'x' => out.push(digits(it, 16, 2, None)? as u8),
                'u' => push(out, char::from_u32(digits(it, 16, 4, None)?)?),
                'U' => push(out, char::from_u32(digits(it, 16, 8, None)?)?),
                'c' => {
                    let c = it.next()?;
                    if !c.is_ascii() {
                        return None;
                    }
                    out.push((c as u8) & 0x1f);
                }
                // bash keeps an escape it doesn't know as it is.
                c => {
                    out.push(b'\\');
                    push(out, c);
                }
            },
            c => push(out, c),
        }
    }
}
