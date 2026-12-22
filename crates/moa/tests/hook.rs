//! `moa hook claude` as the agent runs it: a payload on stdin, a listener standing in for the
//! brain's daemon. Payloads are made up.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use moa_testkit::TempBrain;
use serde_json::{Value, json};

use moa_proto::MAX_LINE;

/// A stand-in daemon: accepts connections at `brain`'s socket and hands each first line to
/// the receiver, answering it with `reply` when there is one. `reply: None` leaves the
/// connection open without an answer.
fn listen(tb: &TempBrain, brain: &str, reply: Option<&'static str>) -> Receiver<String> {
    let socket = tb.paths().socket(brain).expect("a socket path");
    fs::create_dir_all(socket.parent().expect("a run dir")).expect("the run dir");
    let listener = UnixListener::bind(&socket).expect("bind");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                let _ = tx.send(line);
                match reply {
                    Some(text) => {
                        let _ = writeln!(reader.get_mut(), "{text}");
                    }
                    // Hold the connection until the hook gives up.
                    None => {
                        let _ = reader.read_line(&mut String::new());
                    }
                }
            });
        }
    });
    rx
}

fn hook_command(tb: &TempBrain, extra: &[(&str, &str)]) -> Command {
    agent_hook_command(tb, "claude", extra)
}

/// `moa hook <agent_word>`, with the same env as `hook_command`.
fn agent_hook_command(tb: &TempBrain, agent_word: &str, extra: &[(&str, &str)]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_moa"));
    cmd.args(["hook", agent_word])
        .env_clear()
        .envs(tb.env())
        .env("MOA_SESSION", "s-1")
        .env("MOA_BRAIN", "default")
        .envs(extra.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn run_hook(mut cmd: Command, stdin: &[u8]) -> Output {
    let mut child = cmd.spawn().expect("moa hook starts");
    let mut pipe = child.stdin.take().expect("stdin");
    let input = stdin.to_vec();
    // A big input is written from a thread, so a hook that stops reading can't block us.
    let writer = std::thread::spawn(move || {
        let _ = pipe.write_all(&input);
    });
    let out = child.wait_with_output().expect("moa hook ends");
    let _ = writer.join();
    out
}

fn payload(event: &str) -> Value {
    json!({
        "hook_event_name": event,
        "session_id": "conv-1",
        "cwd": "/work/Lantern",
        "transcript_path": "/work/Lantern/t.jsonl",
        "prompt": "hello",
    })
}

fn quiet(out: &Output) {
    assert!(out.status.success(), "{:?}", out.status);
    assert!(out.stderr.is_empty(), "stderr: {:?}", out.stderr);
}

fn now_ns() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    )
    .unwrap()
}

fn recv(rx: &Receiver<String>) -> Value {
    let line = rx.recv_timeout(Duration::from_secs(5)).expect("a line");
    serde_json::from_str(&line).expect("one JSON line")
}

#[test]
fn delivers_one_line_to_the_brains_socket() {
    let tb = TempBrain::new(None);
    let rx = listen(&tb, "default", None);
    let input = payload("UserPromptSubmit");
    let before = now_ns();
    let out = run_hook(hook_command(&tb, &[]), input.to_string().as_bytes());
    let after = now_ns();
    quiet(&out);
    assert!(out.stdout.is_empty());
    let line = recv(&rx);
    assert_eq!(line["jsonrpc"], "2.0");
    assert_eq!(line["method"], "hook");
    assert!(line.get("id").is_none(), "a notification: {line}");
    assert_eq!(line["params"]["payload"], input);
    assert_eq!(line["params"]["env"]["moa_session"], "s-1");
    assert_eq!(line["params"]["agent"], "claude");
    let at = line["params"]["at_ns"].as_i64().unwrap();
    assert!((before..=after).contains(&at), "{before} {at} {after}");
    assert!(rx.try_recv().is_err(), "only one line");
}

#[test]
fn session_start_prints_the_context() {
    let tb = TempBrain::new(None);
    let rx = listen(
        &tb,
        "default",
        Some(r#"{"jsonrpc":"2.0","id":1,"result":{"context":"hi"}}"#),
    );
    let out = run_hook(
        hook_command(&tb, &[]),
        payload("SessionStart").to_string().as_bytes(),
    );
    quiet(&out);
    assert_eq!(recv(&rx)["id"], 1);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "{\"hookSpecificOutput\":{\"hookEventName\":\"SessionStart\",\"additionalContext\":\"hi\"}}\n"
    );
}

#[test]
fn session_start_without_context_prints_nothing() {
    let tb = TempBrain::new(None);
    let _rx = listen(
        &tb,
        "default",
        Some(r#"{"jsonrpc":"2.0","id":1,"result":{"context":null}}"#),
    );
    let out = run_hook(
        hook_command(&tb, &[]),
        payload("SessionStart").to_string().as_bytes(),
    );
    quiet(&out);
    assert!(out.stdout.is_empty());
}

#[test]
fn session_start_gives_up_after_a_second() {
    let tb = TempBrain::new(None);
    let _rx = listen(&tb, "default", None);
    // The first launch of a fresh binary can take most of a second; that isn't what's timed.
    quiet(&run_hook(hook_command(&tb, &[]), b""));
    let start = Instant::now();
    let out = run_hook(
        hook_command(&tb, &[]),
        payload("SessionStart").to_string().as_bytes(),
    );
    let took = start.elapsed();
    quiet(&out);
    assert!(out.stdout.is_empty());
    // It waits a second, then gives up: well under a generous limit, however busy the
    // machine is.
    assert!(took < Duration::from_secs(5), "{took:?}");
}

#[test]
fn with_the_daemon_down_the_line_is_spooled() {
    let tb = TempBrain::new(None);
    let input = payload("Stop");
    let out = run_hook(hook_command(&tb, &[]), input.to_string().as_bytes());
    quiet(&out);
    assert!(out.stdout.is_empty());
    let spool = fs::read_to_string(tb.paths().spool("default")).expect("a spool file");
    let lines: Vec<&str> = spool.lines().collect();
    assert_eq!(lines.len(), 1, "{spool}");
    let hook: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(hook["v"], 1);
    assert_eq!(hook["payload"], input);
    assert_eq!(hook["env"]["moa_brain"], "default");
    assert!(hook.get("method").is_none(), "the bare HookLine: {hook}");
}

/// L8: an agent v1 launched, still running after a switch back (the real home, no flag),
/// sends and spools nothing, and exits 0 without a word. With the flag the same hook spools
/// as usual, so it is the flag that stopped it.
#[test]
fn without_the_flag_the_real_home_hook_does_nothing() {
    let tb = TempBrain::new(None);
    let at_home = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_moa"));
        cmd.args(["hook", "claude"])
            .env_clear()
            .env("HOME", tb.root())
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("MOA_SESSION", "s-1")
            .env("MOA_BRAIN", "default")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    };
    let input = payload("Stop").to_string();
    let out = run_hook(at_home(), input.as_bytes());
    quiet(&out);
    assert!(out.stdout.is_empty());
    assert!(!tb.root().join(".local").exists(), "the hook made state");

    let flag = tb.root().join(".local/state/moa/v1-live");
    fs::create_dir_all(flag.parent().unwrap()).unwrap();
    fs::write(&flag, "/opt/moa\n").unwrap();
    quiet(&run_hook(at_home(), input.as_bytes()));
    let spool = tb.root().join(".local/state/moa/spool/default.jsonl");
    assert_eq!(fs::read_to_string(&spool).unwrap().lines().count(), 1);
}

/// A folder under the root, created, so its canonical form is the same for the config and
/// for the hook.
fn dir(root: &Path, name: &str) -> String {
    let path = root.join(name);
    fs::create_dir_all(&path).unwrap();
    moa_platform::canonical(&path).display().to_string()
}

#[test]
fn without_moa_brain_the_route_picks_the_socket() {
    let tb = TempBrain::new(None);
    let root = tb.root();
    let private = dir(root, "private");
    let private2 = dir(root, "private2");
    let store = dir(root, "acct-a");
    let toml = format!(
        r#"
[brains.work]
folders = ["{private}"]

[accounts.acct-a]
kind = "claude"
store = "{store}"
brain = "default"
except = ["{private}"]
"#
    );
    fs::create_dir_all(tb.paths().config_dir()).unwrap();
    fs::write(tb.paths().config_file(), toml).unwrap();
    let default_rx = listen(&tb, "default", None);
    let work_rx = listen(&tb, "work", None);
    let hook = |cwd: &str| {
        let mut input = payload("UserPromptSubmit");
        input["cwd"] = json!(format!("{cwd}/x"));
        let mut cmd = hook_command(&tb, &[("CLAUDE_CONFIG_DIR", &store)]);
        cmd.env_remove("MOA_BRAIN");
        quiet(&run_hook(cmd, input.to_string().as_bytes()));
    };
    fs::create_dir_all(format!("{private2}/x")).unwrap();
    fs::create_dir_all(format!("{private}/x")).unwrap();
    hook(&private2);
    assert_eq!(
        recv(&default_rx)["params"]["payload"]["cwd"],
        format!("{private2}/x")
    );
    assert!(work_rx.try_recv().is_err());
    hook(&private);
    assert_eq!(
        recv(&work_rx)["params"]["payload"]["cwd"],
        format!("{private}/x")
    );
}

#[test]
fn a_moa_brain_that_is_no_brain_name_sends_nothing() {
    let tb = TempBrain::new(None);
    let out = run_hook(
        hook_command(&tb, &[("MOA_BRAIN", "../Nope")]),
        payload("Stop").to_string().as_bytes(),
    );
    quiet(&out);
    assert!(!tb.paths().spool("default").exists());
}

#[test]
fn garbage_stdin_exits_0() {
    let tb = TempBrain::new(None);
    let rx = listen(&tb, "default", None);
    for input in ["", "not json", "[1,2]"] {
        let out = run_hook(hook_command(&tb, &[]), input.as_bytes());
        quiet(&out);
        assert!(out.stdout.is_empty());
    }
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    assert!(!tb.paths().spool("default").exists());
}

#[test]
fn a_huge_payload_is_cut_to_fit() {
    let tb = TempBrain::new(None);
    let rx = listen(&tb, "default", None);
    let mut input = payload("PostToolUse");
    input["tool_response"] = json!("x".repeat(9 << 20));
    let out = run_hook(hook_command(&tb, &[]), input.to_string().as_bytes());
    quiet(&out);
    let line = rx.recv_timeout(Duration::from_secs(10)).expect("a line");
    assert!(line.len() < MAX_LINE, "{}", line.len());
    let line: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(line["params"]["payload"]["moa_cut"], true);
    assert_eq!(line["params"]["payload"]["hook_event_name"], "PostToolUse");
}

#[test]
fn hook_costs_under_15_ms() {
    let tb = TempBrain::new(None);
    let rx = listen(&tb, "default", None);
    let input = payload("UserPromptSubmit").to_string();
    let mut times = Vec::new();
    for _ in 0..21 {
        let start = Instant::now();
        let out = run_hook(hook_command(&tb, &[]), input.as_bytes());
        times.push(start.elapsed());
        quiet(&out);
        recv(&rx);
    }
    times.sort();
    let median = times[times.len() / 2];
    eprintln!(
        "moa hook median: {median:?} (min {:?}, max {:?})",
        times[0], times[20]
    );
    assert!(median < Duration::from_millis(15), "median {median:?}");
}

/// L3: a spike-launched agent's hook, forwarded by the spike's `track.sh` after the switch.
/// Its spike DB is `MOA_DB`; the brains of moa.toml record theirs as `spike_db`. The spike's
/// own DBs live behind `real`, reached here through the `link` folder.
struct SpikeHome {
    tb: TempBrain,
    /// The default brain's spike DB, spelled through `link`.
    default_db: String,
    /// The work brain's spike DB, spelled through `link`.
    work_db: String,
    /// The store of `acct-a`, whose sessions route to the work brain.
    store: String,
}

fn spike_home() -> SpikeHome {
    let tb = TempBrain::new(None);
    let root = tb.root().to_path_buf();
    let real = root.join("real");
    fs::create_dir_all(real.join("master-chat")).unwrap();
    fs::create_dir_all(real.join("work")).unwrap();
    fs::write(real.join("master-chat/brain.db"), "").unwrap();
    fs::write(real.join("work/brain.db"), "").unwrap();
    std::os::unix::fs::symlink(&real, root.join("link")).unwrap();
    let store = dir(&root, ".claude-acct-a");
    let toml = format!(
        r#"
[brains.default]
spike_db = "{real}/master-chat/brain.db"

[brains.work]
spike_db = "{real}/work/brain.db"

[accounts.acct-a]
kind = "claude"
store = "{store}"
brain = "work"
"#,
        real = real.display()
    );
    fs::create_dir_all(tb.paths().config_dir()).unwrap();
    fs::write(tb.paths().config_file(), toml).unwrap();
    let link = root.join("link");
    SpikeHome {
        default_db: link.join("master-chat/brain.db").display().to_string(),
        work_db: link.join("work/brain.db").display().to_string(),
        store,
        tb,
    }
}

/// `moa hook claude --from-spike` as `track.sh` runs it: no `MOA_SESSION`, the spike's
/// `MOA_DB`, and whatever `MOA_BRAIN` the session was started with.
fn from_spike(tb: &TempBrain, extra: &[(&str, &str)]) -> Command {
    let mut cmd = hook_command(tb, extra);
    cmd.arg("--from-spike").env_remove("MOA_SESSION");
    cmd
}

#[test]
fn from_spike_picks_the_brain_whose_spike_db_matches() {
    let h = spike_home();
    let default_rx = listen(&h.tb, "default", None);
    let work_rx = listen(&h.tb, "work", None);
    let input = payload("Stop");
    let cmd = from_spike(&h.tb, &[("MOA_DB", &h.work_db), ("MOA_BRAIN", "")]);
    quiet(&run_hook(cmd, input.to_string().as_bytes()));
    let line = recv(&work_rx);
    assert_eq!(line["params"]["payload"], input);
    assert_eq!(line["params"]["env"]["moa_brain"], "work");
    assert!(
        line["params"]["env"]
            .get("moa_session")
            .is_none_or(Value::is_null)
    );
    assert!(default_rx.try_recv().is_err());
}

#[test]
fn from_spike_ignores_the_spikes_moa_brain() {
    let h = spike_home();
    let default_rx = listen(&h.tb, "default", None);
    let work_rx = listen(&h.tb, "work", None);
    let input = payload("Stop");
    // Even from an account that routes to work: the spike tracked it in the default brain.
    let cmd = from_spike(
        &h.tb,
        &[
            ("MOA_DB", &h.default_db),
            ("MOA_BRAIN", "work"),
            ("CLAUDE_CONFIG_DIR", &h.store),
        ],
    );
    quiet(&run_hook(cmd, input.to_string().as_bytes()));
    let line = recv(&default_rx);
    assert_eq!(line["params"]["env"]["moa_brain"], "default");
    assert!(work_rx.try_recv().is_err());
}

#[test]
fn from_spike_without_a_match_routes_as_usual() {
    let h = spike_home();
    let default_rx = listen(&h.tb, "default", None);
    let work_rx = listen(&h.tb, "work", None);
    let input = payload("Stop");
    let elsewhere = h.tb.root().join("other/brain.db").display().to_string();
    // The spike's MOA_BRAIN names the brain that started the session; it isn't used. The
    // account routes to work.
    let cmd = from_spike(
        &h.tb,
        &[
            ("MOA_DB", &elsewhere),
            ("MOA_BRAIN", "default"),
            ("CLAUDE_CONFIG_DIR", &h.store),
        ],
    );
    quiet(&run_hook(cmd, input.to_string().as_bytes()));
    let line = recv(&work_rx);
    assert!(line["params"]["env"]["moa_brain"].is_null(), "{line}");
    assert!(default_rx.try_recv().is_err());
}

#[test]
fn from_spike_spools_when_the_daemon_is_down() {
    let h = spike_home();
    let input = payload("Stop");
    let cmd = from_spike(&h.tb, &[("MOA_DB", &h.work_db), ("MOA_BRAIN", "default")]);
    quiet(&run_hook(cmd, input.to_string().as_bytes()));
    assert!(!h.tb.paths().spool("default").exists());
    let spool = fs::read_to_string(h.tb.paths().spool("work")).expect("work's spool");
    let lines: Vec<&str> = spool.lines().collect();
    assert_eq!(lines.len(), 1, "{spool}");
    let hook: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(hook["payload"], input);
    assert_eq!(hook["env"]["moa_brain"], "work");
}

#[test]
fn a_codex_hook_line_names_its_agent_and_store() {
    let tb = TempBrain::new(None);
    let store = dir(tb.root(), ".codex-c");
    let claude_dir = dir(tb.root(), ".claude-a");
    let rx = listen(&tb, "default", None);
    let cmd = agent_hook_command(
        &tb,
        "codex",
        &[("CODEX_HOME", &store), ("CLAUDE_CONFIG_DIR", &claude_dir)],
    );
    quiet(&run_hook(
        cmd,
        payload("UserPromptSubmit").to_string().as_bytes(),
    ));
    let line = recv(&rx);
    assert_eq!(line["params"]["agent"], "codex");
    assert_eq!(line["params"]["env"]["codex_home"], store);
    assert_eq!(line["params"]["env"]["moa_session"], "s-1");
    assert_eq!(line["params"]["env"]["moa_brain"], "default");
    assert!(line["params"]["env"]["claude_config_dir"].is_null());
}

#[test]
fn a_claude_hook_line_has_no_codex_home() {
    let tb = TempBrain::new(None);
    let store = dir(tb.root(), ".codex-c");
    let rx = listen(&tb, "default", None);
    let cmd = hook_command(&tb, &[("CODEX_HOME", &store)]);
    quiet(&run_hook(
        cmd,
        payload("UserPromptSubmit").to_string().as_bytes(),
    ));
    let line = recv(&rx);
    assert!(line["params"]["env"].get("codex_home").is_none());
}

#[test]
fn without_moa_brain_a_codex_hook_routes_by_codex_home() {
    let tb = TempBrain::new(None);
    let root = tb.root();
    let store = dir(root, ".codex-c");
    let home_store = dir(root, ".codex");
    let toml = format!(
        r#"
[brains.work]

[accounts.acct-c]
kind = "codex"
store = "{store}"
brain = "work"

[accounts.acct-h]
kind = "codex"
store = "{home_store}"
brain = "default"
"#
    );
    fs::create_dir_all(tb.paths().config_dir()).unwrap();
    fs::write(tb.paths().config_file(), toml).unwrap();
    let default_rx = listen(&tb, "default", None);
    let work_rx = listen(&tb, "work", None);
    let cwd = dir(root, "lantern");
    let mut input = payload("UserPromptSubmit");
    input["cwd"] = json!(cwd);
    let hook = |codex_home: Option<&str>| {
        let extra: Vec<(&str, &str)> = codex_home.map(|h| ("CODEX_HOME", h)).into_iter().collect();
        let mut cmd = agent_hook_command(&tb, "codex", &extra);
        cmd.env_remove("MOA_BRAIN");
        quiet(&run_hook(cmd, input.to_string().as_bytes()));
    };
    hook(Some(&store));
    assert_eq!(recv(&work_rx)["params"]["agent"], "codex");
    assert!(default_rx.try_recv().is_err());
    hook(None);
    assert_eq!(recv(&default_rx)["params"]["agent"], "codex");
    assert!(work_rx.try_recv().is_err());
}

#[test]
fn a_huge_codex_payload_keeps_its_turn_and_marks() {
    let tb = TempBrain::new(None);
    let rx = listen(&tb, "default", None);
    let mut input = payload("PostToolUse");
    input["turn_id"] = json!("turn-1");
    input["agent_id"] = json!("sub-1");
    input["model"] = json!("codex-auto-review");
    input["tool_response"] = json!("x".repeat(9 << 20));
    let out = run_hook(
        agent_hook_command(&tb, "codex", &[]),
        input.to_string().as_bytes(),
    );
    quiet(&out);
    let line = rx.recv_timeout(Duration::from_secs(10)).expect("a line");
    let line: Value = serde_json::from_str(&line).unwrap();
    let p = &line["params"]["payload"];
    assert_eq!(p["moa_cut"], true);
    assert_eq!(p["turn_id"], "turn-1");
    assert_eq!(p["agent_id"], "sub-1");
    assert_eq!(p["model"], "codex-auto-review");
    assert!(p.get("tool_response").is_none());
}

#[test]
fn an_unknown_agent_word_sends_nothing() {
    let tb = TempBrain::new(None);
    let rx = listen(&tb, "default", None);
    let out = run_hook(
        agent_hook_command(&tb, "gemini", &[]),
        payload("UserPromptSubmit").to_string().as_bytes(),
    );
    quiet(&out);
    assert!(out.stdout.is_empty());
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    assert!(!tb.paths().spool("default").exists());
}
