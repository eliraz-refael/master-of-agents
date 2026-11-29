//! The spike's own config, read and never changed: where the spike is, its brains, their
//! `.env` files, the account strings in their tables, and the account stores its hook is
//! installed in. Messages name files by file name only.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use moa_core::config::BrainName;
use moa_store::file_name_of;
use rusqlite::{Connection, OpenFlags};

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
            .filter(|p| read_settings(p).is_ok_and(|s| s.hooked))
            .collect();
        stores.sort();
        stores
    }
}

/// What a store's `settings.json` says about the spike: whether its hook is installed, and
/// the folder limits its setup wrote into `env`.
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

/// Reads `<store>/settings.json`. No file is no hook and no limits; one that isn't JSON is
/// an error.
pub fn read_settings(store: &Path) -> Result<StoreSettings, String> {
    let file = store.join("settings.json");
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(StoreSettings::default()),
        Err(_) => return Err("its settings.json couldn't be read".into()),
    };
    let s: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| "its settings.json isn't JSON".to_string())?;
    let hooked = s["hooks"].as_object().is_some_and(|events| {
        events
            .values()
            .filter_map(|groups| groups.as_array())
            .flatten()
            .filter_map(|g| g["hooks"].as_array())
            .flatten()
            .filter_map(|h| h["command"].as_str())
            .any(|c| c.contains(MARK) || c.contains(TRACK))
    });
    let env = |k: &str| s["env"][k].as_str().unwrap_or_default().to_string();
    // Colon-separated; an empty entry matches nothing in the spike (`moa_under`).
    let folders = |k: &str| {
        env(k)
            .split(':')
            .filter(|f| !f.is_empty())
            .map(PathBuf::from)
            .collect()
    };
    Ok(StoreSettings {
        hooked,
        brain: Some(env("MOA_ACCOUNT_BRAIN")).filter(|b| !b.is_empty()),
        except: folders("MOA_EXCEPT_UNDER"),
        only: folders("MOA_ONLY_UNDER"),
    })
}

/// What one spike brain DB says about accounts: the `sessions.account` strings, in the
/// order they first appear, and the accounts its setup skipped (`meta.setup_skipped`).
#[derive(Clone, Debug, Default)]
pub struct DbAccounts {
    pub sessions: Vec<String>,
    pub skipped: Vec<String>,
}

/// Reads [`DbAccounts`] from a spike DB, opened read-only.
pub fn read_db_accounts(db: &Path) -> Result<DbAccounts, String> {
    let unreadable = |_| format!("{} couldn't be read", file_name_of(db));
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(unreadable)?;
    conn.busy_timeout(Duration::from_millis(5000))
        .map_err(unreadable)?;
    let mut stmt = conn
        .prepare(
            "SELECT account FROM sessions WHERE trim(coalesce(account, '')) <> '' \
             GROUP BY account ORDER BY min(rowid)",
        )
        .map_err(unreadable)?;
    let sessions = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .and_then(|rows| rows.collect::<Result<Vec<_>, _>>())
        .map_err(unreadable)?;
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
        out.insert(key.to_string(), shell_word(value).ok_or(n)?);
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

/// One shell word, the value of an assignment, then nothing but blanks or a comment.
/// `None` for anything else.
fn shell_word(s: &str) -> Option<String> {
    let mut out: Vec<u8> = Vec::new();
    let mut it = s.chars().peekable();
    let push = |out: &mut Vec<u8>, c: char| {
        let mut buf = [0; 4];
        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
    };
    while let Some(c) = it.next() {
        match c {
            ' ' | '\t' => {
                let rest: String = it.collect();
                let rest = rest.trim_start_matches([' ', '\t']);
                if rest.is_empty() || rest.starts_with('#') {
                    break;
                }
                return None;
            }
            '\\' => push(&mut out, it.next()?),
            '\'' => loop {
                match it.next()? {
                    '\'' => break,
                    c => push(&mut out, c),
                }
            },
            '$' if it.peek() == Some(&'\'') => {
                it.next();
                ansi_c(&mut it, &mut out)?;
            }
            '"' | '$' | '`' | ';' | '&' | '|' | '<' | '>' | '(' | ')' => return None,
            c => push(&mut out, c),
        }
    }
    String::from_utf8(out).ok()
}

/// The rest of a `$'…'` word, up to its closing quote, with bash's escapes.
fn ansi_c(it: &mut std::iter::Peekable<std::str::Chars<'_>>, out: &mut Vec<u8>) -> Option<()> {
    let push = |out: &mut Vec<u8>, c: char| {
        let mut buf = [0; 4];
        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
    };
    // Up to `max` digits of `radix` that follow.
    fn digits(
        it: &mut std::iter::Peekable<std::str::Chars<'_>>,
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
