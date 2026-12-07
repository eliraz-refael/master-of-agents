//! moa's inbox from a panel: the tree's moa row opens the console in a tmux popup over the
//! tab you're on, as `Ctrl-a i` does. tmux is run on a thread of its own, never in the
//! panel's loop, which hears how it went.

use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;

use moa_core::cockpit::panel_env_of;
use moa_core::panel::{INBOX_SIZE, INBOX_TITLE, View};
use moa_core::state::PanelLaunch;
use moa_core::tmux::cmd::literal_format;

/// `display-popup`'s arguments for moa's inbox, the same popup as `Ctrl-a i`'s: `launch`'s
/// program running `moa panel console --once` for `brain`, with the panels' environment
/// (`panel_env_of`), at `home`. tmux expands `-d`, so the folder is kept literal; the
/// program and its arguments go as separate arguments, which tmux neither expands nor hands
/// a shell.
pub fn args(brain: &str, launch: &PanelLaunch, home: &Path) -> Vec<String> {
    let mut words: Vec<String> = ["display-popup", "-EE"]
        .into_iter()
        .chain(INBOX_SIZE.split_whitespace())
        .map(String::from)
        .collect();
    words.extend([
        "-d".to_string(),
        literal_format(&home.to_string_lossy()),
        "-T".to_string(),
        format!("#[fg=#88c0d0 bold] {INBOX_TITLE} "),
    ]);
    words.extend(panel_env_of(brain, launch));
    words.push(launch.exe.to_string_lossy().into_owned());
    words.extend(["panel", View::Console.word(), "--once", "--brain", brain].map(String::from));
    words
}

/// Runs `tmux` with `args` on a thread of its own; `done` hears `Ok` once it exits well,
/// else why: what it said (its first line) and its exit status, or why it couldn't start.
pub fn open(args: Vec<String>, done: impl FnOnce(Result<(), String>) + Send + 'static) {
    thread::spawn(move || {
        let ran = Command::new("tmux")
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output();
        done(match ran {
            Ok(out) if out.status.success() => Ok(()),
            Ok(out) => {
                let said = String::from_utf8_lossy(&out.stderr);
                Err(match said.lines().map(str::trim).find(|l| !l.is_empty()) {
                    Some(line) => format!("tmux: {line} ({})", out.status),
                    None => format!("tmux: {}", out.status),
                })
            }
            Err(e) => Err(format!("tmux: {e}")),
        });
    });
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use moa_core::state::PanelLaunch;

    use super::args;

    /// The same popup as `Ctrl-a i`'s: 70% by 70%, at home (kept literal: tmux expands
    /// `-d`), titled `moa`, with the panels' environment, running moa's own program as
    /// separate arguments, which tmux neither expands nor hands a shell.
    #[test]
    fn the_inbox_is_the_keys_popup() {
        let launch = PanelLaunch {
            exe: "/opt/moa #1/bin/moa".into(),
            env: vec![("MOA_ROOT".into(), "/r".into())],
        };
        assert_eq!(
            args("work", &launch, Path::new("/home/#me")),
            [
                "display-popup",
                "-EE",
                "-w",
                "70%",
                "-h",
                "70%",
                "-d",
                "/home/##me",
                "-T",
                "#[fg=#88c0d0 bold] moa ",
                "-e",
                "MOA_BRAIN=work",
                "-e",
                "MOA_NO_AUTOSTART=1",
                "-e",
                "MOA_ROOT=/r",
                "/opt/moa #1/bin/moa",
                "panel",
                "console",
                "--once",
                "--brain",
                "work",
            ]
        );
        let plain = PanelLaunch {
            exe: "/bin/moa".into(),
            env: Vec::new(),
        };
        let words = args("default", &plain, Path::new("/h"));
        assert!(
            !words.iter().any(|w| w.starts_with("MOA_ROOT")),
            "{words:?}"
        );
    }
}
