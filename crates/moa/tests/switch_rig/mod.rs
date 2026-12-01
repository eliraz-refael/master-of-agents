//! The spike-like rig `moa switch` and `moa switch back` are tested on.
//!
//! Each test copies the repo's spike into a TempBrain root (`HOME` and `MOA_ROOT`), at
//! `<root>/private/master-of-agents/spike`, and never runs its code in place. The spike's
//! brains are Typical fixtures: the default brain in the spike's own folder and `work` under
//! `~/.local/share/moa`. Their terminal servers are sandbox servers made to look like the
//! spike's: started by their real names (`-L moa`, `-L moa-work`) in the sandbox's own folder
//! with the copied spike's `tmux.conf`, their panels tagged `@moa_panel`, and their agents
//! fake (`sleep`).
#![allow(dead_code)]

pub mod pause;
#[allow(unused_imports)]
pub use pause::{release, with_end};

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{FileTypeExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use moa_testkit::brain::TYPICAL_TZ;
use moa_testkit::{Scenario, SpikeFixture, TempBrain, wait_for};
use rusqlite::Connection;
use serde_json::json;
use sha2::{Digest, Sha256};

pub const MOA: &str = env!("CARGO_BIN_EXE_moa");
pub const LIMIT: Duration = Duration::from_secs(10);

/// The fake spike console: what it shows, then it sits there.
pub const CONSOLE: &str = "sh -c 'printf \"moa console\\n\"; exec sleep 2147483647'";
pub const THINKING: &str = "sh -c 'printf \"\\342\\227\\220 moa is thinking\\342\\200\\246 Esc cancels\\n\"; exec sleep 2147483647'";
/// What the spike's launcher leaves in its server's global environment: `brain.sh`'s, and
/// what its settings file sets (the rig's name an account and, for the default brain, an
/// open account).
pub const SPIKE_ENV: [&str; 6] = [
    "MOA_ACCOUNT",
    "MOA_BRAIN",
    "MOA_DB",
    "MOA_OPEN_ACCOUNT",
    "MOA_SCOPE",
    "MOA_TMUX",
];
/// A spike panel that isn't the console, and a fake agent.
pub const TREE: &str = "sh -c 'printf \"sessions\\n\"; exec sleep 2147483647'";
pub const AGENT: &str = "sh -c 'printf \"agent\\n\"; exec sleep 2147483647'";

pub struct Rig {
    pub tb: TempBrain,
    pub spike: PathBuf,
}

impl Drop for Rig {
    /// No switch reached for the service managers or the real `claude`.
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let log = self.escape_log();
            assert!(
                !log.exists(),
                "escaped: {}",
                fs::read_to_string(&log).unwrap_or_default()
            );
        }
    }
}

/// The repo's spike, which is only ever read.
pub fn repo_spike() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spike")
}

/// The tools the spike runs. A missing one fails the test, as a missing tmux does.
pub fn need(tool: &str) -> PathBuf {
    moa_platform::which(tool, std::env::var_os("PATH").as_deref()).unwrap_or_else(|| {
        panic!("{tool} not found on PATH (the spike needs it; or run inside `nix develop`)")
    })
}

/// The bash on `PATH`, checked once to be bash 4 or later. macOS's own `/bin/bash` 3.2
/// can't parse `track.sh`; a real Mac runs the hook (`bash track.sh`) with the bash on
/// `PATH`, and so do the tests.
pub fn bash() -> &'static Path {
    static BASH: OnceLock<PathBuf> = OnceLock::new();
    BASH.get_or_init(|| {
        let bash = need("bash");
        let out = Command::new(&bash)
            .args(["-c", "echo ${BASH_VERSINFO[0]}"])
            .output()
            .expect("run bash");
        let major: u32 = String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .unwrap_or(0);
        assert!(
            major >= 4,
            "{} isn't bash 4 or later ({:?}, stderr {:?}); the spike needs one first on PATH \
             (brew install bash)",
            bash.display(),
            String::from_utf8_lossy(&out.stdout).trim(),
            String::from_utf8_lossy(&out.stderr).trim(),
        );
        bash
    })
}

/// Copies the spike to `to`, without a brain DB, error logs or Python caches. Where there is
/// no `/bin/bash` (the Linux Nix build sandbox), the copy's `#!/bin/bash` names the bash on
/// `PATH` instead.
pub fn copy_spike(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("brain.db") || name.ends_with(".err") || name == "__pycache__" {
            continue;
        }
        let (src, dst) = (entry.path(), to.join(&name));
        if entry.file_type().unwrap().is_dir() {
            copy_spike(&src, &dst);
        } else {
            let mut bytes = fs::read(&src).unwrap();
            if bytes.starts_with(b"#!/bin/bash\n") && !Path::new("/bin/bash").exists() {
                let line = format!("#!{}\n", bash().display());
                bytes.splice(..b"#!/bin/bash\n".len(), line.into_bytes());
            }
            fs::write(&dst, bytes).unwrap();
            let mode = fs::metadata(&src).unwrap().permissions().mode() | 0o600;
            fs::set_permissions(&dst, fs::Permissions::from_mode(mode)).unwrap();
        }
    }
}

/// The spike's brains and config, no servers yet. Every ask is answered, so step 2 passes.
pub fn rig() -> Rig {
    let r = rig_with_asks();
    for db in r.dbs() {
        settle_asks(&db);
    }
    r
}

/// [`rig`], with the Typical fixtures' asks as they are: two waiting in each brain.
pub fn rig_with_asks() -> Rig {
    let tb = TempBrain::new(None);
    let root = tb.root().to_path_buf();
    let spike = root.join("private/master-of-agents/spike");
    copy_spike(&repo_spike(), &spike);
    SpikeFixture::write(
        &spike.join("master-chat/brain.db"),
        Scenario::Typical,
        &root,
    )
    .unwrap();
    let work = root.join(".local/share/moa/work/brain.db");
    fs::create_dir_all(work.parent().unwrap()).unwrap();
    SpikeFixture::write(&work, Scenario::Typical, &root).unwrap();
    let rig = Rig { tb, spike };
    rig.guard();
    rig.env_file("default", "MOA_ACCOUNT=acct-b\nMOA_OPEN_ACCOUNT=acct-b\n");
    rig.env_file("work", "MOA_ACCOUNT=acct-a\n");
    fs::create_dir_all(root.join(".codex")).unwrap();
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    symlink(MOA, bin.join("moa")).unwrap();
    symlink(MOA, bin.join("moactl")).unwrap();
    let codex = bin.join("codex");
    fs::write(&codex, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).unwrap();
    rig
}

/// Marks every ask in flight in a spike DB answered.
pub fn settle_asks(db: &Path) {
    let c = Connection::open(db).unwrap();
    c.execute(
        "UPDATE asks SET status = 'answered' WHERE status IN ('pending', 'sent', 'received')",
        [],
    )
    .unwrap();
}

pub fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

pub fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// One pane of a spike server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pane {
    pub id: String,
    pub pid: String,
    pub panel: String,
    pub start: String,
}

impl Rig {
    pub fn root(&self) -> &Path {
        self.tb.root()
    }

    pub fn env_file(&self, b: &str, text: &str) {
        let p = self.root().join(format!(".config/moa/{b}.env"));
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    pub fn dbs(&self) -> [PathBuf; 2] {
        [
            self.spike.join("master-chat/brain.db"),
            self.root().join(".local/share/moa/work/brain.db"),
        ]
    }

    /// `tmux -L <brain's server name>` in the sandbox's folder, as the spike reaches its own.
    pub fn spike_tmux(&self, b: &str, args: &[&str]) -> String {
        self.tb
            .tmux_by_name(b, args)
            .unwrap_or_else(|e| panic!("tmux {args:?} on the {b} brain's server: {e}"))
    }

    /// Starts brain `b`'s spike server: the copied spike's `tmux.conf`, a `moa` session whose
    /// cockpit holds the console (`console` the command it runs) and a tree panel, and a fake
    /// agent in a window of its own. The default brain's cockpit also holds an agent in its
    /// spot, tagged as the spike tags it.
    pub fn spike_server(&self, b: &str, console: &str) {
        moa_platform::ensure_private_dir(&self.tb.paths().run_dir()).unwrap();
        let conf = self.spike.join("moa-proto/tmux.conf");
        let conf = conf.to_str().unwrap();
        self.spike_tmux(
            b,
            &[
                "-f",
                conf,
                "new-session",
                "-d",
                "-s",
                "moa",
                "-n",
                "moa",
                "-x",
                "160",
                "-y",
                "48",
                console,
            ],
        );
        let pane = |args: &[&str]| self.spike_tmux(b, args);
        // What the spike's launcher leaves in its server's environment (`brain.sh`), for the
        // panels the spike's own `layout apply` starts; and the guarded `PATH` and a fake
        // ACP adapter, so a spike console never reaches the real one.
        let (name, tmux, db, scope) = if b == "default" {
            (
                String::new(),
                "moa".to_string(),
                self.dbs()[0].clone(),
                self.spike.join("master-chat/private-scope.md"),
            )
        } else {
            (
                b.to_string(),
                format!("moa-{b}"),
                self.root().join(format!(".local/share/moa/{b}/brain.db")),
                self.root().join(format!(".config/moa/{b}.md")),
            )
        };
        let acp = self.fake_acp();
        for (k, v) in [
            ("PATH", self.path_env()),
            ("MOA_ACP", acp.display().to_string()),
            ("MOA_BRAIN", name),
            ("MOA_TMUX", tmux),
            ("MOA_DB", db.display().to_string()),
            ("MOA_SCOPE", scope.display().to_string()),
        ] {
            pane(&["set-environment", "-g", k, &v]);
        }
        pane(&["set", "-p", "-t", "moa:moa.0", "@moa_panel", "console"]);
        let tree = pane(&[
            "split-window",
            "-d",
            "-h",
            "-t",
            "moa:moa.0",
            "-P",
            "-F",
            "#{pane_id}",
            TREE,
        ]);
        pane(&["set", "-p", "-t", &tree, "@moa_panel", "tree"]);
        if b == "default" {
            let spot = pane(&[
                "split-window",
                "-d",
                "-v",
                "-t",
                &tree,
                "-P",
                "-F",
                "#{pane_id}",
                AGENT,
            ]);
            pane(&["set", "-p", "-t", &spot, "@moa_panel", "agent"]);
        }
        pane(&["new-window", "-d", "-t", "moa:", "-n", "lamp", AGENT]);
        // What the spike's panels set as they run (`picture.py`).
        pane(&["set", "-g", "@moa_status", "1 working"]);
        pane(&["set", "-g", "@moa_wake", "/tmp/nowhere/wake"]);
        // A key of an older spike's that v1 has no binding for.
        pane(&["bind-key", "-T", "moa", "F12", "display-message", "spike"]);
        // The spike's own hooks and keys are there, from its tmux.conf.
        assert!(pane(&["show-hooks", "-g"]).contains("@moa_wake"));
        assert!(pane(&["list-keys"]).contains("moa-proto"));
    }

    /// The spike launcher's environment ([`SPIKE_ENV`]) that brain `b`'s server holds, as
    /// `NAME=value` lines in `show-environment -g`'s order.
    pub fn spike_env(&self, b: &str) -> Vec<String> {
        self.spike_tmux(b, &["show-environment", "-g"])
            .lines()
            .filter(|l| {
                SPIKE_ENV
                    .iter()
                    .any(|name| l.starts_with(&format!("{name}=")))
            })
            .map(str::to_string)
            .collect()
    }

    /// Each spike server's environment as the launcher leaves it, on top of `brain.sh`'s,
    /// which [`Rig::spike_server`] sets: what the brain's `.env` sets (`set -a`).
    pub fn as_launched(&self) {
        for b in ["default", "work"] {
            let text = fs::read_to_string(self.root().join(format!(".config/moa/{b}.env")))
                .unwrap_or_default();
            for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
                self.spike_tmux(b, &["set-environment", "-g", k, v]);
            }
        }
    }

    pub fn spike_servers(&self) {
        self.spike_server("default", CONSOLE);
        self.spike_server("work", CONSOLE);
    }

    pub fn panes(&self, b: &str) -> Vec<Pane> {
        let f = "#{pane_id}\t#{pane_pid}\t#{@moa_panel}\t#{pane_start_command}";
        self.spike_tmux(b, &["list-panes", "-a", "-F", f])
            .lines()
            .map(|l| {
                let mut it = l.splitn(4, '\t').map(str::to_string);
                Pane {
                    id: it.next().unwrap(),
                    pid: it.next().unwrap(),
                    panel: it.next().unwrap(),
                    start: it.next().unwrap_or_default(),
                }
            })
            .collect()
    }

    pub fn console(&self, b: &str) -> Pane {
        self.panes(b)
            .into_iter()
            .find(|p| p.panel == "console")
            .unwrap_or_else(|| panic!("no console on the {b} brain's server"))
    }

    /// `moa switch --yes` with the spike and the stable `moa` given, and `more`. `PATH` leads
    /// with the guard folder ([`Rig::guard`]), then the root's `bin`, then the runner's.
    pub fn command(&self, more: &[&OsStr]) -> Command {
        self.command_from(Path::new(MOA), more)
    }

    /// [`Rig::command`], run from `exe`.
    pub fn command_from(&self, exe: &Path, more: &[&OsStr]) -> Command {
        let mut cmd = Command::new(exe);
        cmd.env_clear()
            .envs(self.tb.env())
            .env("PATH", self.path_env())
            .args(["switch", "--yes", "--tz", TYPICAL_TZ])
            .arg("--spike")
            .arg(&self.spike);
        if !more.contains(&OsStr::new("--exe")) {
            cmd.arg("--exe").arg(self.root().join("bin/moa"));
        }
        cmd.args(more)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    /// The `PATH` every run gets: the guard folder ([`Rig::guard`]), then the root's `bin`,
    /// then the runner's.
    pub fn path_env(&self) -> String {
        format!(
            "{}:{}:{}",
            self.guard().display(),
            self.root().join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        )
    }

    /// `moa switch back`, with the switch's environment.
    pub fn back_command(&self) -> Command {
        let mut cmd = Command::new(MOA);
        cmd.env_clear()
            .envs(self.tb.env())
            .env("PATH", self.path_env())
            .args(["switch", "back"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    /// `moa switch back` run to its end: it stops moa's daemons and runs the spike's own
    /// `layout apply`, a loaded runner's time.
    pub fn back(&self) -> Output {
        ended_within(Owned::spawn(&mut self.back_command()), LOADED)
    }

    /// The fake ACP adapter a spike console the spike's own `layout apply` starts runs
    /// (`MOA_ACP`): it sits there.
    pub fn fake_acp(&self) -> PathBuf {
        let acp = self.root().join("fake/acp");
        if !acp.exists() {
            fs::create_dir_all(acp.parent().unwrap()).unwrap();
            fs::write(&acp, "#!/bin/sh\nexec sleep 2147483647\n").unwrap();
            fs::set_permissions(&acp, fs::Permissions::from_mode(0o755)).unwrap();
        }
        acp
    }

    /// The guard folder: `launchctl`, `systemctl` and `claude` stubs that only write their
    /// call to `<root>/escape.log` and fail, so a switch that reached for one is seen.
    pub fn guard(&self) -> PathBuf {
        let guard = self.root().join("guard");
        if !guard.exists() {
            let names = ["launchctl", "systemctl", "claude", "claude-agent-acp"];
            escape_stubs(&guard, &self.escape_log(), &names);
        }
        guard
    }

    pub fn escape_log(&self) -> PathBuf {
        self.root().join("escape.log")
    }

    /// The switch's progress file and the stamp `switch/current` names.
    pub fn progress(&self) -> serde_json::Value {
        let switch = self.tb.paths().data_dir().join("switch");
        let stamp = fs::read_to_string(switch.join("current")).unwrap();
        let text = fs::read_to_string(switch.join(stamp.trim()).join("progress")).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    /// `moa switch` run to its end: it starts moa's daemons, a loaded runner's time.
    pub fn switch(&self, more: &[&OsStr]) -> Output {
        ended_within(Owned::spawn(&mut self.command(more)), LOADED)
    }

    pub fn flag(&self) -> PathBuf {
        self.tb.paths().live_flag()
    }

    pub fn moa_toml(&self) -> PathBuf {
        self.tb.paths().config_file()
    }

    /// The v1 DBs under the root.
    pub fn v1_dbs(&self) -> Vec<PathBuf> {
        let data = self.tb.paths().data_dir();
        fs::read_dir(&data)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path().join("moa.db"))
            .filter(|p| p.exists())
            .collect()
    }

    /// `moa sql` on brain `b`: the rows after the header.
    pub fn sql(&self, b: &str, query: &str) -> Vec<String> {
        let o = Command::new(MOA)
            .env_clear()
            .envs(self.tb.env())
            .args(["sql", "--brain", b, query])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}{}", out(&o), err(&o));
        out(&o).lines().skip(1).map(str::to_string).collect()
    }

    /// Every file, folder and link under the root: its kind and, for a file, a hash of its
    /// bytes and its mode. Sockets are left out.
    pub fn tree(&self) -> BTreeMap<PathBuf, String> {
        fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<PathBuf, String>) {
            for e in fs::read_dir(dir).unwrap() {
                let e = e.unwrap();
                let p = e.path();
                let rel = p.strip_prefix(root).unwrap().to_path_buf();
                let meta = fs::symlink_metadata(&p).unwrap();
                let what = if meta.file_type().is_socket() {
                    continue;
                } else if meta.file_type().is_symlink() {
                    format!("link {}", fs::read_link(&p).unwrap().display())
                } else if meta.is_dir() {
                    walk(&p, root, out);
                    format!("dir {:o}", meta.permissions().mode())
                } else {
                    format!(
                        "file {:o} {:x}",
                        meta.permissions().mode(),
                        Sha256::digest(fs::read(&p).unwrap())
                    )
                };
                out.insert(rel, what);
            }
        }
        let mut out = BTreeMap::new();
        walk(self.root(), self.root(), &mut out);
        out
    }
}

/// Writes a stub for each of `names` into `dir`: it only appends its call (`<name> <args>`)
/// to `log` and exits 1, so a run that reached for one is seen.
pub fn escape_stubs(dir: &Path, log: &Path, names: &[&str]) {
    fs::create_dir_all(dir).unwrap();
    for name in names {
        let stub = dir.join(name);
        fs::write(
            &stub,
            format!(
                "#!/bin/sh\necho \"{name} $*\" >> '{}'\nexit 1\n",
                log.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// A child the rig spawned, killed and waited for when it is dropped still running: a test
/// that panics or times out (a switch paused in its import, a `moactl` waiting out a start)
/// leaves no process behind. The daemons a switch starts are the `TempBrain`'s to stop.
pub struct Owned(Option<Child>);

impl Owned {
    pub fn spawn(cmd: &mut Command) -> Owned {
        Owned(Some(cmd.spawn().unwrap()))
    }

    /// The child, no longer owned: the caller waits for it.
    fn into_child(mut self) -> Child {
        self.0.take().unwrap()
    }
}

impl From<Child> for Owned {
    fn from(child: Child) -> Owned {
        Owned(Some(child))
    }
}

impl std::ops::Deref for Owned {
    type Target = Child;
    fn deref(&self) -> &Child {
        self.0.as_ref().unwrap()
    }
}

impl std::ops::DerefMut for Owned {
    fn deref_mut(&mut self) -> &mut Child {
        self.0.as_mut().unwrap()
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            if !matches!(child.try_wait(), Ok(Some(_))) {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
    }
}

/// `child` run to its end, or killed when it hasn't ended within the limit.
pub fn ended(child: impl Into<Owned>) -> Output {
    ended_within(child, LIMIT)
}

/// How long a run that starts moa's daemons and waits out their starts may take on a loaded
/// runner: it ends as soon as it is done, so this only lengthens a failure.
pub const LOADED: Duration = Duration::from_secs(60);

/// [`ended`], with its own deadline.
pub fn ended_within(child: impl Into<Owned>, limit: Duration) -> Output {
    let mut child = child.into();
    let done = wait_for(limit, || child.try_wait().unwrap());
    if done.is_none() {
        let _ = child.kill();
        let o = child.into_child().wait_with_output().unwrap();
        panic!("still running after {limit:?}: {}{}", out(&o), err(&o));
    }
    child.into_child().wait_with_output().unwrap()
}

/// How many switches' folders `switch/` holds (beside its `current`).
pub fn stamp_dirs(switch: &Path) -> usize {
    fs::read_dir(switch)
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_dir())
        .count()
}

/// The `step N/9` lines of a run's output, in order.
pub fn step_lines(text: &str) -> Vec<&str> {
    text.lines().filter(|l| l.starts_with("step ")).collect()
}

/// A Stop hook as the spike's `track.sh` forwards it, for conversation `conv`, whose spike
/// DB is `db`.
pub fn forwarded_stop(r: &Rig, db: &Path, conv: &str) {
    let payload = json!({
        "hook_event_name": "Stop",
        "session_id": conv,
        "cwd": r.root().join("private/lantern"),
        "transcript_path": r.root().join("nowhere.jsonl"),
    });
    let mut child = Owned::spawn(
        Command::new(MOA)
            .env_clear()
            .envs(r.tb.env())
            .env("MOA_DB", db)
            .args(["hook", "claude", "--from-spike"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    assert!(ended(child).status.success());
}

/// The milliseconds since the epoch, now.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}
