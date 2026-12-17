//! Popups from a panel: the tree's moa row opens moa's inbox (the console) in a tmux popup
//! over the tab you're on, as `Ctrl-a i` does, and the tree's and the projects view's `w`
//! the new-worktree popup. tmux is run on a thread of its own, never in the panel's loop,
//! which hears how it went.

use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;

use moa_core::cockpit::panel_env_of;
use moa_core::panel::{View, popup_title};
use moa_core::state::PanelLaunch;
use moa_core::tmux::cmd::literal_format;

/// `display-popup`'s arguments for `view`'s popup, the same as its `Ctrl-a` key's: of `size`
/// (its `-w` and `-h`) titled `title`, `launch`'s program running `moa panel <view> --once`
/// for `brain`, then `more`, with the panels' environment (`panel_env_of`), at `home`. tmux
/// expands `-d`, so the folder is kept literal; the program and its arguments go as
/// separate arguments, which tmux neither expands nor hands a shell.
pub fn args(
    brain: &str,
    launch: &PanelLaunch,
    home: &Path,
    view: View,
    size: &str,
    title: &str,
    more: &[String],
) -> Vec<String> {
    let mut words: Vec<String> = ["display-popup", "-EE"]
        .into_iter()
        .chain(size.split_whitespace())
        .map(String::from)
        .collect();
    words.extend([
        "-d".to_string(),
        literal_format(&home.to_string_lossy()),
        "-T".to_string(),
        popup_title(title),
    ]);
    words.extend(panel_env_of(brain, launch));
    words.push(launch.exe.to_string_lossy().into_owned());
    words.extend(["panel", view.word(), "--once", "--brain", brain].map(String::from));
    words.extend(more.iter().cloned());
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

    use moa_core::panel::{INBOX_SIZE, INBOX_TITLE, View, WORKTREE_SIZE, WORKTREE_TITLE};
    use moa_core::state::PanelLaunch;

    use super::args;

    /// The same popup as `Ctrl-a i`'s, word for word as it was before the builder took a
    /// view: 70% by 70%, at home (kept literal: tmux expands `-d`), titled `moa`, with the
    /// panels' environment, running moa's own program as separate arguments, which tmux
    /// neither expands nor hands a shell.
    #[test]
    fn the_inbox_popups_arguments_are_what_they_were() {
        let launch = PanelLaunch {
            exe: "/opt/moa #1/bin/moa".into(),
            env: vec![("MOA_ROOT".into(), "/r".into())],
        };
        let inbox = |brain: &str, launch: &PanelLaunch, home: &str| {
            let home = Path::new(home);
            args(
                brain,
                launch,
                home,
                View::Console,
                INBOX_SIZE,
                INBOX_TITLE,
                &[],
            )
        };
        assert_eq!(
            inbox("work", &launch, "/home/#me"),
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
        let words = inbox("default", &plain, "/h");
        assert!(
            !words.iter().any(|w| w.starts_with("MOA_ROOT")),
            "{words:?}"
        );
    }

    /// The new-worktree popup from a panel's `w`: its own size and title, `moa panel
    /// worktree --once`, and the row's project after the brain, as `--project ID`.
    #[test]
    fn the_worktree_popups_arguments_carry_the_project() {
        let launch = PanelLaunch {
            exe: "/bin/moa".into(),
            env: Vec::new(),
        };
        let more = ["--project".to_string(), "7".to_string()];
        let home = Path::new("/h");
        assert_eq!(
            args(
                "default",
                &launch,
                home,
                View::Worktree,
                WORKTREE_SIZE,
                WORKTREE_TITLE,
                &more
            ),
            [
                "display-popup",
                "-EE",
                "-w",
                "70%",
                "-h",
                "50%",
                "-d",
                "/h",
                "-T",
                "#[fg=#88c0d0 bold] ⑂ new worktree ",
                "-e",
                "MOA_BRAIN=default",
                "-e",
                "MOA_NO_AUTOSTART=1",
                "/bin/moa",
                "panel",
                "worktree",
                "--once",
                "--brain",
                "default",
                "--project",
                "7",
            ]
        );
    }
}
