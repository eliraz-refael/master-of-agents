//! Whether Codex has a folder trusted: a read of the account's `config.toml`, never a write.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use moa_core::model::Trust;

/// Whether Codex has `root` trusted in `<store>/config.toml`, which is only read. No file is
/// [`Trust::NoEntry`]: Codex will ask. A file moa can't make sense of is [`Trust::Unknown`],
/// so it warns of nothing. Under `[projects]`, the key that is `root` once both are spelled
/// by `canonical` decides: `trust_level = "trusted"` is [`Trust::Trusted`], any other value
/// or shape is [`Trust::Unknown`], and no such key is [`Trust::NoEntry`].
pub fn trust(store: &Path, root: &Path, canonical: fn(&Path) -> PathBuf) -> Trust {
    let text = match std::fs::read_to_string(store.join("config.toml")) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Trust::NoEntry,
        Err(_) => return Trust::Unknown,
    };
    let Ok(config) = text.parse::<toml::Table>() else {
        return Trust::Unknown;
    };
    let projects = match config.get("projects") {
        None => return Trust::NoEntry,
        Some(toml::Value::Table(t)) => t,
        Some(_) => return Trust::Unknown,
    };
    let root = canonical(root);
    let Some((_, entry)) = projects
        .iter()
        .find(|(key, _)| canonical(Path::new(key)) == root)
    else {
        return Trust::NoEntry;
    };
    match entry.get("trust_level").and_then(toml::Value::as_str) {
        Some("trusted") => Trust::Trusted,
        _ => Trust::Unknown,
    }
}
