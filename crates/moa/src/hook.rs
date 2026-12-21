//! `moa hook claude` and `moa hook codex`: what Claude Code and Codex run on every event,
//! the payload on stdin. The two differ in data only: the env they read, the payload fields
//! a cut keeps and the store that routes. Any other word does nothing. It sends
//! one JSON-RPC line to the brain's daemon, or spools it when the daemon is down. It uses std
//! only (no runtime, no client library, no child process), writes nothing to stderr and
//! always exits 0, so an agent never fails or waits on moa. Only SessionStart waits, at most
//! a second, for the daemon's `context`.
//!
//! `moa hook claude --from-spike` is the same hook, run by the spike's `track.sh` for an
//! agent the spike launched, once the switch has made v1 live (L3). Its brain is the one
//! whose `spike_db` is the spike's `MOA_DB`; the spike's `MOA_BRAIN` names the brain that
//! started the session, not the one that tracks it, so it is never used.

use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use moa_core::config::{BrainName, Config, agent_store};
use moa_core::hook::{HOOK_LINE_V, HookEnv, HookLine};
use moa_core::model::AgentKind;
use moa_core::route::{Route, route};
use moa_platform::{Paths, canonical, net, spool};
use moa_proto::MAX_LINE;
use serde::Deserializer;
use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde_json::{Map, Value};

/// The most of stdin the hook reads: the wire's line limit, and one byte to tell "over".
pub const HOOK_STDIN_CAP: u64 = MAX_LINE as u64 + 1;
/// A payload bigger than this is cut down to its identifying fields (H12).
pub const HOOK_PAYLOAD_ROOM: usize = MAX_LINE - (64 << 10);

const CONNECT: Duration = Duration::from_millis(200);
const WRITE: Duration = Duration::from_millis(200);
const SESSION_START_WAIT: Duration = Duration::from_secs(1);

/// The payload fields a cut payload keeps: the identifying ones, and the short ones the
/// normalizer reads, so a cut `PermissionRequest` still names its tool.
const KEPT: [&str; 9] = [
    "hook_event_name",
    "session_id",
    "cwd",
    "transcript_path",
    "tool_name",
    "source",
    "reason",
    "notification_type",
    "new_cwd",
];

/// The same for Codex: its own fields (`turn_id` and `agent_id` tell a subagent's turn,
/// `model` the reviewer's, `status` and `error` a failed one) in place of Claude's.
const CODEX_KEPT: [&str; 11] = [
    "hook_event_name",
    "session_id",
    "cwd",
    "transcript_path",
    "tool_name",
    "source",
    "turn_id",
    "agent_id",
    "model",
    "status",
    "error",
];

pub fn run(args: &[OsString]) -> ExitCode {
    let at_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_nanos()).ok())
        .unwrap_or(0);
    // Process-wide, so it is set here and not in `quietly`: a test calling `quietly` must
    // not silence every other test's panic.
    std::panic::set_hook(Box::new(|_| {}));
    quietly(|| match args.get(2).and_then(|a| a.to_str()) {
        Some("claude") => hook_agent(
            AgentKind::Claude,
            at_ns,
            args.get(3).is_some_and(|a| a == "--from-spike"),
        ),
        Some("codex") => hook_agent(AgentKind::Codex, at_ns, false),
        _ => {}
    });
    ExitCode::SUCCESS
}

/// Runs `f` so that a panic in it goes no further; with `run`'s silent panic hook, the hook
/// exits 0 with nothing on stderr whatever happens.
fn quietly(f: impl FnOnce()) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
}

fn hook_agent(agent: AgentKind, at_ns: i64, from_spike: bool) {
    let mut input = Vec::new();
    if std::io::stdin()
        .lock()
        .take(HOOK_STDIN_CAP)
        .read_to_end(&mut input)
        .is_err()
    {
        return;
    }
    let kept: &[&str] = match agent {
        AgentKind::Claude => &KEPT,
        AgentKind::Codex => &CODEX_KEPT,
    };
    let Some(payload) = parse_payload(&input, kept) else {
        return;
    };
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let claude = agent == AgentKind::Claude;
    let mut env = HookEnv {
        moa_session: var("MOA_SESSION"),
        moa_brain: if from_spike { None } else { var("MOA_BRAIN") },
        claude_config_dir: claude.then(|| var("CLAUDE_CONFIG_DIR")).flatten(),
        claude_session_id: claude.then(|| var("CLAUDE_CODE_SESSION_ID")).flatten(),
        codex_home: (!claude).then(|| var("CODEX_HOME")).flatten(),
        tmux: var("TMUX"),
        tmux_pane: var("TMUX_PANE"),
    };
    let Ok(paths) = Paths::from_env() else {
        return;
    };
    // L8: without the switch flag the real home is the spike's. A v1-launched agent still
    // running after a switch back sends nothing and spools nothing, so a later switch never
    // drains its stale events. Silently: a hook never fails the agent.
    if paths.check_live().is_err() {
        return;
    }
    let mut config = None;
    if from_spike {
        config = load_config(&paths);
        env.moa_brain = config
            .as_ref()
            .zip(var("MOA_DB"))
            .and_then(|(c, db)| spike_brain(c, Path::new(&db)))
            .map(|b| b.as_str().to_string());
    }
    let Some(brain) = pick_brain(&paths, agent, &env, &payload, config) else {
        return;
    };
    let Ok(socket) = paths.socket(brain.as_str()) else {
        return;
    };
    let session_start = payload["hook_event_name"] == "SessionStart";
    let hook = HookLine {
        v: HOOK_LINE_V,
        agent,
        at_ns,
        pid: std::process::id(),
        seq: 0,
        env,
        payload,
    };
    let Ok(hook_json) = serde_json::to_string(&hook) else {
        return;
    };
    // Only SessionStart is a request: its reply carries the context.
    let id = if session_start { r#""id":1,"# } else { "" };
    let line = format!("{{\"jsonrpc\":\"2.0\",{id}\"method\":\"hook\",\"params\":{hook_json}}}\n");
    match send(&socket, line.as_bytes()) {
        Some(stream) if session_start => {
            if let Some(text) = read_context(stream) {
                print_context(&text);
            }
        }
        Some(_) => {}
        None => {
            let _ = spool::append(&paths.spool(brain.as_str()), hook_json.as_bytes());
        }
    }
}

/// The payload as an object, cut down when it is too big for the wire. `None` for anything
/// that isn't a JSON object (or a too-big one whose event name can't be found).
fn parse_payload(input: &[u8], kept: &[&str]) -> Option<Value> {
    if input.len() <= HOOK_PAYLOAD_ROOM {
        return match serde_json::from_slice::<Value>(input) {
            Ok(v @ Value::Object(_)) => Some(v),
            _ => None,
        };
    }
    // Too big to forward whole, and perhaps cut off by the cap, so no whole parse: take the
    // kept fields as far as they come before the end.
    let mut found = Map::new();
    let _ = serde_json::Deserializer::from_slice(input).deserialize_map(Pick(kept, &mut found));
    if !found.contains_key("hook_event_name") {
        return None;
    }
    found.insert("moa_cut".into(), Value::Bool(true));
    Some(Value::Object(found))
}

/// Collects the kept fields from an object, skipping the rest. The fields it has found stay
/// in the map even when the input ends early.
struct Pick<'a, 'k>(&'k [&'k str], &'a mut Map<String, Value>);

impl<'de> Visitor<'de> for Pick<'_, '_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("an object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<String>()? {
            if self.0.contains(&key.as_str()) {
                let value = map.next_value::<Value>()?;
                self.1.insert(key, value);
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

/// The brain whose `spike_db` is the file `moa_db`, both made canonical: the spike may
/// spell its DB's path through a symlinked folder (L3).
pub fn spike_brain(config: &Config, moa_db: &Path) -> Option<BrainName> {
    let db = canonical(moa_db);
    config
        .brains
        .iter()
        .find(|(_, b)| b.spike_db.as_deref().is_some_and(|s| canonical(s) == db))
        .map(|(name, _)| name.clone())
}

/// The brain's moa.toml, `None` when it can't be read or doesn't parse.
fn load_config(paths: &Paths) -> Option<Config> {
    let text = paths.read_config().ok()?;
    Config::from_file_text(text.as_deref(), paths.home(), canonical).ok()
}

/// The brain this hook is for: `env.moa_brain` when set, else the one the folder and account
/// route to, by `config` when it is already loaded. `None` when there is nowhere to send it.
fn pick_brain(
    paths: &Paths,
    agent: AgentKind,
    env: &HookEnv,
    payload: &Value,
    config: Option<Config>,
) -> Option<BrainName> {
    if let Some(name) = &env.moa_brain {
        return BrainName::parse(name).ok();
    }
    let config = match config {
        Some(c) => c,
        None => load_config(paths)?,
    };
    let dir = match agent {
        AgentKind::Claude => &env.claude_config_dir,
        AgentKind::Codex => &env.codex_home,
    };
    let store = canonical(&agent_store(
        agent,
        dir.as_deref().map(OsStr::new),
        paths.home(),
    ));
    let cwd = canonical(Path::new(payload.get("cwd")?.as_str()?));
    match route(&config, config.account_for_store(&store), &cwd, None) {
        Route::Brain(b) => Some(b),
        Route::NotAvailable => None,
    }
}

/// Connects and writes the line; the stream when both worked.
fn send(socket: &Path, line: &[u8]) -> Option<UnixStream> {
    let mut stream = net::connect_within(socket, CONNECT).ok()?;
    stream.set_write_timeout(Some(WRITE)).ok()?;
    // Set before the write: once the daemon has answered and closed its end, macOS refuses
    // socket options (EINVAL), though the answer is still there to read. The wait still
    // starts at the read.
    stream.set_read_timeout(Some(SESSION_START_WAIT)).ok()?;
    stream.write_all(line).ok()?;
    Some(stream)
}

/// The `context` of the daemon's reply, when it gives one in time (`send` set the wait).
fn read_context(stream: UnixStream) -> Option<String> {
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).ok()?;
    let reply: Value = serde_json::from_str(&reply).ok()?;
    let text = reply.pointer("/result/context")?.as_str()?;
    (!text.is_empty()).then(|| text.to_string())
}

fn print_context(text: &str) {
    let text = Value::from(text);
    let _ = writeln!(
        std::io::stdout(),
        r#"{{"hookSpecificOutput":{{"hookEventName":"SessionStart","additionalContext":{text}}}}}"#
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A payload too big for the wire: the identifying fields, then `filler`.
    fn too_big(filler: &str) -> Vec<u8> {
        let head = r#"{"hook_event_name":"PostToolUse","session_id":"conv-1","cwd":"/work/Lantern","tool_response":""#;
        let mut input = head.as_bytes().to_vec();
        while input.len() <= HOOK_PAYLOAD_ROOM {
            input.extend_from_slice(filler.as_bytes());
        }
        input
    }

    /// H12: a cut payload keeps the fields that identify it, and drops the rest.
    #[test]
    fn a_cut_payload_keeps_its_identifying_fields() {
        let mut input = too_big("x");
        input.extend_from_slice(br#"","tool_name":"Bash"}"#);
        let cut = parse_payload(&input, &KEPT).expect("a cut payload");
        assert_eq!(cut["hook_event_name"], "PostToolUse");
        assert_eq!(cut["session_id"], "conv-1");
        assert_eq!(cut["cwd"], "/work/Lantern");
        assert_eq!(cut["tool_name"], "Bash");
        assert_eq!(cut["moa_cut"], true);
        assert!(cut.get("tool_response").is_none());
    }

    /// Stdin capped in the middle of an escaped string: what came before the cut is kept.
    #[test]
    fn a_cut_in_the_middle_of_an_escape_keeps_what_came_before() {
        let mut input = too_big(r#"a\"b\n"#);
        // The cap falls just after a backslash, so the string ends inside an escape.
        input.push(b'\\');
        let cut = parse_payload(&input, &KEPT).expect("a cut payload");
        assert_eq!(cut["hook_event_name"], "PostToolUse");
        assert_eq!(cut["session_id"], "conv-1");
        assert_eq!(cut["cwd"], "/work/Lantern");
    }

    /// An event name past the cut can't be found: the payload is dropped.
    #[test]
    fn a_cut_before_the_event_name_drops_the_payload() {
        let mut input = br#"{"tool_response":""#.to_vec();
        while input.len() <= HOOK_PAYLOAD_ROOM {
            input.push(b'x');
        }
        input.extend_from_slice(br#"","hook_event_name":"Stop"}"#);
        assert_eq!(parse_payload(&input[..HOOK_PAYLOAD_ROOM + 10], &KEPT), None);
    }

    /// M3: a panic in the hook goes no further than `quietly`.
    #[test]
    fn a_panic_in_the_hook_is_swallowed() {
        quietly(|| panic!("a test panic"));
    }

    /// C8: a daemon quick enough to answer and hang up before the hook starts reading still
    /// has its context printed.
    #[test]
    fn an_answer_that_comes_before_the_read_is_kept() {
        let tb = moa_testkit::TempBrain::new(None);
        let socket = tb.paths().socket("default").expect("a socket path");
        std::fs::create_dir_all(socket.parent().expect("a run dir")).expect("the run dir");
        let listener = std::os::unix::net::UnixListener::bind(&socket).expect("bind");
        let daemon = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("the hook connects");
            let mut reader = BufReader::new(stream);
            reader
                .read_line(&mut String::new())
                .expect("the hook's line");
            writeln!(
                reader.get_mut(),
                r#"{{"jsonrpc":"2.0","id":1,"result":{{"context":"hi"}}}}"#
            )
            .expect("the answer");
        });
        let stream = send(&socket, b"{}\n").expect("the line is sent");
        // The daemon has answered and closed its end before the hook reads.
        daemon.join().expect("the daemon thread");
        assert_eq!(read_context(stream).as_deref(), Some("hi"));
    }

    /// A cut Claude payload keeps its old fields only: Codex's `error` is not one of them.
    #[test]
    fn a_claude_cut_keeps_only_its_old_fields() {
        let head = r#"{"hook_event_name":"StopFailure","session_id":"conv-1","error":"rate_limit","tool_response":""#;
        let mut input = head.as_bytes().to_vec();
        while input.len() <= HOOK_PAYLOAD_ROOM {
            input.push(b'x');
        }
        let cut = parse_payload(&input, &KEPT).expect("a cut payload");
        assert_eq!(cut["hook_event_name"], "StopFailure");
        assert!(cut.get("error").is_none());
        let cut = parse_payload(&input, &CODEX_KEPT).expect("a cut payload");
        assert_eq!(cut["error"], "rate_limit");
    }
}
