//! The rehearsal rig (L15): the spike's real code, copied into a TempBrain root and run
//! there, with fake agents (fake-claude) and a stub ACP adapter, on a guarded `PATH`.
//!
//! - **The root:** `MOA_ROOT = HOME` = the TempBrain's /tmp root, as its real path (a Mac's
//!   `/tmp` is a link, and an agent reports its folder by its real path, which the spike's
//!   account routing compares with `$HOME/private`).
//! - **The copy:** the repo's spike at `<root>/private/master-of-agents/spike`, without
//!   `brain.db*`, `*.err` or `__pycache__` ([`copy_spike`]); never run in place, since its
//!   default brain DB lives in its own folder.
//! - **The spike's brains:** Typical fixtures, every ask answered: the default brain in the
//!   copy's `master-chat`, `work` under `~/.local/share/moa`. Their `.env` files name the
//!   account stores by path, which the spike launches as `CLAUDE_CONFIG_DIR=<store> claude`.
//! - **The accounts:** `~/.claude-acct-a` and `~/.claude-acct-b`, their `settings.json` holding
//!   the spike's `# moa-spike` hooks as its setup writes them: `acct-a` sends its sessions to
//!   `work` except under `~/private`, `acct-b` tracks only `~/private`.
//! - **`PATH`:** the guard folder ([`SpikeRig::guard`]), then the fake folder (`claude` is
//!   fake-claude), then the runner's. The spike's servers are found by name in
//!   `TMUX_TMPDIR = <root>/.local/state/moa/run`, where the sandboxed v1 finds them too (L9).
//! - **v1:** an install copy at `<root>/install/moa` with a `moactl` link beside it, never on
//!   `PATH`: the flag names it.
//!
//! Built on `switch_rig`'s pieces: the copy, `Owned` children, the escape stubs and the
//! deadlines. A test using it declares `mod switch_rig;` and this file as a module.
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use moa_platform::{Paths, ensure_private_dir};
use moa_testkit::brain::TYPICAL_TZ;
use moa_testkit::{
    FakeStep, Scenario, SpikeFixture, TempBrain, Terminal, fake_claude_named_claude, stub_acp,
    wait_for, write_script,
};
use rusqlite::Connection;
use rusqlite::types::ValueRef;
use serde_json::{Map, Value, json};

use crate::switch_rig::{
    LOADED, MOA, Owned, bash, copy_spike, ended_within, err, escape_stubs, need, out, repo_spike,
    settle_asks, with_end,
};

/// The size of the terminal the spike's launcher runs in: columns, rows.
pub const TERM_SIZE: (u16, u16) = (160, 48);

/// The file a [`gate_step`] waits for in the agent's folder, numbered from 1.
pub const GATE: &str = ".fake-claude.gate";

/// The events the spike's setup installs its hook for, with their matchers: the copied
/// `moa-proto/setup_hooks.py`'s `EVENTS`, which [`SpikeRig::new`] checks against this.
const HOOK_EVENTS: [(&str, Option<&str>); 5] = [
    ("SessionStart", None),
    ("UserPromptSubmit", None),
    ("Stop", None),
    ("SessionEnd", None),
    ("Notification", Some("permission_prompt|elicitation_dialog")),
];

pub struct SpikeRig {
    pub tb: TempBrain,
    /// `HOME` and `MOA_ROOT`: the TempBrain's root, as its real path.
    home: PathBuf,
    /// The copy of the spike.
    pub spike: PathBuf,
    /// The v1 `moa` the switch is given (`--exe`), with `moactl` beside it.
    pub exe: PathBuf,
    /// The repo's `spike/master-chat` as it was when the rig was made.
    repo_before: BTreeSet<PathBuf>,
    /// The agents [`SpikeRig::open_agent`] opened: the brain whose server holds each, and
    /// its pane.
    opened: RefCell<Vec<(String, String)>>,
}

impl Drop for SpikeRig {
    /// Nothing left the root: no escape was noted, and the repo's spike is as it was.
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.assert_contained();
        }
    }
}

/// A step that holds fake-claude's script until [`SpikeRig::gate`] opens gate `n` in its
/// folder: the agent's next turn goes when the test says.
pub fn gate_step(n: usize) -> FakeStep {
    FakeStep::Wait {
        file: format!("{GATE}-{n}"),
    }
}

impl SpikeRig {
    /// The root, the copy, the guarded `PATH`, the spike's brains, `.env` files and account
    /// stores, and the install copy. No server runs yet.
    pub fn new() -> SpikeRig {
        for tool in ["tmux", "python3", "sqlite3", "jq"] {
            need(tool);
        }
        bash();
        let repo_before = master_chat(&repo_spike());
        let tb = TempBrain::new(None);
        let home = fs::canonicalize(tb.root()).unwrap();
        let spike = home.join("private/master-of-agents/spike");
        copy_spike(&repo_spike(), &spike);
        assert_eq!(
            setup_events(&spike),
            HOOK_EVENTS.map(|(e, m)| (e.to_string(), m.map(str::to_string))),
            "the spike's setup_hooks.py installs its hook for other events than the rig's"
        );
        let rig = SpikeRig {
            tb,
            exe: home.join("install/moa"),
            home,
            spike,
            repo_before,
            opened: RefCell::new(Vec::new()),
        };
        for b in [None, Some("work")] {
            let db = rig.spike_db(b);
            fs::create_dir_all(db.parent().unwrap()).unwrap();
            SpikeFixture::write(&db, Scenario::Typical, &rig.home).unwrap();
            settle_asks(&db);
        }
        rig.guard();
        rig.fake();
        let (a, b) = (rig.store("acct-a"), rig.store("acct-b"));
        rig.env_file(
            "default",
            &format!("MOA_ACCOUNT={0}\nMOA_OPEN_ACCOUNT={0}\n", b.display()),
        );
        rig.env_file(
            "work",
            &format!("MOA_ACCOUNT={0}\nMOA_OPEN_ACCOUNT={0}\n", a.display()),
        );
        let private = rig.home.join("private");
        rig.write_store(
            "acct-a",
            "MOA_EXCEPT_UNDER=\"$HOME/private\" MOA_ACCOUNT_BRAIN=work ",
            json!({"MOA_EXCEPT_UNDER": private, "MOA_ACCOUNT_BRAIN": "work"}),
        );
        rig.write_store(
            "acct-b",
            "MOA_ONLY_UNDER=\"$HOME/private\" ",
            json!({"MOA_ONLY_UNDER": private}),
        );
        fs::create_dir_all(rig.home.join(".codex")).unwrap();
        fs::create_dir_all(rig.exe.parent().unwrap()).unwrap();
        fs::copy(MOA, &rig.exe).unwrap();
        moa_testkit::first_run(&rig.exe, &["build-id"]);
        symlink(&rig.exe, rig.exe.with_file_name("moactl")).unwrap();
        ensure_private_dir(&rig.tmux_tmpdir()).unwrap();
        rig
    }

    /// `HOME` and `MOA_ROOT`.
    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn paths(&self) -> Paths {
        Paths::with_root(&self.home)
    }

    /// Where the spike's servers are, by name: the sandbox's folder (L9).
    pub fn tmux_tmpdir(&self) -> PathBuf {
        self.paths().tmux_tmpdir().expect("a sandbox's tmux folder")
    }

    /// Account `name`'s store: `~/.claude-<name>`.
    pub fn store(&self, name: &str) -> PathBuf {
        self.home.join(format!(".claude-{name}"))
    }

    /// Brain `brain`'s spike DB: the default brain's in the copy's own folder, another's
    /// under `~/.local/share/moa`.
    pub fn spike_db(&self, brain: Option<&str>) -> PathBuf {
        match brain {
            None | Some("default") => self.spike.join("master-chat/brain.db"),
            Some(b) => self.home.join(format!(".local/share/moa/{b}/brain.db")),
        }
    }

    pub fn env_file(&self, b: &str, text: &str) {
        let p = self.home.join(format!(".config/moa/{b}.env"));
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    /// Account `name`'s store with the spike's hook for every event its setup installs it
    /// for, its command led by `prefix` (the limits, as the setup writes them there), and
    /// the same limits in `env`.
    fn write_store(&self, name: &str, prefix: &str, env: Value) {
        let dir = self.store(name);
        fs::create_dir_all(&dir).unwrap();
        let track = self.spike.join("master-chat/hooks/track.sh");
        let command = format!("{prefix}bash '{}' # moa-spike", track.display());
        let mut hooks = Map::new();
        for (event, matcher) in HOOK_EVENTS {
            let mut group =
                json!({"hooks": [{"type": "command", "command": command, "timeout": 5}]});
            if let Some(m) = matcher {
                group["matcher"] = json!(m);
            }
            hooks.insert(event.into(), json!([group]));
        }
        let settings = json!({"hooks": hooks, "env": env});
        fs::write(dir.join("settings.json"), settings.to_string()).unwrap();
    }

    /// The guard folder, first on `PATH`:
    /// - **`tmux`:** runs the real tmux only for a server under the root: a `-S` socket
    ///   there, else a `TMUX` socket there when no `-L` is given, else a `TMUX_TMPDIR` there.
    ///   Anything else is noted in `escape.log` and exits 1. A bare `tmux -L moa` without the
    ///   sandbox's `TMUX_TMPDIR` would be the user's live spike server.
    /// - **Escape stubs** ([`escape_stubs`]): `launchctl`, `systemctl`, `claude-agent-acp`,
    ///   and every other `claude…` the runner's `PATH` has (an account's launcher, which
    ///   the spike runs for an account it has no path for): the real ones are never run.
    pub fn guard(&self) -> PathBuf {
        let guard = self.home.join("guard");
        if guard.exists() {
            return guard;
        }
        let mut names: BTreeSet<String> = ["launchctl", "systemctl", "claude-agent-acp"]
            .into_iter()
            .map(String::from)
            .collect();
        let path = std::env::var_os("PATH").unwrap_or_default();
        names.extend(
            std::env::split_paths(&path)
                .filter_map(|d| fs::read_dir(d).ok())
                .flatten()
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n.starts_with("claude") && n != "claude"),
        );
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        escape_stubs(&guard, &self.escape_log(), &names);
        let tmux = guard.join("tmux");
        fs::write(&tmux, self.tmux_guard()).unwrap();
        fs::set_permissions(&tmux, fs::Permissions::from_mode(0o755)).unwrap();
        guard
    }

    /// The guard's `tmux` script ([`SpikeRig::guard`]). It reads tmux's own options (those
    /// before the command) as tmux does, `-S`, `-L` and the other options with a value
    /// (`-c`, `-f`, `-T`), alone or run together (`-uS<path>`).
    fn tmux_guard(&self) -> String {
        let real = need("tmux");
        let roots: Vec<String> = [self.home.clone(), self.tb.root().to_path_buf()]
            .iter()
            .map(|r| format!("'{}'/*", r.display()))
            .collect();
        format!(
            r#"#!/bin/sh
# The rehearsal rig's tmux: the real one only for a server under the rig's root.
under() {{
  case "$1" in
    */../*|*/..) return 1 ;;
    {roots}) return 0 ;;
  esac
  return 1
}}
sock= named= want=
for a in "$@"; do
  if [ -n "$want" ]; then
    [ "$want" = S ] && sock=$a
    [ "$want" = L ] && named=1
    want=
    continue
  fi
  case "$a" in
    --) break ;;
    -?*) ;;
    *) break ;;
  esac
  f=${{a#-}}
  while [ -n "$f" ]; do
    c=${{f%"${{f#?}}"}}
    f=${{f#?}}
    case "$c" in
      S|L|c|f|T)
        if [ -n "$f" ]; then
          [ "$c" = S ] && sock=$f
          [ "$c" = L ] && named=1
        else
          want=$c
        fi
        f= ;;
    esac
  done
done
if [ -n "$sock" ]; then
  under "$sock" && exec '{real}' "$@"
elif [ -z "$named" ] && [ -n "${{TMUX:-}}" ]; then
  under "${{TMUX%%,*}}" && exec '{real}' "$@"
elif [ -n "${{TMUX_TMPDIR:-}}" ]; then
  under "$TMUX_TMPDIR/" && exec '{real}' "$@"
fi
echo "tmux $*" >> '{log}'
echo "the rehearsal rig's tmux refuses a server outside its root" >&2
exit 1
"#,
            roots = roots.join("|"),
            real = real.display(),
            log = self.escape_log().display(),
        )
    }

    /// The fake folder, after the guard on `PATH`: `claude` is fake-claude, `codex` a
    /// launcher that fails, and `tput` (when the runner has none, as Nix's Linux build
    /// sandbox) reads the terminal's size, for the spike's launcher.
    pub fn fake(&self) -> PathBuf {
        let fake = self.home.join("fake/bin");
        if fake.exists() {
            return fake;
        }
        fake_claude_named_claude(&self.home.join("fake"));
        let mut stubs = vec![("codex", "#!/bin/sh\nexit 1\n")];
        if moa_platform::which("tput", std::env::var_os("PATH").as_deref()).is_none() {
            stubs.push((
                "tput",
                "#!/bin/sh\nset -- \"$1\" $(stty size)\n\
                 case $1 in cols) echo \"$3\" ;; lines) echo \"$2\" ;; *) exit 1 ;; esac\n",
            ));
        }
        for (name, text) in stubs {
            let p = fake.join(name);
            fs::write(&p, text).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fake
    }

    pub fn escape_log(&self) -> PathBuf {
        self.home.join("escape.log")
    }

    /// The guard folder, the fake folder, then the runner's `PATH`.
    pub fn path_env(&self) -> String {
        format!(
            "{}:{}:{}",
            self.guard().display(),
            self.fake().display(),
            std::env::var("PATH").unwrap_or_default()
        )
    }

    /// The spike's environment: the TempBrain's, with `HOME`, `MOA_ROOT` and `PATH` as above,
    /// `TMUX_TMPDIR` the sandbox's folder, and `MOA_ACP` the stub adapter.
    pub fn env(&self) -> Vec<(OsString, OsString)> {
        let mut env: Vec<(OsString, OsString)> = self
            .tb
            .env()
            .into_iter()
            .filter(|(k, _)| !["MOA_ROOT", "HOME", "PATH"].iter().any(|n| k == n))
            .collect();
        env.extend([
            ("MOA_ROOT".into(), self.home.clone().into()),
            ("HOME".into(), self.home.clone().into()),
            ("PATH".into(), self.path_env().into()),
            ("TMUX_TMPDIR".into(), self.tmux_tmpdir().into()),
            ("MOA_ACP".into(), stub_acp().into()),
        ]);
        env
    }

    /// `tmux -L <brain's server>` in the sandbox's folder, as the spike reaches its own.
    pub fn spike_tmux(&self, brain: &str, args: &[&str]) -> std::io::Result<String> {
        self.tb.tmux_by_name(brain, args)
    }

    /// The copied launcher (`moa`, or `moa <brain>`) in a terminal: it starts the brain's
    /// server, its cockpit (`moactl layout apply`, whose console runs the stub adapter), and
    /// attaches. Returns once a client is attached and the console is up.
    pub fn start_spike(&self, brain: Option<&str>) -> Terminal {
        let launcher = self.spike.join("moa-proto/moa");
        let args: Vec<OsString> = brain.iter().map(OsString::from).collect();
        let (cols, rows) = TERM_SIZE;
        let term = Terminal::spawn(&launcher, &args, &self.env(), cols, rows).unwrap();
        let b = brain.unwrap_or("default");
        let up = wait_for(LOADED, || {
            let panels = self
                .spike_tmux(b, &["list-panes", "-s", "-t", "moa", "-F", "#{@moa_panel}"])
                .ok()?;
            let clients = self.spike_tmux(b, &["list-clients"]).ok()?;
            (panels.lines().any(|p| p == "console") && !clients.is_empty()).then_some(())
        });
        assert!(
            up.is_some(),
            "the {b} brain's spike never came up: {}",
            term.tail(2000)
        );
        self.console_settled(b);
        term
    }

    /// Waits until brain `brain`'s spike console has its thread and isn't mid-turn: its
    /// screen says it started or resumed today's thread, and not that moa is thinking. The
    /// console writes its thread and starts its opening turn in one go, so a screen that
    /// shows the thread line without the thinking line is past both. A switch's step 2
    /// refuses a console mid-turn, and the console's start writes the spike DB.
    pub fn console_settled(&self, brain: &str) {
        let mut screen = String::new();
        let settled = wait_for(LOADED, || {
            let panes = self
                .spike_tmux(
                    brain,
                    &[
                        "list-panes",
                        "-s",
                        "-t",
                        "moa",
                        "-F",
                        "#{pane_id} #{@moa_panel}",
                    ],
                )
                .ok()?;
            let pane = panes
                .lines()
                .find_map(|l| l.strip_suffix(" console"))?
                .to_string();
            screen = self
                .spike_tmux(brain, &["capture-pane", "-p", "-t", &pane])
                .ok()?;
            let thread =
                screen.contains("new thread ") || screen.contains("resumed today's thread");
            (thread && !screen.contains("moa is thinking")).then_some(())
        });
        assert!(
            settled.is_some(),
            "the {brain} brain's spike console never settled:\n{screen}"
        );
    }

    /// An agent opened by the copied `moactl open <folder> --account <store> --bg`, on
    /// brain `brain`'s server (its spike started): fake-claude in `~/<folder>`, running
    /// `steps` as conversation `id` (`.fake-claude.id`) on account `account`'s store. Returns
    /// its pane.
    pub fn open_agent(
        &self,
        brain: Option<&str>,
        folder: &str,
        account: &str,
        id: &str,
        steps: &[FakeStep],
    ) -> String {
        let dir = self.home.join(folder);
        fs::create_dir_all(&dir).unwrap();
        write_script(&dir, steps);
        fs::write(dir.join(".fake-claude.id"), format!("{id}\n")).unwrap();
        let store = self.store(account);
        let o = self.spike_ctl(
            brain,
            &[
                "open".as_ref(),
                dir.as_os_str(),
                "--account".as_ref(),
                store.as_os_str(),
                "--bg".as_ref(),
            ],
        );
        let text = out(&o);
        assert!(o.status.success(), "moactl open: {text}{}", err(&o));
        let pane = text
            .split(" as pane ")
            .nth(1)
            .and_then(|rest| rest.split(';').next())
            .unwrap_or_else(|| panic!("no pane in {text:?}"))
            .to_string();
        let b = brain.unwrap_or("default").to_string();
        self.opened.borrow_mut().push((b, pane.clone()));
        pane
    }

    /// The copied spike's `moactl` with `args`, in brain `brain` (its settings as the spike's
    /// own `brain.sh` sets them), run to its end.
    pub fn spike_ctl<S: AsRef<std::ffi::OsStr>>(&self, brain: Option<&str>, args: &[S]) -> Output {
        let mut cmd = Command::new(bash());
        cmd.arg("-c")
            .arg(r#". "$1"; moa_brain "$2"; shift 2; exec "$@""#)
            .arg("spike-ctl")
            .arg(self.spike.join("moa-proto/brain.sh"))
            .arg(brain.unwrap_or(""))
            .arg(self.spike.join("moa-proto/moactl"))
            .args(args)
            .env_clear()
            .envs(self.env())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        ended_within(Owned::spawn(&mut cmd), LOADED)
    }

    /// Opens the next gate in `~/<folder>`: an agent waiting at [`gate_step`]`(n)` goes on.
    /// Returns `n`.
    pub fn gate(&self, folder: &str) -> usize {
        let dir = self.home.join(folder);
        let n = (1..)
            .find(|n| !dir.join(format!("{GATE}-{n}")).exists())
            .unwrap();
        fs::write(dir.join(format!("{GATE}-{n}")), "").unwrap();
        n
    }

    /// The agents [`SpikeRig::open_agent`] opened that are still there, as
    /// `<brain>:<pane>` (the brain whose server holds it) → the pane's pid.
    pub fn agent_panes(&self) -> BTreeMap<String, u32> {
        let opened = self.opened.borrow();
        let brains: BTreeSet<&str> = opened.iter().map(|(b, _)| b.as_str()).collect();
        let mut panes = BTreeMap::new();
        for b in brains {
            let Ok(list) =
                self.spike_tmux(b, &["list-panes", "-a", "-F", "#{pane_id} #{pane_pid}"])
            else {
                continue;
            };
            for line in list.lines() {
                let Some((pane, pid)) = line.split_once(' ') else {
                    continue;
                };
                if opened.iter().any(|(ob, op)| ob == b && op == pane) {
                    panes.insert(format!("{b}:{pane}"), pid.parse().unwrap());
                }
            }
        }
        panes
    }

    /// Brain `brain`'s spike DB, every table's rows: read from a copy, so nothing is left
    /// beside the DB. Empty while there is no DB.
    pub fn spike_dump(&self, brain: Option<&str>) -> Dump {
        Dump::of(&self.spike_db(brain), &self.home)
    }

    /// The v1 install copy run with `args`: the spike's environment, but no `TMUX_TMPDIR`
    /// (v1 finds a sandbox's servers itself), and no input.
    pub fn v1(&self, args: &[&str]) -> Command {
        self.v1_named("moa", args)
    }

    /// [`SpikeRig::v1`], run by the name `name` (`moa`, or the `moactl` link beside it).
    fn v1_named(&self, name: &str, args: &[&str]) -> Command {
        let mut cmd = Command::new(self.exe.with_file_name(name));
        cmd.env_clear()
            .envs(self.env())
            .env_remove("TMUX_TMPDIR")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    /// The install copy's `moactl` with `args`, in brain `brain` (`MOA_BRAIN`), run to its end.
    pub fn v1_ctl(&self, brain: &str, args: &[&str]) -> Output {
        let mut cmd = self.v1_named("moactl", args);
        cmd.env("MOA_BRAIN", brain);
        ended_within(Owned::spawn(&mut cmd), LOADED)
    }

    /// `moa switch --yes` with the copy, the install copy and the fixtures' time zone, then
    /// `extra`, run to its end.
    pub fn switch(&self, extra: &[&str]) -> Output {
        let (spike, exe) = (self.spike.to_str().unwrap(), self.exe.to_str().unwrap());
        let mut cmd = self.v1(&[
            "switch", "--yes", "--tz", TYPICAL_TZ, "--spike", spike, "--exe", exe,
        ]);
        cmd.args(extra);
        ended_within(Owned::spawn(&mut cmd), LOADED)
    }

    /// `moa switch back`, run to its end.
    pub fn switch_back(&self) -> Output {
        ended_within(Owned::spawn(&mut self.v1(&["switch", "back"])), LOADED)
    }

    /// Nothing reached outside the root (L15): no escape was noted in `escape.log`, and the
    /// repo's `spike/master-chat` gained no file since the rig was made ([`gained`]).
    pub fn assert_contained(&self) {
        let log = self.escape_log();
        assert!(
            !log.exists(),
            "escaped: {}",
            fs::read_to_string(&log).unwrap_or_default()
        );
        let gained = gained(&self.repo_before, &repo_spike());
        assert!(
            gained.is_empty(),
            "the repo's spike/master-chat gained {gained:?}"
        );
    }
}

/// The `EVENTS` of `<spike>/moa-proto/setup_hooks.py` (read, never run): each event with its
/// matcher.
fn setup_events(spike: &Path) -> Vec<(String, Option<String>)> {
    let read = r#"
import ast, json, sys
tree = ast.parse(open(sys.argv[1]).read())
found = [n.value for n in tree.body if isinstance(n, ast.Assign)
         and any(getattr(t, "id", None) == "EVENTS" for t in n.targets)]
print(json.dumps(list(ast.literal_eval(found[0]).items())))
"#;
    let o = Command::new(need("python3"))
        .arg("-I")
        .arg("-c")
        .arg(read)
        .arg(spike.join("moa-proto/setup_hooks.py"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", err(&o));
    serde_json::from_slice(&o.stdout).unwrap()
}

/// Every entry under `<spike>/master-chat`, by its path there. Not sizes or times: in a
/// checkout whose own spike runs, its files change all the time. SQLite's files beside a DB
/// (`-wal`, `-shm`, `-journal`) and what Python caches come and go there too, and are left
/// out; a DB itself is not.
pub fn master_chat(spike: &Path) -> BTreeSet<PathBuf> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeSet<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let passing = ["-wal", "-shm", "-journal"]
                .iter()
                .any(|end| name.ends_with(end))
                || name == "__pycache__";
            if passing {
                continue;
            }
            if fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir()) {
                walk(&p, root, out);
            }
            out.insert(p.strip_prefix(root).unwrap().to_path_buf());
        }
    }
    let root = spike.join("master-chat");
    let mut out = BTreeSet::new();
    walk(&root, &root, &mut out);
    assert!(!out.is_empty(), "no spike at {}", spike.display());
    out
}

/// What `<spike>/master-chat` has now that `before` ([`master_chat`]) hadn't.
pub fn gained(before: &BTreeSet<PathBuf>, spike: &Path) -> Vec<PathBuf> {
    master_chat(spike).difference(before).cloned().collect()
}

/// A spike DB's tables, each row a map of its columns.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Dump {
    pub tables: BTreeMap<String, Vec<Map<String, Value>>>,
}

impl Dump {
    /// `db` read from a copy of it and its `-wal` and `-shm`, made in a folder under `tmp`
    /// (the rig's root). A copy taken while the spike writes can be torn: it is taken again,
    /// a few times.
    pub fn of(db: &Path, tmp: &Path) -> Dump {
        if !db.exists() {
            return Dump::default();
        }
        let mut last = String::new();
        for _ in 0..5 {
            match Dump::read_copy(db, tmp) {
                Ok(dump) => return dump,
                Err(e) => last = e,
            }
        }
        panic!("can't read {}: {last}", db.display());
    }

    fn read_copy(db: &Path, tmp: &Path) -> Result<Dump, String> {
        let dir = tempfile::Builder::new()
            .prefix("moa-dump")
            .tempdir_in(tmp)
            .map_err(|e| e.to_string())?;
        let copy = dir.path().join("brain.db");
        fs::copy(db, &copy).map_err(|e| e.to_string())?;
        for end in ["-wal", "-shm"] {
            let from = with_end(db, end);
            if from.exists() {
                fs::copy(&from, with_end(&copy, end)).map_err(|e| e.to_string())?;
            }
        }
        let c = Connection::open(&copy).map_err(|e| e.to_string())?;
        let names: Vec<String> = c
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
            .map_err(|e| e.to_string())?;
        let mut tables = BTreeMap::new();
        for name in names {
            let mut s = c
                .prepare(&format!("SELECT * FROM \"{name}\" ORDER BY rowid"))
                .map_err(|e| e.to_string())?;
            let cols: Vec<String> = s.column_names().map(str::to_string).collect();
            let rows = s
                .query_map([], |r| {
                    let mut row = Map::new();
                    for (i, col) in cols.iter().enumerate() {
                        row.insert(col.clone(), json_of(r.get_ref(i)?));
                    }
                    Ok(row)
                })
                .and_then(|rows| rows.collect::<Result<Vec<_>, _>>())
                .map_err(|e| e.to_string())?;
            tables.insert(name, rows);
        }
        Ok(Dump { tables })
    }

    /// `table`'s rows, none when there is no such table.
    pub fn rows(&self, table: &str) -> &[Map<String, Value>] {
        self.tables.get(table).map_or(&[], Vec::as_slice)
    }

    /// The `sessions` row of conversation `id`.
    pub fn session(&self, id: &str) -> Option<&Map<String, Value>> {
        self.rows("sessions")
            .iter()
            .find(|r| r.get("session_id") == Some(&json!(id)))
    }
}

fn json_of(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => json!(i),
        ValueRef::Real(f) => json!(f),
        ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
        ValueRef::Blob(b) => json!(b.iter().map(|x| format!("{x:02x}")).collect::<String>()),
    }
}
