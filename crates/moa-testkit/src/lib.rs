//! Test support for moa: a throwaway tmux server in an isolated home and environment.

pub mod brain;
mod child;
pub mod fake;
mod git;
pub mod recording;
mod sandbox;
pub mod spike_fixture;
pub mod spike_gen;
pub mod stub;
pub mod temp_brain;
mod terminal;

pub use child::{Owned, ended_within};
pub use git::{git, git_repo, git_succeeds};
pub use sandbox::{Sandbox, TMUX_NOT_FOUND, tmux_path, wait_for};
pub use spike_fixture::{OLD_SCHEMA_SQL, Scenario, SpikeBrain, SpikeFixture, ids};
pub use stub::{StubStep, stub_log, write_stub_script};
pub use temp_brain::TempBrain;
pub use terminal::{Terminal, pty, without_terminal};

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// One step of a `fake-claude` script, a JSON line in `.fake-claude.jsonl`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "do")]
pub enum FakeStep {
    /// Fire a hook event with these fields (plus the ones fake-claude fills in).
    Hook {
        event: String,
        #[serde(flatten)]
        fields: Map<String, Value>,
    },
    Sleep {
        ms: u64,
    },
    /// Wait until `<cwd>/<file>` exists: a test opens the gate once it has seen what the
    /// steps before it did, so no step races the clock.
    Wait {
        file: String,
    },
    /// Answer what is typed into the pane next, as Claude does an ask moa types: read the
    /// pane's input until a bracketed paste ends and an Enter follows it, fire
    /// `UserPromptSubmit` with the pasted text (its paste marks gone, its line breaks `\n`),
    /// then `Stop` with `reply` as the turn's last message. A script with an `Answer` puts its
    /// terminal in raw mode with bracketed paste on as it starts, as Claude's prompt box is,
    /// so a paste that comes early is bracketed too. In fake-codex the prompt starts a turn
    /// when none runs and else steers the running one.
    Answer {
        reply: String,
    },
    /// Run `argv` in the agent's folder with its environment, and wait for it to exit: as
    /// Claude runs `moactl` from a Bash tool call. Its `{argv, code, stdout, stderr}` is a
    /// line of `.fake-claude.run` (`.fake-codex.run`, for fake-codex, which also sets
    /// `CODEX_THREAD_ID` to its conversation id for the command alone), written before its stdout and stderr, then `exit <code>`,
    /// are shown in the pane.
    Run {
        argv: Vec<String>,
    },
    /// `/clear`: end the session, take a new id, start again. The new id is the old one's
    /// last part plus one (`…0001` → `…0002`), so agents that `/clear` never share one.
    Clear,
    /// Quit cleanly.
    Exit,
    /// Crash at once.
    Die,
    /// Sit there forever.
    Hang,
}

/// The path of a test binary (`fake-claude`, `stub-acp`), built next to the test binaries by
/// `--workspace`.
pub fn test_bin(name: &str) -> PathBuf {
    let exe = std::env::current_exe().expect("current_exe");
    // Test binaries sit in `deps/` (or deeper, in a per-package build dir) under the profile
    // dir that holds the workspace's binaries, so look upward for it.
    exe.ancestors()
        .skip(1)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("{name} isn't built: run the tests with --workspace"))
}

/// The path of the `fake-claude` binary.
pub fn fake_claude() -> PathBuf {
    test_bin("fake-claude")
}

/// The path of the `fake-codex` binary.
pub fn fake_codex() -> PathBuf {
    test_bin("fake-codex")
}

/// The path of the `stub-acp` binary: a scripted stand-in for moa's agent.
pub fn stub_acp() -> PathBuf {
    test_bin("stub-acp")
}

/// A `moa.toml` whose default brain's moa runs on `acct-a`, a Claude account (store
/// `~/.claude-acct-a`, launcher `fake-claude`) whose ACP adapter is `stub-acp`. The stub reads
/// its script from the brain's agent folder ([`write_stub_script`]).
pub fn stub_moa_toml() -> String {
    moa_toml_with_adapter(&stub_acp())
}

/// [`stub_moa_toml`], with a second account `acct-b` set up the same way: one moa can switch
/// to.
pub fn stub_moa_toml_two_accounts() -> String {
    format!(
        "{}{}",
        stub_moa_toml(),
        claude_account("acct-b", &stub_acp())
    )
}

/// [`stub_moa_toml`], with `adapter` as the account's ACP adapter.
pub fn moa_toml_with_adapter(adapter: &Path) -> String {
    format!(
        "[brains.default]\nmoa_account = \"acct-a\"\n{}",
        claude_account("acct-a", adapter)
    )
}

/// The `moa.toml` table of Claude account `name`: store `~/.claude-<name>`, launcher
/// `fake-claude`, and `adapter` as its ACP adapter.
fn claude_account(name: &str, adapter: &Path) -> String {
    format!(
        "[accounts.{name}]\nkind = \"claude\"\nstore = \"~/.claude-{name}\"\n\
         launcher = \"{}\"\nacp = \"{}\"\n",
        fake_claude().display(),
        adapter.display()
    )
}

/// Runs `exe`, a program just written (a copy of `moa`), once with `args`, untimed, and
/// waits for it. macOS assesses a program the first time it runs after its file is written
/// or its inode changes, reading the whole file: for the 100 MB debug `moa` that took 0.7 s
/// on an idle machine, 2 to 10 s on a loaded one, and 10 s for six copies at once. A test
/// that times what a fresh copy does (its start, its upgrade) pays that here instead.
/// `HOME` and `MOA_ROOT` are the program's own folder, in the test's root.
///
/// It is run again while Linux says it is busy ([`when_not_busy`]): once it has run, no
/// process holds it open for writing, so moa, or the test, can run it from then on.
pub fn first_run(exe: &Path, args: &[&str]) {
    let dir = exe.parent().expect("a program in a folder");
    let status = when_not_busy(|| {
        std::process::Command::new(exe)
            .args(args)
            .env_clear()
            .env("HOME", dir)
            .env("MOA_ROOT", dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
    })
    .unwrap_or_else(|e| panic!("{} couldn't run: {e}", exe.display()));
    assert!(status.success(), "{} {args:?}: {status}", exe.display());
}

/// How long [`when_not_busy`] tries again.
const BUSY_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// `start` (the start of a program this process just wrote), tried again every 10 ms for
/// up to 5 s while Linux refuses it as busy (`ETXTBSY`, "Text file busy").
///
/// Linux won't run a program any process holds open for writing. A test's own copy can be:
/// another of the test's threads that starts a program while the copy is open forks a child
/// that holds a copy of the copy's descriptor until the child's own exec closes it. That
/// lasts as long as the child takes to reach its exec, so trying again soon finds it gone.
pub fn when_not_busy<T>(mut start: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let deadline = std::time::Instant::now() + BUSY_WAIT;
    loop {
        match start() {
            Err(e)
                if e.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            done => return done,
        }
    }
}

/// A new build at `exe`, from the program `src` (a `moa`): a copy written beside it, given
/// a later time (a build id hashes it), run once ([`first_run`]), and renamed over it, never
/// written into a running program (macOS kills a process whose signed program changes in
/// place).
pub fn rebuild_from(src: &Path, exe: &Path) {
    let next = exe.with_extension("next");
    std::fs::copy(src, &next).unwrap();
    let later =
        std::fs::metadata(exe).unwrap().modified().unwrap() + std::time::Duration::from_secs(5);
    std::fs::File::options()
        .write(true)
        .open(&next)
        .unwrap()
        .set_modified(later)
        .unwrap();
    // macOS's assessment of the new file, paid before moa sees it (the rename's is shorter).
    first_run(&next, &["build-id"]);
    std::fs::rename(&next, exe).unwrap();
}

/// What [`listed_by`] ends each line's format with. tmux gives up expanding a format that
/// takes over 100 ms (its `FORMAT_TIME_LIMIT`, wall time, which a loaded machine can spend)
/// and prints the line as far as it got, without a word: a line that doesn't end with this
/// was cut short.
const WHOLE: &str = "\t.";

/// How long [`listed_by`] reads again while tmux cuts lines short.
const WHOLE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// The lines of `tmux args… -F format`, run through `tmux` (any server's), each whole: a
/// listing in which tmux cut a line short (it lacks the tab and dot each line ends with) is read again, every 10 ms for up to
/// 10 s. `tmux`'s error is given back as soon as it fails.
#[track_caller]
pub fn listed_by(
    mut tmux: impl FnMut(&[&str]) -> std::io::Result<String>,
    args: &[&str],
    format: &str,
) -> std::io::Result<Vec<String>> {
    let format = format!("{format}{WHOLE}");
    let mut all = args.to_vec();
    all.extend(["-F", &format]);
    let deadline = std::time::Instant::now() + WHOLE_WAIT;
    loop {
        let list = tmux(&all)?;
        let whole = list
            .lines()
            .map(|l| l.strip_suffix(WHOLE).map(str::to_string))
            .collect::<Option<Vec<String>>>();
        if let Some(lines) = whole {
            return Ok(lines);
        }
        assert!(
            std::time::Instant::now() < deadline,
            "tmux kept cutting {args:?}'s lines short: {list:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// `fake-claude` under the name `claude`: the symlink `<dir>/bin/claude`, so process reads
/// recognise it as Claude by its argv (R9). Returns the symlink's path.
pub fn fake_claude_named_claude(dir: &Path) -> PathBuf {
    link_in_bin(dir, "claude", &fake_claude())
}

/// `fake-codex` under the name `codex`: the symlink `<dir>/bin/codex`, so process reads
/// recognise it as Codex by its argv[0] (S14). Returns the symlink's path.
pub fn fake_codex_named_codex(dir: &Path) -> PathBuf {
    link_in_bin(dir, "codex", &fake_codex())
}

fn link_in_bin(dir: &Path, name: &str, target: &Path) -> PathBuf {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("make the bin folder");
    let link = bin.join(name);
    // A second call replaces the link; a link that can't be replaced fails just below.
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(target, &link).expect("link the fake under its agent's name");
    link
}

/// Write `steps` as `<dir>/.fake-claude.jsonl`, the script fake-claude reads from its cwd.
pub fn write_script(dir: &Path, steps: &[FakeStep]) {
    let mut text = String::new();
    for step in steps {
        text.push_str(&serde_json::to_string(step).expect("step json"));
        text.push('\n');
    }
    std::fs::write(dir.join(".fake-claude.jsonl"), text).expect("write fake-claude script");
}

/// What fake-codex records about how it was launched, in its folder: one JSON line.
pub const FAKE_CODEX_LAUNCH: &str = ".fake-codex.launch";

/// The ids fake-codex's `resume` refuses as unknown, one a line, in its folder.
pub const FAKE_CODEX_UNKNOWN: &str = ".fake-codex-unknown";

/// What fake-codex's `Run` records, in its folder: a JSON line a run, as `.fake-claude.run`.
pub const FAKE_CODEX_RUN: &str = ".fake-codex.run";

/// The conversation id fake-codex uses when its folder has no `.fake-codex.id`.
pub const FAKE_CODEX_FIRST_ID: &str = "01b00000-0000-7000-8000-000000000001";

/// Write `steps` as `<dir>/.fake-codex.jsonl`, the script fake-codex reads from its cwd.
pub fn write_codex_script(dir: &Path, steps: &[FakeStep]) {
    let mut text = String::new();
    for step in steps {
        text.push_str(&serde_json::to_string(step).expect("step json"));
        text.push('\n');
    }
    std::fs::write(dir.join(".fake-codex.jsonl"), text).expect("write fake-codex script");
}

/// Writes a fake Claude transcript, `<store>/projects/<slot>/<id>.jsonl`, one JSON line per
/// value, each ending in a newline. Returns the file's path.
pub fn write_transcript(store: &Path, slot: &str, id: &str, lines: &[Value]) -> PathBuf {
    let dir = store.join("projects").join(slot);
    std::fs::create_dir_all(&dir).expect("make the project slot");
    let mut text = String::new();
    for line in lines {
        text.push_str(&serde_json::to_string(line).expect("line json"));
        text.push('\n');
    }
    let file = dir.join(format!("{id}.jsonl"));
    std::fs::write(&file, text).expect("write the transcript");
    file
}

/// A transcript's user line, as Claude writes a typed prompt.
pub fn user_line(cwd: &str, text: &str) -> Value {
    serde_json::json!({
        "type": "user",
        "cwd": cwd,
        "isMeta": false,
        "message": {"role": "user", "content": text},
    })
}

/// A transcript's title line, as Claude names a conversation by itself.
pub fn ai_title(t: &str) -> Value {
    serde_json::json!({"type": "ai-title", "aiTitle": t})
}

/// A transcript's title line, as `/rename` names a conversation.
pub fn custom_title(t: &str) -> Value {
    serde_json::json!({"type": "custom-title", "customTitle": t})
}
