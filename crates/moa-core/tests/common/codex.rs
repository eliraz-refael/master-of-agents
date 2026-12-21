//! The rig Codex's tests share: the accounts, a brain whose link is up and that opens a
//! Codex tab, and a hook from the session it opened.

use std::path::{Path, PathBuf};

use moa_core::UtcMs;
use moa_core::effect::Input;
use moa_core::hook::{HookEnvelope, HookKind};
use moa_core::model::{AgentKind, SessionId};
use moa_core::op::Op;
use moa_core::state::{Deps, State};
use moa_testkit::brain::TypicalBrain;

use super::*;

pub const TOML: &str = r#"
[brains.default]
folders = ["~/private"]
open_account = "acct-a"

[accounts.acct-a]
kind = "claude"
store = "~/.claude-a"
launcher = "/opt/claude"

[accounts.acct-c]
kind = "codex"
store = "~/.codex-c"
launcher = "/opt/codex"

[accounts.acct-h]
kind = "codex"
store = "~/.codex"
launcher = "/opt/codex"

[accounts.acct-n]
kind = "codex"
store = "~/.codex-n"
"#;

pub const MOA_EXE: &str = "/opt/moa/bin/moa";

/// [`TOML`] with `open_account` set to `account` and Codex's flags in the deps, which
/// `tweak` may change; linked.
pub fn world_with(account: &str, tweak: impl FnOnce(&mut Deps)) -> (TypicalBrain, State) {
    let toml = TOML.replace(
        "open_account = \"acct-a\"",
        &format!("open_account = \"{account}\""),
    );
    let b = TypicalBrain::new();
    let mut deps = Deps {
        session_plugin: PathBuf::from(PLUGIN),
        home: b.home.clone(),
        codex_flags: moa_agents::codex::launch_flags(Path::new(MOA_EXE)),
        ..Deps::default()
    };
    tweak(&mut deps);
    let snapshot = b.snapshot();
    let mut st = loaded_with(&b, &toml, deps, snapshot);
    link_up(&b, &mut st);
    (b, st)
}

pub fn lantern(b: &TypicalBrain) -> PathBuf {
    b.home.join("private/lantern")
}

pub fn open_with(path: &Path, account: Option<&str>, prompt: Option<&str>) -> Op {
    Op::SessionOpen {
        path: path.to_path_buf(),
        account: account.map(String::from),
        title: None,
        group: None,
        prompt: prompt.map(String::from),
        bg: false,
    }
}

/// A hook from Codex session `session`, in conversation `conv`, `plus_ms` after the brain's
/// now, with `store_dir` `<home>/.codex-c` and pid 300.
pub fn codex_hook(
    b: &TypicalBrain,
    session: SessionId,
    conv: &str,
    seq: u32,
    plus_ms: i64,
    kind: HookKind,
) -> Input {
    let at = UtcMs(b.now().wall.0 + plus_ms);
    let mut envelope: HookEnvelope = envelope(&session.to_string(), conv, at, seq, kind);
    envelope.agent = AgentKind::Codex;
    envelope.store_dir = Some(b.home.join(".codex-c").display().to_string());
    envelope.pid = 300;
    Input::Hook {
        reply: None,
        envelope,
    }
}
