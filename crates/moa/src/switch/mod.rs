//! `moa switch`: the move from the spike to v1, and back. For now, the moa.toml the switch
//! would write, from the spike's own config (L4).

pub mod spike;
pub mod toml;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use moa_core::config::BrainName;
use moa_store::accounts::AccountMap;

/// What the switch's flags change in the moa.toml it proposes.
#[derive(Clone, Debug, Default)]
pub struct Overrides {
    /// `--account NAME=STORE`: the account that store belongs to.
    pub accounts: Vec<(String, PathBuf)>,
    /// `--folders B=DIR[:DIR]`: brain B's folders, in place of the proposed ones.
    pub folders: BTreeMap<BrainName, Vec<PathBuf>>,
    /// `--moa-account B=NAME`: the account brain B's moa runs on, over its `.env` file's.
    pub moa_account: BTreeMap<BrainName, String>,
}

impl Overrides {
    /// Parses the flags' values, expanding a leading `~` against `home`. An error never
    /// echoes the value, which can name an account.
    pub fn from_flags(
        accounts: &[String],
        folders: &[String],
        moa_account: &[String],
        home: &Path,
    ) -> Result<Overrides, String> {
        let mut o = Overrides::default();
        for flag in accounts {
            o.accounts
                .push(AccountMap::parse_flag(flag, home).map_err(|e| format!("--account: {e}"))?);
        }
        for flag in folders {
            let (b, dirs) = brain_flag(flag, "--folders", "B=DIR[:DIR]")?;
            let dirs = dirs
                .split(':')
                .filter(|d| !d.is_empty())
                .map(|d| expand_tilde(d, home))
                .collect();
            o.folders.insert(b, dirs);
        }
        for flag in moa_account {
            let (b, name) = brain_flag(flag, "--moa-account", "B=NAME")?;
            if name.is_empty() {
                return Err("--moa-account needs an account after the =".into());
            }
            o.moa_account.insert(b, name.to_string());
        }
        Ok(o)
    }
}

/// A `B=…` flag's brain and the rest.
fn brain_flag<'a>(flag: &'a str, what: &str, form: &str) -> Result<(BrainName, &'a str), String> {
    let (b, rest) = flag
        .split_once('=')
        .ok_or_else(|| format!("{what} is written {form}"))?;
    let b = BrainName::parse(b).map_err(|_| format!("{what}: that isn't a brain's name"))?;
    Ok((b, rest))
}

fn expand_tilde(s: &str, home: &Path) -> PathBuf {
    match s.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if s == "~" => home.to_path_buf(),
        None => PathBuf::from(s),
    }
}
