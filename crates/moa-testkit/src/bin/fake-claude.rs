//! A stand-in for the `claude` binary: it runs the hooks of the injected plugin the way Claude
//! Code does (exec form, payload on stdin), driven by a script of `FakeStep`s. Its plugins
//! are each `--plugin-dir`'s, then each `CLAUDE_CODE_PLUGIN_DIRS` entry's inside the temp
//! dir; the store's `env` sets that variable over the process's, as Claude Code's settings
//! do. Before them it runs its account's own hooks, the store's `settings.json` ones, as
//! Claude runs a shell-form hook (the spike's `# moa-spike` tracker is one): through
//! `/bin/sh -c`, payload on stdin, killed at its `timeout`. The store's `env` is the
//! session's: every hook and every `Run` gets it. Its conversation id is `--session-id` or
//! `--resume`'s, else the one in `.fake-claude.id` in its folder (the spike's `moactl open`
//! passes none). Like Claude, it has a transcript for a conversation by its first hook: one
//! line, written only inside the temp dir (R34). A script that answers asks
//! ([`FakeStep::Answer`]) reads its pane's input as Claude's prompt box does: raw, with
//! bracketed paste on. A `Run` runs a command from the pane, as Claude's Bash tool runs
//! `moactl`.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use moa_agents::claude::project_slot;
use moa_testkit::FakeStep;
use serde_json::{Map, Value, json};

const FIRST_ID: &str = "00000000-0000-4000-8000-000000000001";

/// The one line of every synthetic transcript (R34).
const TRANSCRIPT_LINE: &str = "{\"type\":\"summary\",\"summary\":\"fake\"}\n";

/// What a terminal sends around a paste once bracketed paste is on, and what turns it on.
const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";
const BRACKETED_PASTE_ON: &[u8] = b"\x1b[?2004h";

struct Fake {
    session_id: String,
    cwd: PathBuf,
    hooks: Value,
    /// The account's own hooks (`<store>/settings.json`), run before the plugin's.
    settings: Value,
    /// The account's `env` (`<store>/settings.json`): Claude sets it for the whole session,
    /// so its hooks and its tools' commands run with it.
    env: Vec<(String, String)>,
    /// Where Claude would keep its conversations: `CLAUDE_CONFIG_DIR`, else `$HOME/.claude`.
    store: PathBuf,
    /// The ids a `SessionStart` has fired for.
    started: HashSet<String>,
    /// What the pane typed that no `Answer` has taken yet.
    typed: Vec<u8>,
}

fn main() {
    let args = parse_args(std::env::args().skip(1));
    let cwd = std::env::current_dir().expect("cwd");
    let session_id = if args.id.is_empty() {
        folder_id(&cwd).unwrap_or_else(|| FIRST_ID.into())
    } else {
        args.id
    };
    let store = store();
    let settings = load_settings(&store);
    let env = settings_env(&settings);
    let mut fake = Fake {
        session_id,
        hooks: load_hooks(&args.plugin_dirs, &env),
        env,
        settings: settings.get("hooks").cloned().unwrap_or_else(|| json!({})),
        cwd,
        store,
        started: HashSet::new(),
        typed: Vec::new(),
    };
    // A resumed conversation has a transcript already; one that lost it gets one.
    if args.resumed {
        fake.write_transcript();
    }
    if let Some(prompt) = args.prompt {
        let mut fields = Map::new();
        fields.insert("prompt".into(), Value::String(prompt));
        fake.fire("UserPromptSubmit", fields);
    }
    let script = load_script();
    if script.iter().any(|s| matches!(s, FakeStep::Answer { .. })) {
        prompt_box();
    }
    for step in script {
        match step {
            FakeStep::Hook { event, fields } => fake.fire(&event, fields),
            FakeStep::Sleep { ms } => std::thread::sleep(Duration::from_millis(ms)),
            FakeStep::Wait { file } => {
                while !fake.cwd.join(&file).exists() {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            FakeStep::Answer { reply } => {
                let prompt = fake.next_paste();
                fake.fire("UserPromptSubmit", one("prompt", &prompt));
                fake.fire("Stop", one("last_assistant_message", &reply));
            }
            FakeStep::Run { argv } => fake.run_command(&argv),
            FakeStep::Clear => {
                fake.fire("SessionEnd", one("reason", "clear"));
                fake.session_id = next_id(&fake.session_id);
                fake.fire("SessionStart", one("source", "clear"));
            }
            FakeStep::Exit => {
                fake.fire("SessionEnd", one("reason", "prompt_input_exit"));
                std::process::exit(0);
            }
            FakeStep::Die => std::process::exit(1),
            FakeStep::Hang => hang(),
        }
    }
    hang()
}

fn hang() -> ! {
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

/// The pane's input as Claude's prompt box takes it: raw (every byte as it comes, nothing
/// echoed), and bracketed paste on, so a paste arrives between [`PASTE_START`] and
/// [`PASTE_END`]. Only when stdin is a terminal.
fn prompt_box() {
    let stdin = std::io::stdin();
    let Ok(mut mode) = rustix::termios::tcgetattr(&stdin) else {
        return;
    };
    mode.make_raw();
    rustix::termios::tcsetattr(&stdin, rustix::termios::OptionalActions::Now, &mode)
        .expect("raw mode");
    let mut out = std::io::stdout();
    out.write_all(BRACKETED_PASTE_ON)
        .expect("bracketed paste on");
    out.flush().expect("flush");
}

/// The text of the first paste in `typed` that an Enter (`\r` or `\n`) follows, its line
/// breaks as `\n`, and how many bytes of `typed` it took, up to that Enter.
fn paste_then_enter(typed: &[u8]) -> Option<(String, usize)> {
    let start = find(typed, PASTE_START)? + PASTE_START.len();
    let end = start + find(&typed[start..], PASTE_END)?;
    let after = end + PASTE_END.len();
    let enter = after
        + typed[after..]
            .iter()
            .position(|b| matches!(b, b'\r' | b'\n'))?;
    let text = String::from_utf8_lossy(&typed[start..end])
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    Some((text, enter + 1))
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn one(key: &str, value: &str) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert(key.into(), Value::String(value.into()));
    m
}

/// What fake-claude reads from its arguments.
struct Args {
    /// The conversation id, from `--session-id` or `--resume`.
    id: String,
    /// The id came from `--resume`.
    resumed: bool,
    prompt: Option<String>,
    /// Each `--plugin-dir`, in order.
    plugin_dirs: Vec<PathBuf>,
}

/// The conversation id (`--session-id` or `--resume`), the plugin folders (`--plugin-dir X`
/// or `--plugin-dir=X`, repeatable) and the positional prompt; Claude's other flags are
/// accepted and ignored.
fn parse_args(args: impl Iterator<Item = String>) -> Args {
    let (mut id, mut resumed, mut prompt) = (String::new(), false, None);
    let mut plugin_dirs = Vec::new();
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--session-id" | "--resume" => {
                resumed = arg == "--resume";
                id = args.next().unwrap_or_default();
            }
            "--name" => {
                args.next();
            }
            "--plugin-dir" => plugin_dirs.extend(args.next().map(PathBuf::from)),
            "--" => {
                prompt = args.next();
                break;
            }
            _ if arg.starts_with("--") => {
                if let Some(dir) = arg.strip_prefix("--plugin-dir=") {
                    plugin_dirs.push(PathBuf::from(dir));
                }
            }
            _ => prompt = Some(arg),
        }
    }
    Args {
        id,
        resumed,
        prompt,
        plugin_dirs,
    }
}

/// `CLAUDE_CONFIG_DIR`, else `$HOME/.claude`: where Claude keeps its conversations.
fn store() -> PathBuf {
    match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".claude"),
    }
}

/// The id in `<cwd>/.fake-claude.id`, trimmed, when there is one.
fn folder_id(cwd: &Path) -> Option<String> {
    let text = fs::read_to_string(cwd.join(".fake-claude.id")).ok()?;
    Some(text.trim().to_string()).filter(|id| !id.is_empty())
}

/// The id a `/clear` takes after `id`: its last part, read as hex, plus one (so the first
/// `/clear` of `…000000000001` gives `…000000000002`). Derived from the old id, so two
/// agents that both `/clear` never share one. An id that doesn't end in 12 hex digits gets
/// `-2` after it.
fn next_id(id: &str) -> String {
    let (head, tail) = id.rsplit_once('-').unwrap_or(("", id));
    match u64::from_str_radix(tail, 16) {
        Ok(n) if tail.len() == 12 && !head.is_empty() => {
            format!("{head}-{:012x}", (n + 1) & 0xffff_ffff_ffff)
        }
        _ => format!("{id}-2"),
    }
}

/// `<store>/settings.json`, or nothing. Only a store inside the temp dir is read: a run that
/// inherited a developer's real `HOME` never runs their account's hooks.
fn load_settings(store: &Path) -> Value {
    let path = store.join("settings.json");
    if !in_temp(&path) {
        return json!({});
    }
    let text = fs::read_to_string(&path).unwrap_or_default();
    serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({}))
}

/// The settings' `env`: its string values (Claude takes only those).
fn settings_env(settings: &Value) -> Vec<(String, String)> {
    settings
        .get("env")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
        .collect()
}

/// Whether `path` is inside the temp dir or `/tmp`, so fake-claude may write there. A path
/// with `..` in it never is, and neither is a temp dir of `/`. A run that inherited a
/// developer's real `HOME` can't touch their Claude folder.
fn in_temp(path: &Path) -> bool {
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return false;
    }
    [std::env::temp_dir(), PathBuf::from("/tmp")]
        .into_iter()
        .flat_map(|root| {
            let canonical = root.canonicalize().unwrap_or_else(|_| root.clone());
            [root, canonical]
        })
        .filter(|root| root.parent().is_some())
        .any(|root| path.starts_with(root))
}

fn load_script() -> Vec<FakeStep> {
    let path = std::env::var_os("FAKE_CLAUDE_SCRIPT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(".fake-claude.jsonl"));
    let Ok(text) = fs::read_to_string(&path) else {
        return vec![FakeStep::Hook {
            event: "SessionStart".into(),
            fields: Map::new(),
        }];
    };
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("bad script line {l:?}: {e}")))
        .collect()
}

/// The hooks of every plugin the session loads, each event's in plugin order: each
/// `--plugin-dir` (`flags`), then each `CLAUDE_CODE_PLUGIN_DIRS` entry. The store's `env`
/// (`settings_env`) sets that variable over the process's, as Claude Code does; its entries
/// count only inside the temp dir, so a developer's own plugins never run in a test.
fn load_hooks(flags: &[PathBuf], settings_env: &[(String, String)]) -> Value {
    let var = settings_env
        .iter()
        .find(|(k, _)| k == "CLAUDE_CODE_PLUGIN_DIRS")
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var("CLAUDE_CODE_PLUGIN_DIRS").ok())
        .unwrap_or_default();
    let listed = var
        .split(':')
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .filter(|d| in_temp(d));
    let mut all = Map::new();
    for dir in flags.iter().cloned().chain(listed) {
        let text = fs::read_to_string(dir.join("hooks/hooks.json")).unwrap_or_default();
        let hooks = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|mut v| v.get_mut("hooks").map(Value::take));
        let Some(Value::Object(events)) = hooks else {
            continue;
        };
        for (event, entries) in events {
            let Value::Array(entries) = entries else {
                continue;
            };
            let slot = all.entry(event).or_insert_with(|| json!([]));
            if let Value::Array(list) = slot {
                list.extend(entries);
            }
        }
    }
    Value::Object(all)
}

impl Fake {
    /// The next paste the pane sends with an Enter after it ([`paste_then_enter`]); waits
    /// for it, and keeps what comes after it for the next. A pane that closes its input
    /// leaves fake-claude sitting there.
    fn next_paste(&mut self) -> String {
        let mut stdin = std::io::stdin().lock();
        let mut buf = [0u8; 4096];
        loop {
            if let Some((text, used)) = paste_then_enter(&self.typed) {
                self.typed.drain(..used);
                return text;
            }
            match stdin.read(&mut buf) {
                Ok(0) => hang(),
                Ok(n) => self.typed.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => panic!("reading the pane: {e}"),
            }
        }
    }

    /// [`FakeStep::Run`]: `argv` in the agent's folder, with its environment and no input,
    /// as Claude's Bash tool runs a command. A line of `.fake-claude.run` says what it printed
    /// and how it exited, written whole before the pane shows any of it, so a test that saw
    /// the pane can read the line. Then the pane shows what it printed and `exit <code>`
    /// (line breaks as `\r\n`, so a raw prompt box shows them too).
    fn run_command(&self, argv: &[String]) {
        let (exe, args) = argv.split_first().expect("run needs a command");
        let out = Command::new(exe)
            .args(args)
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .current_dir(&self.cwd)
            .stdin(Stdio::null())
            .output()
            .unwrap_or_else(|e| panic!("run {argv:?}: {e}"));
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
        let code = out.status.code();
        let line = json!({"argv": argv, "code": code, "stdout": stdout, "stderr": stderr});
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.cwd.join(".fake-claude.run"))
            .and_then(|mut file| file.write_all(format!("{line}\n").as_bytes()))
            .expect("write the run");
        let shown = format!(
            "{stdout}{stderr}exit {}\n",
            code.map_or_else(|| "-".into(), |c| c.to_string())
        );
        let mut pane = std::io::stdout();
        pane.write_all(shown.replace('\n', "\r\n").as_bytes())
            .expect("show the run");
        pane.flush().expect("flush");
    }

    /// `<store>/projects/<project_slot(cwd)>/<id>.jsonl`, where Claude keeps the current
    /// conversation.
    fn transcript(&self) -> PathBuf {
        self.store
            .join("projects")
            .join(project_slot(&self.cwd))
            .join(format!("{}.jsonl", self.session_id))
    }

    /// Writes the current conversation's synthetic transcript, one line, unless it is there
    /// already or the store isn't inside the temp dir (R34).
    fn write_transcript(&self) {
        let path = self.transcript();
        if !in_temp(&path) {
            return;
        }
        fs::create_dir_all(path.parent().expect("a projects folder")).expect("projects folder");
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => file
                .write_all(TRANSCRIPT_LINE.as_bytes())
                .expect("write transcript"),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => panic!("transcript {path:?}: {e}"),
        }
    }

    fn fire(&mut self, event: &str, fields: Map<String, Value>) {
        // A real Claude has its transcript by its first hook for a conversation.
        if event == "SessionStart" && self.started.insert(self.session_id.clone()) {
            self.write_transcript();
        }
        let mut payload = fields;
        payload.insert("hook_event_name".into(), event.into());
        payload.insert("session_id".into(), self.session_id.clone().into());
        payload.insert("cwd".into(), self.cwd.to_string_lossy().into_owned().into());
        payload.insert(
            "transcript_path".into(),
            self.transcript().to_string_lossy().into_owned().into(),
        );
        let subject = match event {
            "Notification" => payload.get("notification_type"),
            _ => payload.get("tool_name"),
        }
        .and_then(Value::as_str)
        .map(str::to_owned);
        let stdin = Value::Object(payload).to_string();
        // The account's own hooks first, then the plugin's. A hook with no command is skipped,
        // as Claude skips one it can't run.
        for hook in matching(&self.settings, event, subject.as_deref()) {
            let Some(command) = hook["command"].as_str() else {
                continue;
            };
            let mut shell = Command::new("/bin/sh");
            shell.arg("-c").arg(command);
            self.run(event, shell, &stdin, timeout_of(hook));
        }
        for hook in matching(&self.hooks, event, subject.as_deref()) {
            let Some(command) = hook["command"].as_str() else {
                continue;
            };
            let args = hook["args"].as_array().into_iter().flatten();
            let mut exec = Command::new(command);
            exec.args(args.filter_map(Value::as_str));
            self.run(event, exec, &stdin, timeout_of(hook));
        }
    }

    /// Run one hook's `command` with the session's `env`, feed it the payload, and wait, at
    /// most `timeout`: then it is killed, everything it started with it, and what it said
    /// counts for nothing, as Claude does. Only SessionStart's stdout matters; it lands in
    /// `.fake-claude.context`, which a start makes even when it says nothing, so a test can
    /// tell "no note" from "no start yet".
    fn run(&self, event: &str, mut command: Command, stdin: &str, timeout: Option<Duration>) {
        command
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if timeout.is_some() {
            // Its own group, so a kill at the timeout ends what it started too.
            std::os::unix::process::CommandExt::process_group(&mut command, 0);
        }
        let mut child = command
            .spawn()
            .unwrap_or_else(|e| panic!("hook {command:?}: {e}"));
        let mut pipe = child.stdin.take().expect("stdin");
        let mut stdout = child.stdout.take().expect("stdout");
        let (said_tx, said_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut said = Vec::new();
            let _ = stdout.read_to_end(&mut said);
            let _ = said_tx.send(said);
        });
        let start = std::time::Instant::now();
        let _ = pipe.write_all(stdin.as_bytes());
        drop(pipe);
        let ended = match timeout {
            None => {
                child.wait().expect("hook");
                true
            }
            Some(limit) => loop {
                if child.try_wait().expect("hook").is_some() {
                    break true;
                }
                if start.elapsed() >= limit {
                    let group = i32::try_from(child.id())
                        .ok()
                        .and_then(rustix::process::Pid::from_raw)
                        .expect("a hook's pid");
                    let _ =
                        rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
                    let _ = child.wait();
                    break false;
                }
                std::thread::sleep(Duration::from_millis(10));
            },
        };
        // Once killed, what the hook said is dropped unread: its pipe may stay open in a
        // process that left its group. A hook that ended but left something running with its
        // stdout open is read only until its timeout.
        let said = match (ended, timeout) {
            (false, _) => Vec::new(),
            (true, None) => said_rx.recv().expect("hook output"),
            (true, Some(limit)) => said_rx
                .recv_timeout(limit.saturating_sub(start.elapsed()))
                .unwrap_or_default(),
        };
        if event == "SessionStart" {
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.cwd.join(".fake-claude.context"))
                .expect("context file");
            file.write_all(&said).expect("write context");
        }
    }
}

/// A hook's `timeout`, in seconds as Claude reads it.
fn timeout_of(hook: &Value) -> Option<Duration> {
    hook.get("timeout")
        .and_then(Value::as_f64)
        .filter(|s| *s > 0.0)
        .map(Duration::from_secs_f64)
}

/// The hooks of `hooks` (a `hooks` object, Claude's shape) that `event` runs: each entry
/// whose matcher, if it has one (and it isn't empty or `*`), names `subject` (the tool, or the
/// notification's type).
fn matching<'a>(hooks: &'a Value, event: &str, subject: Option<&str>) -> Vec<&'a Value> {
    let entries = hooks.get(event).and_then(Value::as_array);
    entries
        .into_iter()
        .flatten()
        .filter(|entry| match entry.get("matcher").and_then(Value::as_str) {
            // Claude reads an empty matcher, or `*`, as every subject.
            Some("" | "*") => true,
            Some(matcher) => subject.is_some_and(|s| matcher.split('|').any(|name| name == s)),
            None => true,
        })
        .flat_map(|entry| entry["hooks"].as_array().into_iter().flatten())
        .collect()
}
