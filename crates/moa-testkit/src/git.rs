//! Real git repositories for tests. Git runs with the user's and the system's git config out
//! of the picture, so a global signing or default-branch setting can't change a test.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// `git -C dir args`, with no global or system config and no prompts. A repository named by
/// the environment (a test run from a git hook) is left out too: `dir` alone says which.
fn run(dir: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new("git");
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
    ] {
        cmd.env_remove(name);
    }
    cmd.arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .expect("git runs")
}

/// What `git -C dir args` printed; panics, with git's stderr, when it fails.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Whether `git -C dir args` succeeds.
pub fn git_succeeds(dir: &Path, args: &[&str]) -> bool {
    run(dir, args).status.success()
}

/// Makes `dir` (created if needed) a repository on `main`, with a local identity and one
/// commit; returns its canonical path.
pub fn git_repo(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).expect("the repository's folder");
    git(dir, &["init", "--quiet", "-b", "main"]);
    git(dir, &["config", "user.name", "moa test"]);
    git(dir, &["config", "user.email", "test@example.invalid"]);
    std::fs::write(dir.join("README"), "a repository for a test\n").expect("a file");
    git(dir, &["add", "README"]);
    git(dir, &["commit", "--quiet", "-m", "first"]);
    std::fs::canonicalize(dir).expect("a canonical path")
}
