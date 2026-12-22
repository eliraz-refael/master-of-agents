//! A stand-in for the `codex` binary, as Codex CLI 0.179.0 behaved in the recorded
//! experiment. It takes Codex's flags, among them the hooks given on the command line as
//! `-c hooks.<Event>=<toml>`, records how it was launched, and fires scripted hook events by
//! running each hook command the way Codex does: `/bin/sh -c <command>`, the payload on
//! stdin, the process's environment, killed at its `timeout`. It waits for each hook, `async`
//! or not, before the next step, so a test's order holds. A hook's failure never fails it.
//!
//! `fake-codex resume <id> …` is that conversation, its `SessionStart` saying `resume`; an id
//! listed in `<cwd>/.fake-codex-unknown` prints Codex's error and exits 1, firing nothing. Any
//! other subcommand exits 2.
//!
//! Nothing fires before the first prompt. A prompt (the launch's, or a script's
//! `UserPromptSubmit`) in a conversation that has had no `SessionStart` fires one first. A
//! `UserPromptSubmit` starts a turn when none runs and else steers the running one; `Stop`
//! and `Interrupt` end it; any other event carries the running turn, or a fresh one. The
//! script is `<cwd>/.fake-codex.jsonl` (`FAKE_CODEX_SCRIPT` overrides it); with none, it
//! fires nothing and hangs, as a Codex tab idles before its first prompt. A script that
//! answers asks ([`FakeStep::Answer`]) reads its pane's input as Codex's prompt box does: raw,
//! with bracketed paste on; the pasted prompt starts a turn or steers the running one. A `Run`
//! runs a command from the pane with `CODEX_THREAD_ID` set to the conversation id, as Codex
//! does for the commands its model runs. It writes only inside the temp dir, and never reads
//! or writes `~/.codex`.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use moa_testkit::fake::{
    hang, in_temp, load_script, next_paste, prompt_box, run_command, run_hook, wait_for_file,
};
use moa_testkit::{
    FAKE_CODEX_FIRST_ID, FAKE_CODEX_LAUNCH, FAKE_CODEX_RUN, FAKE_CODEX_UNKNOWN, FakeStep,
};
use serde_json::{Map, Value, json};

/// One hook command of a `-c hooks.<Event>`.
struct HookSpec {
    command: String,
    /// In seconds, as Codex reads it.
    timeout: Option<Duration>,
}

/// What fake-codex reads from its arguments.
struct Args {
    /// `-C`'s folder.
    dir: Option<PathBuf>,
    /// The hooks of each event.
    hooks: HashMap<String, Vec<HookSpec>>,
    prompt: Option<String>,
    /// The id given to `resume`, when the launch is one.
    resume: Option<String>,
}

struct Fake {
    session_id: String,
    cwd: PathBuf,
    hooks: HashMap<String, Vec<HookSpec>>,
    /// The conversation was resumed: its `SessionStart` says so.
    resumed: bool,
    /// A `SessionStart` has fired for this conversation.
    started: bool,
    /// The running turn's number, while one runs.
    turn: Option<u32>,
    /// How many turns have started.
    turns: u32,
    /// What the pane typed that no `Answer` has taken yet.
    typed: Vec<u8>,
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = parse_args(&argv);
    let resumed = args.resume.is_some();
    if let Some(dir) = &args.dir
        && let Err(e) = std::env::set_current_dir(dir)
    {
        die(2, &format!("fake-codex: bad -C: {e}"));
    }
    let cwd = std::env::current_dir().expect("cwd");
    write_launch(&cwd, &argv);
    if let Some(id) = &args.resume
        && is_unknown(&cwd, id)
    {
        die(1, &format!("ERROR: No saved session found with ID {id}."));
    }
    let mut fake = Fake {
        session_id: args
            .resume
            .clone()
            .or_else(|| folder_id(&cwd))
            .unwrap_or_else(|| FAKE_CODEX_FIRST_ID.into()),
        cwd,
        hooks: args.hooks,
        resumed,
        started: false,
        turn: None,
        turns: 0,
        typed: Vec::new(),
    };
    let script = load_script("FAKE_CODEX_SCRIPT", ".fake-codex.jsonl").unwrap_or_default();
    // Codex's prompt box is raw with bracketed paste on from the start, so a paste that
    // comes early is bracketed too.
    if script.iter().any(|s| matches!(s, FakeStep::Answer { .. })) {
        prompt_box();
    }
    if let Some(prompt) = args.prompt {
        fake.fire("UserPromptSubmit", one("prompt", &prompt));
    }
    for step in script {
        match step {
            FakeStep::Hook { event, fields } => fake.fire(&event, fields),
            FakeStep::Sleep { ms } => std::thread::sleep(Duration::from_millis(ms)),
            FakeStep::Wait { file } => wait_for_file(&fake.cwd.join(&file)),
            // moa subscribes no SessionEnd, so a clean exit fires nothing.
            FakeStep::Exit => std::process::exit(0),
            FakeStep::Die => std::process::exit(1),
            FakeStep::Hang => hang(),
            FakeStep::Answer { reply } => {
                let prompt = next_paste(&mut fake.typed);
                fake.fire("UserPromptSubmit", one("prompt", &prompt));
                fake.fire("Stop", one("last_assistant_message", &reply));
            }
            // Codex sets the conversation id for the commands its model runs, not for hooks.
            FakeStep::Run { argv } => {
                let env = [("CODEX_THREAD_ID".to_string(), fake.session_id.clone())];
                run_command(&argv, &fake.cwd, &env, FAKE_CODEX_RUN);
            }
            FakeStep::Clear => panic!("fake-codex doesn't do Clear"),
        }
    }
    hang()
}

fn die(code: i32, message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(code)
}

fn one(key: &str, value: &str) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert(key.into(), Value::String(value.into()));
    m
}

/// Whether a test marked `id` unknown, in `<cwd>/.fake-codex-unknown`, one id a line.
fn is_unknown(cwd: &Path, id: &str) -> bool {
    fs::read_to_string(cwd.join(FAKE_CODEX_UNKNOWN))
        .is_ok_and(|text| text.lines().any(|line| line.trim() == id))
}

/// Codex's flags, after an optional first `resume <id>`: `--no-daemon`, `--no-alt-screen`,
/// `--dangerously-bypass-hook-trust`, `-C <dir>`, `-c <key>=<value>` (repeatable), and the
/// prompt, after `--` or, once a flag has come, alone (a bare first word is a subcommand).
/// Any other flag exits 2; a `-c hooks.<Event>` that isn't Codex's hook shape exits 3.
fn parse_args(argv: &[String]) -> Args {
    let mut args = Args {
        dir: None,
        hooks: HashMap::new(),
        prompt: None,
        resume: None,
    };
    let mut rest = argv.iter().peekable();
    // A subcommand is only the first argument.
    if rest.peek().is_some_and(|a| !a.starts_with('-')) {
        match rest.next().map(String::as_str) {
            Some("resume") => match rest.next() {
                Some(id) => args.resume = Some(id.clone()),
                None => die(2, "fake-codex: resume needs an id"),
            },
            _ => die(2, "fake-codex: unknown subcommand"),
        }
    }
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--no-daemon" | "--no-alt-screen" | "--dangerously-bypass-hook-trust" => {}
            "-C" => match rest.next() {
                Some(dir) => args.dir = Some(PathBuf::from(dir)),
                None => die(2, "fake-codex: -C needs a folder"),
            },
            "-c" => match rest.next() {
                Some(setting) => set(&mut args, setting),
                None => die(2, "fake-codex: -c needs a setting"),
            },
            "--" => {
                args.prompt = rest.next().cloned();
                break;
            }
            _ if arg.starts_with('-') => die(2, "fake-codex: unknown flag"),
            _ => args.prompt = Some(arg.clone()),
        }
    }
    args
}

/// One `-c <key>=<value>`: a `hooks.<Event>` is read; any other key is kept and ignored.
fn set(args: &mut Args, setting: &str) {
    let (key, value) = setting.split_once('=').unwrap_or((setting, ""));
    let Some(event) = key.strip_prefix("hooks.") else {
        return;
    };
    // No `=` leaves `value` empty, which is no hook either.
    match hooks_of(value) {
        Some(hooks) => args.hooks.entry(event.into()).or_default().extend(hooks),
        None => die(3, &format!("fake-codex: bad -c hooks.{event}")),
    }
}

/// The hooks in `[{hooks=[{type="command",command=<string>,…}]}]` (TOML, as `-c` takes
/// it), or `None` when `value` isn't that.
fn hooks_of(value: &str) -> Option<Vec<HookSpec>> {
    let parsed: toml::Table = toml::from_str(&format!("v = {value}")).ok()?;
    let mut hooks = Vec::new();
    for entry in parsed.get("v")?.as_array()? {
        for hook in entry.get("hooks")?.as_array()? {
            if hook.get("type")?.as_str()? != "command" {
                return None;
            }
            let timeout = hook.get("timeout").and_then(|t| {
                t.as_float()
                    .or_else(|| t.as_integer().map(|n| n as f64))
                    .filter(|s| *s > 0.0)
            });
            hooks.push(HookSpec {
                command: hook.get("command")?.as_str()?.to_string(),
                timeout: timeout.map(Duration::from_secs_f64),
            });
        }
    }
    Some(hooks)
}

/// The launch record, `<cwd>/.fake-codex.launch`: one JSON line, written whole and only
/// inside the temp dir.
fn write_launch(cwd: &Path, argv: &[String]) {
    let path = cwd.join(FAKE_CODEX_LAUNCH);
    if !in_temp(&path) {
        return;
    }
    let var = |name| std::env::var(name).ok();
    let line = json!({
        "argv": argv,
        "codex_home": var("CODEX_HOME"),
        "moa_session": var("MOA_SESSION"),
        "moa_brain": var("MOA_BRAIN"),
    });
    // Written beside it and renamed over it, so a reader sees no record or the whole line.
    let partial = path.with_extension("partial");
    fs::write(&partial, format!("{line}\n")).expect("write the launch record");
    fs::rename(partial, path).expect("rename the launch record");
}

/// The id in `<cwd>/.fake-codex.id`, trimmed, when there is one.
fn folder_id(cwd: &Path) -> Option<String> {
    let text = fs::read_to_string(cwd.join(".fake-codex.id")).ok()?;
    Some(text.trim().to_string()).filter(|id| !id.is_empty())
}

/// `CODEX_HOME`, else `$HOME/.codex`: where Codex keeps its conversations.
fn store() -> PathBuf {
    match std::env::var_os("CODEX_HOME").filter(|d| !d.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".codex"),
    }
}

impl Fake {
    /// Fires `event` with a step's own `fields` over the usual payload, once a prompt has
    /// had its `SessionStart`, and runs the event's hooks, if the launch gave it any.
    fn fire(&mut self, event: &str, fields: Map<String, Value>) {
        if event == "UserPromptSubmit" && !self.started {
            let source = if self.resumed { "resume" } else { "startup" };
            self.fire("SessionStart", one("source", source));
        }
        if event == "SessionStart" {
            self.started = true;
        }
        // A step's own `turn_id` is used as given and leaves the turn state alone.
        let turn = if fields.contains_key("turn_id") {
            None
        } else {
            self.turn_for(event)
        };
        let mut payload = Map::new();
        payload.insert("session_id".into(), self.session_id.clone().into());
        if let Some(n) = turn {
            payload.insert("turn_id".into(), turn_id(n).into());
        }
        payload.insert("cwd".into(), self.cwd.to_string_lossy().into_owned().into());
        payload.insert("hook_event_name".into(), event.into());
        payload.insert("model".into(), "gpt-test".into());
        payload.insert("permission_mode".into(), "default".into());
        payload.insert(
            "transcript_path".into(),
            self.transcript().to_string_lossy().into_owned().into(),
        );
        payload.extend(fields);
        let stdin = Value::Object(payload).to_string();
        for hook in self.hooks.get(event).into_iter().flatten() {
            let mut shell = Command::new("/bin/sh");
            shell.arg("-c").arg(&hook.command);
            let said = run_hook(shell, &stdin, &[], hook.timeout);
            if event == "SessionStart" {
                self.add_context(&said);
            }
        }
    }

    /// The turn `event` belongs to, and the turn state it leaves: a prompt starts a turn when
    /// none runs and else steers it; `Stop` and `Interrupt` end it; any other event carries
    /// the running turn, or starts one. `SessionStart` is in no turn.
    fn turn_for(&mut self, event: &str) -> Option<u32> {
        if event == "SessionStart" {
            return None;
        }
        let n = match self.turn {
            Some(n) => n,
            None => {
                self.turns += 1;
                self.turns
            }
        };
        self.turn = (!matches!(event, "Stop" | "Interrupt")).then_some(n);
        Some(n)
    }

    /// Where Codex would keep this conversation's transcript; never written.
    fn transcript(&self) -> PathBuf {
        store().join("sessions/2026/01/01").join(format!(
            "rollout-2026-01-01T09-00-00-{}.jsonl",
            self.session_id
        ))
    }

    /// What `SessionStart`'s hook printed, in `.fake-codex.context`, which a start makes even
    /// when it said nothing.
    fn add_context(&self, said: &[u8]) {
        let path = self.cwd.join(".fake-codex.context");
        if !in_temp(&path) {
            return;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("context file");
        file.write_all(said).expect("write context");
    }
}

/// The id of turn `n`: `01b00000-0000-7000-8000-0000000000a<n>`.
fn turn_id(n: u32) -> String {
    format!("01b00000-0000-7000-8000-0000000000a{n}")
}
