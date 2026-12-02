//! The spike's terminal servers as the switch sees them: what runs in them at step 1, the
//! console it stops at step 4, the setup it takes off at step 6 and the panels it ends at
//! step 7. A brain's server is the one v1 will adopt (`Paths::tmux_socket`): `-L moa` and
//! `-L moa-<b>` for the real home, as the spike names them; the sandbox's own folder in a
//! sandbox (L9).

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use moa_core::config::BrainName;
use moa_platform::{Paths, Spawner, TmuxSocket};
use moa_tmux::whole;

use super::spike::read_env_file;

/// One pane of a spike server at step 1: its id (`%N`), its process, its `@moa_panel` tag
/// (empty for an agent in a window of its own) and its session's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneRow {
    pub pane: String,
    pub pid: u32,
    pub panel: String,
    pub session: String,
}

/// A brain's spike server at step 1. No panes: no server was running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanesSnapshot {
    pub brain: BrainName,
    pub panes: Vec<PaneRow>,
}

impl PanesSnapshot {
    pub fn running(&self) -> bool {
        !self.panes.is_empty()
    }

    /// The spike's moa: the panes tagged `console`.
    pub fn consoles(&self) -> impl Iterator<Item = &PaneRow> {
        self.panes.iter().filter(|p| p.panel == "console")
    }

    /// The panes the switch must never end and whose processes must stay: agents in windows
    /// of their own (no tag), and the agent in the cockpit's spot (`agent`).
    pub fn agents(&self) -> impl Iterator<Item = &PaneRow> {
        self.panes
            .iter()
            .filter(|p| p.panel.is_empty() || p.panel == "agent")
    }
}

/// What the spike's console shows while its moa takes a turn (`console.py`).
const THINKING: &str = "moa is thinking";

/// The hooks the spike's `tmux.conf` sets to wake its panels.
const WAKE: &str = "@moa_wake";

/// The format step 1 lists every pane in.
const SNAPSHOT_FORMAT: &str = "#{pane_id}\t#{pane_pid}\t#{@moa_panel}\t#{session_name}";

/// A brain's spike server, reached with the tmux found on `PATH`.
pub struct Server {
    tmux: PathBuf,
    socket: TmuxSocket,
}

impl Server {
    pub fn of(paths: &Paths, brain: &BrainName, tmux: &Path) -> Result<Server, String> {
        let socket = paths
            .tmux_socket(brain.as_str())
            .map_err(|e| format!("the {brain} brain's terminal server can't be named: {e}"))?;
        Ok(Server {
            tmux: tmux.to_path_buf(),
            socket,
        })
    }

    /// Runs one command on the server: its stdout, trailing newlines trimmed, or its stderr's
    /// first line. The switch's own environment, as the spike's launcher had it.
    pub fn run(&self, args: &[&str]) -> Result<String, String> {
        self.run_with(args, None)
    }

    /// The lines of `args…` followed by `format`, each read whole: tmux can cut a line short
    /// under load, and such an answer is asked for again ([`whole::read`]). `args` only ask.
    pub fn listed(&self, args: &[&str], format: &str) -> Result<Vec<String>, String> {
        whole::read(|all| self.run(all), args, format)?.map_err(|cut| cut.to_string())
    }

    /// [`Server::run`], with `input` on its stdin.
    fn run_with(&self, args: &[&str], input: Option<&str>) -> Result<String, String> {
        let mut cmd = Command::new(&self.tmux);
        cmd.arg("-u")
            .args(self.socket.args())
            .args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = Spawner.spawn(&mut cmd).map_err(|e| e.to_string())?;
        if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
            stdin
                .write_all(text.as_bytes())
                .map_err(|e| e.to_string())?;
        }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout)
                .trim_end_matches('\n')
                .to_string())
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr);
            Err(stderr.lines().next().unwrap_or("").trim().to_string())
        }
    }

    /// Respawns `pane` with `start`, a command as tmux prints it (`#{pane_start_command}`,
    /// quoted for its own parser): read back through `source-file`, it is the very command
    /// the pane was started with.
    pub fn respawn_as_started(&self, pane: &str, start: &str) -> Result<(), String> {
        let line = format!("respawn-pane -k -t {pane} {start}\n");
        self.run_with(&["source-file", "-"], Some(&line)).map(drop)
    }
}

/// Whether a failed command's line says there is no server at all.
pub(crate) fn no_server(line: &str) -> bool {
    line.starts_with("no server running")
        || line.starts_with("error connecting to")
        || line.contains("No such file or directory")
        || line.contains("Connection refused")
}

/// Every pane of `brain`'s spike server; none when no server runs.
pub fn snapshot(server: &Server, brain: &BrainName) -> Result<PanesSnapshot, String> {
    let listed = match server.listed(&["list-panes", "-a", "-F"], SNAPSHOT_FORMAT) {
        Ok(lines) => lines,
        Err(line) if no_server(&line) => Vec::new(),
        Err(_) => {
            return Err(format!(
                "the {brain} brain's terminal server couldn't be read"
            ));
        }
    };
    Ok(PanesSnapshot {
        brain: brain.clone(),
        panes: parse_panes(&listed),
    })
}

fn parse_panes(listed: &[String]) -> Vec<PaneRow> {
    listed
        .iter()
        .filter_map(|l| {
            let mut it = l.splitn(4, '\t');
            let pane = it.next()?.to_string();
            let pid = it.next()?.parse().ok()?;
            Some(PaneRow {
                pane,
                pid,
                panel: it.next().unwrap_or("").to_string(),
                session: it.next().unwrap_or("").to_string(),
            })
        })
        .collect()
}

/// Whether a spike console's screen (`capture-pane -p`) shows its moa in a turn.
pub fn busy_console(screen: &str) -> bool {
    screen.contains(THINKING)
}

/// The variables the spike's launcher left in its server's global environment (it exported
/// them as it started the server, `brain.sh`'s and the brain's account), which every new
/// tab would inherit.
pub const SPIKE_ENV: [&str; 5] = [
    "MOA_ACCOUNT",
    "MOA_BRAIN",
    "MOA_DB",
    "MOA_SCOPE",
    "MOA_TMUX",
];

/// Each variable that `show-environment -g` (`env`) holds and that the spike's launcher
/// put there: one of [`SPIKE_ENV`], or one of `names` (what the brain's `.env` sets, which
/// the launcher sources with `set -a`), with its value. A line `-NAME` (removed) holds
/// nothing.
pub fn spike_env(env: &str, names: &[String]) -> Vec<(String, String)> {
    env.lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(name, _)| SPIKE_ENV.contains(name) || names.iter().any(|n| n == name))
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

/// The brain's `.env` as the switch kept it at step 1 (`<b>.env` in its folder `dir`), else
/// as it is at `live`; `None` when neither can be read.
pub fn brain_env_text(dir: &Path, b: &str, live: &Path) -> Option<String> {
    fs::read_to_string(dir.join(format!("{b}.env")))
        .or_else(|_| fs::read_to_string(live))
        .ok()
}

/// What a brain's `.env` (`text`) puts in the server's environment, as the launcher's
/// `set -a; . <file>` does: its `MOA_` variables. Another name there (a `PATH`, say) may as
/// well be the user's own, so moa neither takes it off nor sets it. `Err` is the line
/// [`read_env_file`] couldn't read.
pub fn env_file_vars(text: &str) -> Result<Vec<(String, String)>, usize> {
    Ok(read_env_file(text)?
        .into_iter()
        .filter(|(name, _)| name.starts_with("MOA_"))
        .collect())
}

/// The record's variables, every `NAME=value` line of it (as [`env_record_text`] writes
/// them).
pub fn read_record(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(name, _)| !name.is_empty())
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

/// Where step 6 keeps brain `b`'s [`spike_env`] before taking it off (`switch/<stamp>/`),
/// for `moa switch back` to put back.
pub fn env_record(dir: &Path, b: &str) -> PathBuf {
    dir.join(format!("{b}.spike-env"))
}

/// The record's lines, `NAME=value` each, as [`read_record`] reads them back.
pub fn env_record_text(vars: &[(String, String)]) -> String {
    vars.iter().map(|(k, v)| format!("{k}={v}\n")).collect()
}

/// What step 6 runs on a spike server before v1's daemon links it (call 15), from what the
/// server shows now (`show-hooks -g`, `list-keys`, `show-environment -g`): each hook entry
/// that wakes the spike's panels, the whole `moa` key table (v1's daemon binds its own as it
/// links), the root and prefix keys whose command names the spike's folder (any of
/// `spike`'s spellings), and the spike's variables in the global environment
/// ([`spike_env`]: [`SPIKE_ENV`] and `names`, what the brain's `.env` sets). Nothing of v1's
/// or the user's own is touched.
pub fn cleanup_cmds(
    spike: &[PathBuf],
    hooks: &str,
    keys: &str,
    env: &str,
    names: &[String],
) -> Vec<Vec<String>> {
    let mut out = spike_hooks(hooks);
    // The spike's panels' counts and wake file (`picture.py`): v1's daemon sets its own.
    out.push(words(&["set", "-gu", "@moa_status"]));
    out.push(words(&["set", "-gu", "@moa_wake"]));
    if keys.lines().any(|l| table_of(l) == Some("moa")) {
        out.push(words(&["unbind-key", "-a", "-T", "moa"]));
    }
    out.extend(spike_keys(keys, spike));
    for (name, _) in spike_env(env, names) {
        out.push(words(&["set-environment", "-gu", &name]));
    }
    out
}

fn words(w: &[&str]) -> Vec<String> {
    w.iter().map(|s| s.to_string()).collect()
}

/// `set-hook -gu <hook>[<i>]` for each entry of `show-hooks -g` that wakes the spike's
/// panels (`@moa_wake`). The spike sets its three at index 0; v1's are at 90.
fn spike_hooks(hooks: &str) -> Vec<Vec<String>> {
    hooks
        .lines()
        .filter(|l| l.contains(WAKE))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|name| name.ends_with(']'))
        .map(|name| words(&["set-hook", "-gu", name]))
        .collect()
}

/// The table a `list-keys` line binds in.
fn table_of(line: &str) -> Option<&str> {
    let mut it = line.split_whitespace();
    while let Some(w) = it.next() {
        if w == "-T" {
            return it.next();
        }
    }
    None
}

/// `unbind-key -T <table> <key>` for each root or prefix binding in `list-keys` whose command
/// names the spike's folder.
pub fn spike_keys(keys: &str, spike: &[PathBuf]) -> Vec<Vec<String>> {
    let names_spike = |l: &str| {
        spike
            .iter()
            .filter_map(|p| p.to_str())
            .filter(|p| !p.is_empty())
            .any(|p| l.contains(p))
    };
    keys.lines()
        .filter(|l| names_spike(l))
        .filter_map(|l| {
            let table = table_of(l)?;
            if table != "root" && table != "prefix" {
                return None;
            }
            // `bind-key [-r] -T <table> <key> <command…>`
            let mut it = l.split_whitespace();
            it.find(|w| *w == "-T")?;
            it.next()?;
            let key = unescape_key(it.next()?);
            Some(vec!["unbind-key".into(), "-T".into(), table.into(), key])
        })
        .collect()
}

/// A key as `list-keys` prints it, for the command line: tmux escapes a few one-character
/// keys (`\;`, `\#`) and quotes others (`'"'`) for its own parser.
fn unescape_key(key: &str) -> String {
    let unquoted = ['\'', '"']
        .iter()
        .find_map(|q| key.strip_prefix(*q).and_then(|k| k.strip_suffix(*q)))
        .filter(|k| !k.is_empty())
        .unwrap_or(key);
    match unquoted.strip_prefix('\\') {
        Some(rest) if rest.chars().count() == 1 => rest.to_string(),
        _ => unquoted.to_string(),
    }
}

/// The spike's panels recorded at step 1, which step 7 ends: every tagged pane but an agent
/// in the cockpit's spot (`agent`). The empty spot (`agent-slot`) is a panel.
pub fn spike_panels(snap: &PanesSnapshot) -> Vec<String> {
    snap.panes
        .iter()
        .filter(|p| !p.panel.is_empty() && p.panel != "agent")
        .map(|p| p.pane.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pane: &str, panel: &str) -> PaneRow {
        PaneRow {
            pane: pane.into(),
            pid: 100,
            panel: panel.into(),
            session: "moa".into(),
        }
    }

    #[test]
    fn panes_parse_and_sort_into_agents_and_panels() {
        let listed = "%0\t11\tconsole\tmoa\n%1\t12\ttree\tmoa\n%2\t13\tagent\tmoa\n\
                      %3\t14\t\tmoa\n%4\t15\tagent-slot\tmoa\nnot a pane\n";
        let snap = PanesSnapshot {
            brain: BrainName::default_brain(),
            panes: parse_panes(&listed.lines().map(String::from).collect::<Vec<_>>()),
        };
        assert_eq!(snap.panes.len(), 5);
        assert_eq!(
            snap.panes[3],
            PaneRow {
                pid: 14,
                ..row("%3", "")
            }
        );
        assert_eq!(spike_panels(&snap), ["%0", "%1", "%4"]);
        let agents: Vec<&str> = snap.agents().map(|p| p.pane.as_str()).collect();
        assert_eq!(agents, ["%2", "%3"]);
        let consoles: Vec<&str> = snap.consoles().map(|p| p.pane.as_str()).collect();
        assert_eq!(consoles, ["%0"]);
        assert!(snap.running());
        let none = PanesSnapshot {
            brain: BrainName::default_brain(),
            panes: parse_panes(&[]),
        };
        assert!(!none.running());
    }

    #[test]
    fn a_thinking_console_is_busy() {
        assert!(busy_console("\n ◐ moa is thinking… Esc cancels\n"));
        assert!(!busy_console("◆ moa\n> \n"));
    }

    /// From a spike server's `show-hooks -g` and `list-keys` (the spike's `tmux.conf`, with
    /// v1's hooks and keys beside them): only the spike's go.
    #[test]
    fn the_cleanup_takes_off_only_the_spikes() {
        let hooks = r##"after-bind-key
client-attached[0] if-shell -F "#{@moa_wake}" { run-shell -b "touch \"#{@moa_wake}\"" }
client-attached[90] run-shell -C "display-message -c '#{@moa_ctl}' 'moa:attached'"
session-window-changed[0] if-shell -F "#{@moa_wake}" { run-shell -b "touch \"#{@moa_wake}\"" }
window-pane-changed[0] if-shell -F "#{@moa_wake}" { run-shell -b "touch \"#{@moa_wake}\"" }
"##;
        let spike = PathBuf::from("/h/private/master-of-agents/spike");
        let keys = r##"bind-key    -T prefix Space             source-file /h/private/master-of-agents/spike/moa-proto/menu.tmux
bind-key    -T prefix C                 run-shell -b "/h/private/master-of-agents/spike/moa-proto/moamenu layout apply"
bind-key    -T prefix m                 select-window -t moa:moa
bind-key    -T prefix \#                run-shell "/h/private/master-of-agents/spike/x"
bind-key    -T root   C-a               switch-client -T moa
bind-key    -T moa    c                 run-shell -b "/h/private/master-of-agents/spike/moa-proto/moamenu goto console"
bind-key -r -T moa    Left              select-pane -L
bind-key    -T copy-mode y              run-shell "/h/private/master-of-agents/spike/y"
"##;
        let cmds = cleanup_cmds(std::slice::from_ref(&spike), hooks, keys, "", &[]);
        let want: Vec<Vec<String>> = [
            &["set-hook", "-gu", "client-attached[0]"][..],
            &["set-hook", "-gu", "session-window-changed[0]"],
            &["set-hook", "-gu", "window-pane-changed[0]"],
            &["set", "-gu", "@moa_status"],
            &["set", "-gu", "@moa_wake"],
            &["unbind-key", "-a", "-T", "moa"],
            &["unbind-key", "-T", "prefix", "Space"],
            &["unbind-key", "-T", "prefix", "C"],
            &["unbind-key", "-T", "prefix", "#"],
        ]
        .iter()
        .map(|w| words(w))
        .collect();
        assert_eq!(cmds, want);

        // v1's own (after the daemon bound them): nothing names the spike, nothing goes.
        let v1 = "bind-key -T prefix m select-window -t moa:moa\n\
                  bind-key -T root C-a switch-client -T moa\n";
        assert!(spike_keys(v1, std::slice::from_ref(&spike)).is_empty());
        let v1_hooks = "client-attached[90] run-shell -C \"x\"\n";
        let options = [
            words(&["set", "-gu", "@moa_status"]),
            words(&["set", "-gu", "@moa_wake"]),
        ];
        assert_eq!(cleanup_cmds(&[spike], v1_hooks, "", "", &[]), options);
        // Another spelling of the spike's folder (`/tmp` and `/private/tmp` on macOS).
        let other = PathBuf::from("/private/h/private/master-of-agents/spike");
        let keys = "bind-key -T prefix C run-shell \"/h/private/master-of-agents/spike/m\"\n";
        assert!(spike_keys(keys, std::slice::from_ref(&other)).is_empty());
        assert_eq!(
            spike_keys(
                keys,
                &[other, PathBuf::from("/h/private/master-of-agents/spike")]
            ),
            vec![words(&["unbind-key", "-T", "prefix", "C"])]
        );
    }

    /// The spike's variables in the server's global environment go, each only when the
    /// server holds it (an empty value is held); the user's own stay.
    #[test]
    fn the_cleanup_takes_off_the_spikes_environment() {
        let unsets = |env: &str| -> Vec<Vec<String>> {
            cleanup_cmds(&[], "", "", env, &[])
                .into_iter()
                .filter(|c| c[0] == "set-environment")
                .collect()
        };
        let env = "HOME=/h\nMOA_ACCOUNT=acct-a\nMOA_BRAIN=\nMOA_DB=/h/spike/master-chat/brain.db\n\
                   MOA_SCOPE=/h/spike/master-chat/private-scope.md\nMOA_TMUX=moa\n\
                   MOA_OPEN_ACCOUNT=acct-a\nPATH=/bin\n";
        let all: Vec<Vec<String>> = SPIKE_ENV
            .iter()
            .map(|n| words(&["set-environment", "-gu", n]))
            .collect();
        assert_eq!(unsets(env), all);
        assert_eq!(
            unsets("-MOA_ACCOUNT\nMOA_TMUX=moa-work\n"),
            [words(&["set-environment", "-gu", "MOA_TMUX"])]
        );
        for none in ["", "HOME=/h\nPATH=/bin\n", "-MOA_DB\nMOA_DBX=1\n"] {
            assert_eq!(unsets(none), Vec::<Vec<String>>::new(), "{none:?}");
        }
        // What the brain's `.env` sets goes too (its `MOA_` names), and only that.
        let file = env_file_vars("MOA_ACCOUNT=acct-a\nMOA_OPEN_ACCOUNT=acct-a\nPATH=/x\n").unwrap();
        let names: Vec<String> = file.into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["MOA_ACCOUNT", "MOA_OPEN_ACCOUNT"]);
        let with_file: Vec<Vec<String>> = cleanup_cmds(&[], "", "", env, &names)
            .into_iter()
            .filter(|c| c[0] == "set-environment")
            .collect();
        let mut want = all.clone();
        want.push(words(&["set-environment", "-gu", "MOA_OPEN_ACCOUNT"]));
        assert_eq!(with_file, want);
        // What step 6 keeps for the way back reads back as it was.
        let kept = spike_env(env, &names);
        assert_eq!(kept[1], ("MOA_BRAIN".to_string(), String::new()));
        assert_eq!(read_record(&env_record_text(&kept)), kept);
    }

    #[test]
    fn keys_are_unescaped_for_the_command_line() {
        assert_eq!(unescape_key("Space"), "Space");
        assert_eq!(unescape_key("\\;"), ";");
        assert_eq!(unescape_key("'\"'"), "\"");
        assert_eq!(unescape_key("\"'\""), "'");
        assert_eq!(unescape_key("\\$"), "$");
    }
}
