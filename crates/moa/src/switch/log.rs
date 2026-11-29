//! What `moa switch` tells the user as it goes: each line on stdout and, stamped with the
//! time, in `~/.local/state/moa/logs/switch.log` (call 30), so a switch that stopped can be
//! read back. Lines name steps, brains, counts and pane ids, never a record's text.

use std::fs::File;
use std::io::Write;

use moa_platform::{Paths, ensure_private_dir};

pub struct SwitchLog {
    /// `None` when the log couldn't be opened: the lines still go to stdout.
    file: Option<File>,
}

impl SwitchLog {
    /// Opens `switch.log` to append, making the log folder (private) when it's missing.
    pub fn open(paths: &Paths) -> SwitchLog {
        use std::os::unix::fs::OpenOptionsExt;
        let file = ensure_private_dir(&paths.log_dir()).ok().and_then(|()| {
            File::options()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(paths.log_dir().join("switch.log"))
                .ok()
        });
        SwitchLog { file }
    }

    /// `text` in the log only: a closing line the caller prints itself.
    pub fn file_only(&self, text: &str) {
        if let Some(mut f) = self.file.as_ref() {
            let at = jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ");
            let _ = writeln!(f, "{at} {text}");
        }
    }

    /// `text` on stdout and in the log. A closed pipe or a full disk is no reason to stop
    /// the switch half-way.
    pub fn line(&self, text: &str) {
        let _ = writeln!(std::io::stdout(), "{text}");
        if let Some(mut f) = self.file.as_ref() {
            let at = jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ");
            let _ = writeln!(f, "{at} {text}");
        }
    }
}
