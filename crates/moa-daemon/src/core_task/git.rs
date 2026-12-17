//! The git jobs the core asks for ([`Effect::Git`]): a new worktree on a new branch, made off
//! the core's task. Jobs run one at a time, in the order asked, and none is dropped.
//!
//! Every git call runs in the folder it is about (`-C`), with stdin closed and
//! `GIT_TERMINAL_PROMPT=0`, so nothing waits on a terminal, and is cut at its limit
//! ([`run_within`]). A job leaves alone what it didn't make: it never checks out, resets or
//! removes anything, and a failure deletes nothing.
//!
//! [`Effect::Git`]: moa_core::effect::Effect::Git

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use moa_core::worktree::{Fetch, GitAsk, GitDone, Made, Refusal, WORKTREES, dir_name};
use moa_platform::child::{Ran, run_within};
use moa_platform::{Spawner, canonical, lock, which};
use tokio::task::JoinHandle;

use crate::clock::utc_ms;

/// How long `git fetch` has; past it, the work goes on from what git already has.
pub const FETCH_LIMIT: Duration = Duration::from_secs(8);
/// How long each other git call has: `git worktree add` checks out a whole tree.
pub const ADD_LIMIT: Duration = Duration::from_secs(60);

/// The answer when git can't be started, or its job panicked.
const COULDNT_RUN: &str = "git couldn't be run";
/// The answer when a git call other than the fetch passes its limit.
const TOO_SLOW: &str = "git didn't answer in time";
/// The answer when git failed without a line on stderr.
const NO_WORD: &str = "git failed without saying why";
/// The most of each of git's outputs a job keeps.
const OUT_MAX: usize = 64 * 1024;
/// Variables that would name a repository other than the folder a call is about.
const REPO_ENV: [&str; 4] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
];

/// How a job runs git. `exe` is `git` on the daemon's `PATH`, `None` when it isn't there.
pub(super) struct Git {
    pub exe: Option<PathBuf>,
    pub spawner: Spawner,
    pub fetch_limit: Duration,
    pub add_limit: Duration,
}

/// How one git call that ran to its end went.
enum Said {
    /// It exited 0, printing this (trimmed).
    Yes(String),
    /// It exited with `code` (`None`: by a signal), and this first line of stderr.
    No { code: Option<i32>, line: String },
}

impl Said {
    fn yes(&self) -> bool {
        matches!(self, Said::Yes(_))
    }
}

impl From<Ran> for Said {
    fn from(ran: Ran) -> Said {
        if ran.success() {
            return Said::Yes(String::from_utf8_lossy(&ran.stdout).trim().to_string());
        }
        let stderr = String::from_utf8_lossy(&ran.stderr);
        let line = stderr.lines().map(str::trim).find(|l| !l.is_empty());
        Said::No {
            code: ran.status.and_then(|s| s.code()),
            line: line.unwrap_or(NO_WORD).to_string(),
        }
    }
}

impl Git {
    /// `git -C dir args` within `limit`; `None` when it was cut at the limit. A git that can't
    /// start is a refusal.
    async fn run(
        &self,
        exe: &Path,
        dir: &Path,
        args: &[&str],
        limit: Duration,
    ) -> Result<Option<Said>, Refusal> {
        let mut cmd = Command::new(exe);
        for name in REPO_ENV {
            cmd.env_remove(name);
        }
        cmd.arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null());
        match run_within(&self.spawner, &mut cmd, limit, OUT_MAX).await {
            Ok(ran) => Ok(ran.map(Said::from)),
            Err(_) => Err(Refusal::Git(COULDNT_RUN.into())),
        }
    }

    /// [`Git::run`] within `add_limit`; a call cut at it is a refusal too.
    async fn ask(&self, exe: &Path, dir: &Path, args: &[&str]) -> Result<Said, Refusal> {
        let said = self.run(exe, dir, args, self.add_limit).await?;
        said.ok_or_else(|| Refusal::Git(TOO_SLOW.into()))
    }

    /// Whether the repository has the ref `full` (`refs/...`): `show-ref` exits 0 when it is
    /// there and 1 when it isn't. Any other end is a refusal, with git's word, so an error
    /// never passes for "not there".
    async fn has(&self, exe: &Path, dir: &Path, full: &str) -> Result<bool, Refusal> {
        let verify = ["show-ref", "--verify", "--quiet", full];
        match self.ask(exe, dir, &verify).await? {
            Said::Yes(_) => Ok(true),
            Said::No { code: Some(1), .. } => Ok(false),
            Said::No { line, .. } => Err(Refusal::Git(line)),
        }
    }
}

/// One job: a new worktree for `ask.branch`, under the main checkout of the repository
/// `ask.folder` is in, from origin's main branch after a fetch (or, with no `origin`, from
/// the main checkout's branch). Refused, with nothing made, when the branch or the folder is
/// taken.
pub(super) async fn worktree(git: &Git, ask: &GitAsk) -> Result<Made, Refusal> {
    let Some(exe) = git.exe.as_deref() else {
        return Err(Refusal::NoGit);
    };
    let common = match git
        .ask(exe, &ask.folder, &["rev-parse", "--git-common-dir"])
        .await?
    {
        Said::Yes(dir) if !dir.is_empty() => canonical(&ask.folder.join(dir)),
        _ => return Err(Refusal::NotARepo(ask.folder.clone())),
    };
    let main = match common.parent() {
        Some(main) if common.file_name() == Some(OsStr::new(".git")) => main.to_path_buf(),
        _ => return Err(Refusal::Bare(ask.folder.clone())),
    };

    let (base_ref, fetch) = if git
        .ask(exe, &main, &["remote", "get-url", "origin"])
        .await?
        .yes()
    {
        // Read first: a fetch that fails empties `FETCH_HEAD` (or makes it, empty).
        let last = fetched_at(&common);
        let fetch = match git
            .run(exe, &main, &["fetch", "--quiet", "origin"], git.fetch_limit)
            .await
        {
            Ok(Some(Said::Yes(_))) => Fetch::Fresh,
            Ok(Some(Said::No { .. }) | None) | Err(_) => Fetch::Stale { last },
        };
        (origins_main(git, exe, &main).await?, fetch)
    } else {
        let head = ["symbolic-ref", "--quiet", "--short", "HEAD"];
        match git.ask(exe, &main, &head).await? {
            Said::Yes(branch) if !branch.is_empty() => (branch, Fetch::NoRemote),
            _ => return Err(Refusal::NoMain),
        }
    };

    let branch = &ask.branch;
    if git.has(exe, &main, &format!("refs/heads/{branch}")).await? {
        return Err(Refusal::BranchTaken(branch.clone()));
    }
    if git
        .has(exe, &main, &format!("refs/remotes/origin/{branch}"))
        .await?
    {
        return Err(Refusal::RemoteTaken(branch.clone()));
    }
    // Relative to the main checkout, where every call below runs.
    let rel = format!("{WORKTREES}/{}", dir_name(branch));
    let path = main.join(&rel);
    if path.symlink_metadata().is_ok() {
        return Err(Refusal::FolderTaken(path));
    }

    // `check-ignore -q` exits 0 when the folder is ignored, 1 when it isn't. Either way the
    // worktree is still made; one that isn't ignored shows in the main checkout's `git status`.
    match git.ask(exe, &main, &["check-ignore", "-q", &rel]).await? {
        Said::Yes(_) => {}
        Said::No { code: Some(1), .. } => {
            if let Err(e) = exclude(&common) {
                tracing::warn!(
                    "git job {}: moa's worktrees couldn't be excluded locally: {}",
                    ask.job,
                    e.kind()
                );
            }
        }
        Said::No { .. } => tracing::warn!(
            "git job {}: git couldn't say whether moa's worktrees are ignored; they aren't excluded",
            ask.job
        ),
    }

    let commit = format!("{base_ref}^{{commit}}");
    let base_commit = match git
        .ask(exe, &main, &["rev-parse", "--verify", &commit])
        .await?
    {
        Said::Yes(c) => c,
        Said::No { line, .. } => return Err(Refusal::Git(line)),
    };
    // From the commit itself, so the worktree is what the answer says whatever moves the ref
    // meanwhile. `-b` refuses a branch that exists, and git a folder that does: nothing is
    // ever reused.
    let add = [
        "worktree",
        "add",
        "--quiet",
        "--no-track",
        "-b",
        branch,
        &rel,
        &base_commit,
    ];
    let failed = match git.run(exe, &main, &add, git.add_limit).await? {
        Some(Said::Yes(_)) => None,
        Some(Said::No { line, .. }) => Some(Refusal::Git(line)),
        None => Some(Refusal::Slow),
    };
    let made = Made {
        main,
        path,
        branch: branch.clone(),
        base_ref,
        base_commit,
        fetch,
        but: None,
    };
    match failed {
        None => Ok(made),
        Some(why) => after_a_failed_add(git, exe, made, why).await,
    }
}

/// What a failed or cut `git worktree add` left, said, as it is: a checkout hook can fail, or
/// hang, after the worktree is made, and git makes the branch before the folder. A worktree
/// that is there is named, with git's complaint; else a branch that is there (this job's git
/// made it: the job refused one that was there before). Nothing is removed. A look that fails
/// leaves the plain reason.
async fn after_a_failed_add(
    git: &Git,
    exe: &Path,
    made: Made,
    why: Refusal,
) -> Result<Made, Refusal> {
    let list = ["worktree", "list", "--porcelain"];
    let Ok(Said::Yes(listed)) = git.ask(exe, &made.main, &list).await else {
        return Err(why);
    };
    let path = canonical(&made.path);
    let there = listed
        .lines()
        .filter_map(|l| l.strip_prefix("worktree "))
        .any(|p| canonical(Path::new(p)) == path);
    if there {
        return Ok(Made {
            but: Some(why),
            ..made
        });
    }
    let full = format!("refs/heads/{}", made.branch);
    match git.has(exe, &made.main, &full).await {
        Ok(true) => Err(Refusal::BranchLeft(made.branch, Box::new(why))),
        _ => Err(why),
    }
}

/// Origin's main branch: what `origin/HEAD` names, when that branch is there (after origin
/// renames its main branch, `origin/HEAD` goes on naming the old one, which a prune removes);
/// else `origin/main` or `origin/master`, whichever there is.
async fn origins_main(git: &Git, exe: &Path, main: &Path) -> Result<String, Refusal> {
    let head = [
        "symbolic-ref",
        "--quiet",
        "--short",
        "refs/remotes/origin/HEAD",
    ];
    if let Said::Yes(start) = git.ask(exe, main, &head).await?
        && !start.is_empty()
    {
        let commit = format!("{start}^{{commit}}");
        let there = ["rev-parse", "--verify", "--quiet", &commit];
        if git.ask(exe, main, &there).await?.yes() {
            return Ok(start);
        }
    }
    for name in ["main", "master"] {
        if git
            .has(exe, main, &format!("refs/remotes/origin/{name}"))
            .await?
        {
            return Ok(format!("origin/{name}"));
        }
    }
    Err(Refusal::NoMain)
}

/// When the repository last fetched: `FETCH_HEAD`'s time, if it has one with something in
/// it. An empty one is what a fetch that failed leaves, and says nothing of the last that
/// worked.
fn fetched_at(common: &Path) -> Option<moa_core::UtcMs> {
    let meta = fs::metadata(common.join("FETCH_HEAD")).ok()?;
    if meta.len() == 0 {
        return None;
    }
    meta.modified().ok().map(utc_ms)
}

/// Appends `/.claude/worktrees/` to the repository's `info/exclude`, making the folder and
/// the file if need be and keeping what the file has.
fn exclude(common: &Path) -> io::Result<()> {
    let info = common.join("info");
    fs::create_dir_all(&info)?;
    let file = info.join("exclude");
    let had = match fs::read(&file) {
        Ok(had) => had,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e),
    };
    let mut line = String::new();
    if !had.is_empty() && !had.ends_with(b"\n") {
        line.push('\n');
    }
    line.push_str(&format!("/{WORKTREES}/\n"));
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)?
        .write_all(line.as_bytes())
}

type Job = dyn Fn(GitAsk) -> JoinHandle<Result<Made, Refusal>> + Send + Sync;
type Answer = Box<dyn FnOnce(GitDone) + Send>;

/// The daemon's git jobs. Clones share the queue.
#[derive(Clone)]
pub(super) struct Gits {
    job: Arc<Job>,
    queue: Arc<Mutex<Queue>>,
}

#[derive(Default)]
struct Queue {
    running: bool,
    /// The jobs asked for while one ran, oldest first.
    waiting: VecDeque<(GitAsk, Answer)>,
}

impl Gits {
    /// Jobs that run git, found on the daemon's `PATH` as each job starts.
    pub(super) fn real(spawner: Spawner) -> Gits {
        Gits::of(move |ask| {
            tokio::spawn(async move {
                let git = Git {
                    exe: which("git", std::env::var_os("PATH").as_deref()),
                    spawner,
                    fetch_limit: FETCH_LIMIT,
                    add_limit: ADD_LIMIT,
                };
                worktree(&git, &ask).await
            })
        })
    }

    /// Jobs that run `run`, on a blocking thread.
    #[cfg(test)]
    pub(super) fn with(
        run: impl Fn(&GitAsk) -> Result<Made, Refusal> + Send + Sync + 'static,
    ) -> Gits {
        let run = Arc::new(run);
        Gits::of(move |ask| {
            let run = Arc::clone(&run);
            tokio::task::spawn_blocking(move || run(&ask))
        })
    }

    fn of(
        job: impl Fn(GitAsk) -> JoinHandle<Result<Made, Refusal>> + Send + Sync + 'static,
    ) -> Gits {
        Gits {
            job: Arc::new(job),
            queue: Arc::default(),
        }
    }

    /// Runs `ask` off the core's task and hands its answer to `done`. While a job runs,
    /// `ask` waits its turn behind those asked before it. A job that panics is answered
    /// [`COULDNT_RUN`], and the next still runs. Called on the runtime.
    pub(super) fn ask(&self, ask: GitAsk, done: impl FnOnce(GitDone) + Send + 'static) {
        let done: Answer = Box::new(done);
        {
            let mut queue = lock(&self.queue);
            if queue.running {
                queue.waiting.push_back((ask, done));
                return;
            }
            queue.running = true;
        }
        let this = self.clone();
        tokio::spawn(async move {
            let (mut ask, mut done) = (ask, done);
            loop {
                let job = ask.job;
                let result = match (this.job)(ask).await {
                    Ok(result) => result,
                    Err(e) => {
                        let how = if e.is_panic() {
                            "panicked"
                        } else {
                            "was cancelled"
                        };
                        tracing::error!("git job {job} {how}");
                        Err(Refusal::Git(COULDNT_RUN.into()))
                    }
                };
                match &result {
                    Ok(_) => tracing::info!("git job {job} made a worktree"),
                    Err(_) => tracing::info!("git job {job} made nothing"),
                }
                done(GitDone { job, result });
                let mut queue = lock(&this.queue);
                match queue.waiting.pop_front() {
                    Some(next) => (ask, done) = next,
                    None => {
                        queue.running = false;
                        return;
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::Mutex;
    use std::sync::mpsc as std_mpsc;
    use std::time::Instant;

    use moa_core::worktree::{Fetch, GitAsk, GitDone, Made, Refusal};
    use moa_platform::{Spawner, kill_term, lock, pid_alive, which};
    use moa_testkit::{git, git_repo, git_succeeds, wait_for};
    use tempfile::TempDir;
    use tokio::sync::mpsc;
    use tokio::time::timeout;

    use super::*;
    use crate::clock::utc_ms;

    /// A fresh folder under /tmp.
    fn root() -> TempDir {
        tempfile::Builder::new()
            .prefix("moa")
            .tempdir_in("/tmp")
            .unwrap()
    }

    fn real_git() -> PathBuf {
        which("git", std::env::var_os("PATH").as_deref()).expect("git on PATH")
    }

    /// Jobs as the daemon runs them.
    fn git_job() -> Git {
        Git {
            exe: Some(real_git()),
            spawner: Spawner,
            fetch_limit: FETCH_LIMIT,
            add_limit: ADD_LIMIT,
        }
    }

    fn ask(folder: &Path, branch: &str) -> GitAsk {
        GitAsk {
            job: 1,
            folder: folder.to_path_buf(),
            branch: branch.into(),
        }
    }

    async fn made(folder: &Path, branch: &str) -> Made {
        worktree(&git_job(), &ask(folder, branch))
            .await
            .expect("the worktree is made")
    }

    /// A repository, `origin`, and its clone, `main`; both canonical.
    fn cloned(root: &Path) -> (PathBuf, PathBuf) {
        let origin = git_repo(&root.join("origin"));
        git(
            root,
            &["clone", "--quiet", origin.to_str().unwrap(), "main"],
        );
        (origin, fs::canonicalize(root.join("main")).unwrap())
    }

    fn commit_of(dir: &Path, rev: &str) -> String {
        git(dir, &["rev-parse", rev]).trim().to_string()
    }

    /// The canonical paths `git worktree list` lists.
    fn worktrees(main: &Path) -> Vec<PathBuf> {
        git(main, &["worktree", "list", "--porcelain"])
            .lines()
            .filter_map(|l| l.strip_prefix("worktree "))
            .map(|p| fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p)))
            .collect()
    }

    fn branches(main: &Path) -> String {
        git(main, &["for-each-ref", "--format=%(refname)", "refs/heads"])
    }

    #[tokio::test]
    async fn a_worktree_is_made_from_origins_main() {
        let root = root();
        let (_, main) = cloned(root.path());
        let made = made(&main, "toast-width").await;
        let path = main.join(".claude/worktrees/toast-width");
        assert_eq!(
            made,
            Made {
                main: main.clone(),
                path: path.clone(),
                branch: "toast-width".into(),
                base_ref: "origin/main".into(),
                base_commit: commit_of(&main, "origin/main"),
                fetch: Fetch::Fresh,
                but: None,
            }
        );
        assert_eq!(
            git(&path, &["branch", "--show-current"]).trim(),
            "toast-width"
        );
        assert!(
            !git_succeeds(
                &path,
                &["rev-parse", "--abbrev-ref", "toast-width@{upstream}"]
            ),
            "the new branch tracks nothing"
        );
    }

    #[tokio::test]
    async fn the_fetch_brings_origins_newest_commit() {
        let root = root();
        let (origin, main) = cloned(root.path());
        fs::write(origin.join("NEW"), "newer\n").unwrap();
        git(&origin, &["add", "NEW"]);
        git(&origin, &["commit", "--quiet", "-m", "second"]);
        let newest = commit_of(&origin, "HEAD");
        assert_ne!(commit_of(&main, "origin/main"), newest);

        let made = made(&main, "x").await;
        assert_eq!(made.base_commit, newest);
        assert_eq!(commit_of(&made.path, "HEAD"), newest);
    }

    #[tokio::test]
    async fn a_slash_in_the_branch_is_a_dash_in_the_folder() {
        let root = root();
        let (_, main) = cloned(root.path());
        let made = made(&main, "v1/x").await;
        assert_eq!(made.path, main.join(".claude/worktrees/v1-x"));
        assert_eq!(made.branch, "v1/x");
        assert_eq!(
            git(&made.path, &["branch", "--show-current"]).trim(),
            "v1/x"
        );
    }

    #[tokio::test]
    async fn no_remote_starts_from_the_main_checkouts_branch() {
        let root = root();
        let main = git_repo(&root.path().join("main"));
        let made = made(&main, "x").await;
        assert_eq!(made.fetch, Fetch::NoRemote);
        assert_eq!(made.base_ref, "main");
        assert_eq!(made.base_commit, commit_of(&main, "main"));
    }

    #[tokio::test]
    async fn a_fetch_that_fails_uses_what_git_has() {
        let root = root();
        let (origin, main) = cloned(root.path());
        let gone = root.path().join("gone");
        let set_url = |to: &Path| {
            git(
                &main,
                &["remote", "set-url", "origin", to.to_str().unwrap()],
            )
        };
        set_url(&gone);
        let before = commit_of(&main, "origin/main");

        // A clone writes no FETCH_HEAD, and git makes it, empty, when the fetch fails.
        let made = made(&main, "a").await;
        assert_eq!(made.fetch, Fetch::Stale { last: None });
        assert_eq!(made.base_ref, "origin/main");
        assert_eq!(made.base_commit, before);
        assert_eq!(commit_of(&made.path, "HEAD"), before);

        // After a fetch that worked, `last` is when it wrote FETCH_HEAD.
        set_url(&origin);
        assert_eq!(made_fetch(&main, "b").await, Fetch::Fresh);
        let fetch_head = main.join(".git/FETCH_HEAD");
        let at = utc_ms(fs::metadata(&fetch_head).unwrap().modified().unwrap());
        set_url(&gone);
        assert_eq!(
            made_fetch(&main, "c").await,
            Fetch::Stale { last: Some(at) }
        );
        // That failed fetch emptied FETCH_HEAD: it no longer says when git last fetched.
        assert_eq!(fs::metadata(&fetch_head).unwrap().len(), 0);
        assert_eq!(made_fetch(&main, "d").await, Fetch::Stale { last: None });
    }

    /// Origin renamed its main branch and the old one was pruned: `origin/HEAD` still names
    /// it. The worktree starts from the `origin/main` that is there.
    #[tokio::test]
    async fn an_origin_head_naming_a_branch_that_is_gone_is_passed_over() {
        let root = root();
        let (_, main) = cloned(root.path());
        git(
            &main,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/trunk",
            ],
        );
        let made = made(&main, "x").await;
        assert_eq!(made.base_ref, "origin/main");
        assert_eq!(made.base_commit, commit_of(&main, "origin/main"));
    }

    async fn made_fetch(main: &Path, branch: &str) -> Fetch {
        made(main, branch).await.fetch
    }

    /// A shell line that runs `sleep` in a child of its own (not `exec`ed: the case that
    /// leaves an orphan unless the kill reaches the whole group), which writes its pid to
    /// `pid_file` first.
    fn sleeping_child(pid_file: &Path) -> String {
        format!(
            "/bin/sh -c 'echo $$ > \"$0\"; exec sleep 30' '{}'",
            pid_file.display()
        )
    }

    /// The pid a sleeping child wrote: it started. The shell makes the file before it writes
    /// to it, so an empty one is read again for a while.
    fn sleeper_pid(pid_file: &Path) -> u32 {
        assert!(pid_file.exists(), "the sleeping child started");
        let read = || fs::read_to_string(pid_file).ok()?.trim().parse().ok();
        wait_for(Duration::from_secs(2), read).expect("the sleeping child wrote its pid")
    }

    /// The sleeping child started, and is gone now. A zombie counts as alive.
    fn the_sleeper_is_gone(pid_file: &Path, started: Instant) {
        let pid = sleeper_pid(pid_file);
        println!(
            "the sleeping child started, and the job took {:?}",
            started.elapsed()
        );
        let gone = wait_for(Duration::from_secs(5), || (!pid_alive(pid)).then_some(()));
        assert!(gone.is_some(), "the sleeping child is still there");
    }

    /// An executable script at `path`.
    fn script(path: &Path, text: &str) {
        fs::write(path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// The fetch sleeps, in a child of git's own (as ssh would wait on a prompt): the job is
    /// cut at the limit, and the child goes with git.
    #[tokio::test]
    async fn a_fetch_that_hangs_is_cut_at_the_limit() {
        let root = root();
        let (_, main) = cloned(root.path());
        let sleeper = root.path().join("sleeper");
        let fake = root.path().join("git");
        let text = format!(
            "#!/bin/sh\n\
             if [ \"$3\" = fetch ]; then\n\
             \x20 {}\n\
             \x20 exit 1\n\
             fi\n\
             exec '{}' \"$@\"\n",
            sleeping_child(&sleeper),
            real_git().display()
        );
        script(&fake, &text);
        let git = Git {
            exe: Some(fake),
            fetch_limit: Duration::from_secs(1),
            ..git_job()
        };

        let started = Instant::now();
        let made = worktree(&git, &ask(&main, "hung"))
            .await
            .expect("the worktree is made");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(made.fetch, Fetch::Stale { last: None });
        assert_eq!(made.base_commit, commit_of(&main, "origin/main"));
        the_sleeper_is_gone(&sleeper, started);
    }

    /// A repository whose `post-checkout` hook is `body`. The hooks folder is named in the
    /// repository's own config, so a global `core.hooksPath` can't stand in for it.
    fn with_hook(root: &Path, body: &str) -> PathBuf {
        let main = git_repo(&root.join("main"));
        let hooks = main.join(".git/hooks");
        fs::create_dir_all(&hooks).unwrap();
        script(
            &hooks.join("post-checkout"),
            &format!("#!/bin/sh\n{body}\n"),
        );
        git(
            &main,
            &["config", "core.hooksPath", hooks.to_str().unwrap()],
        );
        main
    }

    #[tokio::test]
    async fn a_failing_post_checkout_hook_still_names_the_worktree() {
        let root = root();
        let main = with_hook(root.path(), "echo 'the hook says no' >&2\nexit 1");
        let made = made(&main, "hooked").await;
        assert_eq!(made.but, Some(Refusal::Git("the hook says no".into())));
        assert_eq!(made.path, main.join(".claude/worktrees/hooked"));
        assert_eq!(worktrees(&main), [main.clone(), made.path.clone()]);
        assert_eq!(
            git(&made.path, &["branch", "--show-current"]).trim(),
            "hooked"
        );
    }

    #[tokio::test]
    async fn a_hook_that_hangs_is_cut_and_the_worktree_is_named() {
        let root = root();
        let sleeper = root.path().join("sleeper");
        let main = with_hook(
            root.path(),
            &format!("{}\nexit 0", sleeping_child(&sleeper)),
        );
        // Long enough for the calls before the add, the checkout and the hook's start, on a
        // busy machine too; the hook sleeps far longer.
        let git = Git {
            add_limit: Duration::from_secs(2),
            ..git_job()
        };

        let started = Instant::now();
        let made = worktree(&git, &ask(&main, "hung"))
            .await
            .expect("the worktree is made");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(made.but, Some(Refusal::Slow));
        assert_eq!(worktrees(&main), [main.clone(), made.path.clone()]);
        the_sleeper_is_gone(&sleeper, started);
    }

    /// A hook that starts a child in the background and exits 0: git ends at once, but the
    /// child holds git's stderr. The job is answered when git exits, and the child, started by
    /// the repository's own hook from a git that ended by itself, is left running.
    #[tokio::test]
    async fn a_hook_that_leaves_a_child_behind_isnt_called_slow() {
        let root = root();
        let sleeper = root.path().join("sleeper");
        let body = format!("sleep 30 &\necho $! > '{}'\nexit 0", sleeper.display());
        let main = with_hook(root.path(), &body);

        let started = Instant::now();
        let made = made(&main, "busy").await;
        let took = started.elapsed();
        let pid = sleeper_pid(&sleeper);
        let left = pid_alive(pid);
        kill_term(pid);
        assert!(took < Duration::from_secs(5), "{took:?}");
        assert_eq!(made.but, None);
        assert_eq!(worktrees(&main), [main.clone(), made.path.clone()]);
        assert!(left, "the hook's child is left running");
        let gone = wait_for(Duration::from_secs(5), || (!pid_alive(pid)).then_some(()));
        assert!(gone.is_some(), "the test's own sleeper is stopped");
    }

    /// `.claude` is a file: git can't make the folder. Whether it left the branch it made
    /// first, the answer says.
    #[tokio::test]
    async fn a_branch_left_behind_is_named() {
        let root = root();
        let main = git_repo(&root.path().join("main"));
        fs::write(main.join(".claude"), "not a folder\n").unwrap();
        let result = worktree(&git_job(), &ask(&main, "left")).await;
        println!("with .claude a file: {result:?}");
        let there = git_succeeds(
            &main,
            &["show-ref", "--verify", "--quiet", "refs/heads/left"],
        );
        match &result {
            Err(Refusal::BranchLeft(branch, why)) => {
                assert!(there, "the branch named is there");
                assert_eq!(branch, "left");
                assert!(matches!(**why, Refusal::Git(_)), "{why:?}");
            }
            Err(Refusal::Git(_)) => assert!(!there, "no branch is left unnamed"),
            other => panic!("an answer it can't be: {other:?}"),
        }
        assert_eq!(worktrees(&main), std::slice::from_ref(&main));
    }

    #[tokio::test]
    async fn a_taken_branch_a_remote_branch_and_a_taken_folder_are_refused() {
        let root = root();
        let (origin, main) = cloned(root.path());
        git(&main, &["branch", "mine"]);
        git(&origin, &["branch", "theirs"]);
        let here = main.join(".claude/worktrees/here");
        fs::create_dir_all(&here).unwrap();
        let before = branches(&main);
        for (branch, refused) in [
            ("mine", Refusal::BranchTaken("mine".into())),
            ("theirs", Refusal::RemoteTaken("theirs".into())),
            ("here", Refusal::FolderTaken(here.clone())),
        ] {
            assert_eq!(
                worktree(&git_job(), &ask(&main, branch)).await,
                Err(refused)
            );
            assert_eq!(worktrees(&main), std::slice::from_ref(&main), "{branch}");
            assert_eq!(branches(&main), before, "{branch}");
        }
    }

    /// `show-ref` answering neither 0 (there) nor 1 (not there), on the local check and on the
    /// remote one: the job is refused with git's word, and nothing is made. Git itself answers
    /// 1 even for a ref file it can't read, so a stand-in for git fails the one call.
    #[tokio::test]
    async fn a_ref_check_that_errs_is_refused_not_taken_as_absent() {
        let root = root();
        let (_, main) = cloned(root.path());
        let before = branches(&main);
        for (i, full) in ["refs/heads/sick", "refs/remotes/origin/sick"]
            .into_iter()
            .enumerate()
        {
            let fake = root.path().join(format!("git{i}"));
            let text = format!(
                "#!/bin/sh\n\
                 if [ \"$3\" = show-ref ] && [ \"$6\" = '{full}' ]; then\n\
                 \x20 echo 'fatal: the refs are sick' >&2\n\
                 \x20 exit 128\n\
                 fi\n\
                 exec '{}' \"$@\"\n",
                real_git().display()
            );
            script(&fake, &text);
            let git = Git {
                exe: Some(fake),
                ..git_job()
            };
            assert_eq!(
                worktree(&git, &ask(&main, "sick")).await,
                Err(Refusal::Git("fatal: the refs are sick".into())),
                "{full}"
            );
            assert_eq!(worktrees(&main), std::slice::from_ref(&main), "{full}");
            assert_eq!(branches(&main), before, "{full}");
        }
    }

    #[tokio::test]
    async fn asked_from_inside_a_worktree_it_goes_beside_it() {
        let root = root();
        let (_, main) = cloned(root.path());
        let first = made(&main, "first").await;
        assert_eq!(first.path, main.join(".claude/worktrees/first"));
        let second = made(&first.path, "second").await;
        assert_eq!(second.main, main);
        assert_eq!(second.path, main.join(".claude/worktrees/second"));
    }

    #[tokio::test]
    async fn asked_from_a_subfolder_it_goes_under_the_repository() {
        let root = root();
        let (_, main) = cloned(root.path());
        let sub = main.join("packages/a");
        fs::create_dir_all(&sub).unwrap();
        let made = made(&sub, "sub").await;
        assert_eq!(made.main, main);
        assert_eq!(made.path, main.join(".claude/worktrees/sub"));
    }

    #[tokio::test]
    async fn the_folder_is_ignored_locally_once() {
        let root = root();
        // What the file has is kept, its last line ended.
        let main = git_repo(&root.path().join("main"));
        let exclude = main.join(".git/info/exclude");
        fs::write(&exclude, "*.log").unwrap();
        made(&main, "one").await;
        made(&main, "two").await;
        assert_eq!(
            fs::read_to_string(&exclude).unwrap(),
            "*.log\n/.claude/worktrees/\n"
        );
        assert_eq!(git(&main, &["status", "--porcelain"]), "");
        assert!(!main.join(".gitignore").exists());

        // No `info` folder: it is made.
        let bare_info = git_repo(&root.path().join("no-info"));
        fs::remove_dir_all(bare_info.join(".git/info")).unwrap();
        made(&bare_info, "one").await;
        assert_eq!(
            fs::read_to_string(bare_info.join(".git/info/exclude")).unwrap(),
            "/.claude/worktrees/\n"
        );
        assert_eq!(git(&bare_info, &["status", "--porcelain"]), "");

        // Already ignored by the repository: `info/exclude` isn't touched.
        let covered = git_repo(&root.path().join("covered"));
        fs::write(covered.join(".gitignore"), ".claude/\n").unwrap();
        git(&covered, &["add", ".gitignore"]);
        git(&covered, &["commit", "--quiet", "-m", "ignore"]);
        let exclude = covered.join(".git/info/exclude");
        let before = fs::read(&exclude).ok();
        made(&covered, "one").await;
        assert_eq!(fs::read(&exclude).ok(), before);
        assert_eq!(git(&covered, &["status", "--porcelain"]), "");
    }

    #[tokio::test]
    async fn not_a_repository_a_bare_one_and_no_git() {
        let root = root();
        let plain = root.path().join("plain");
        fs::create_dir(&plain).unwrap();
        let plain = fs::canonicalize(plain).unwrap();
        assert_eq!(
            worktree(&git_job(), &ask(&plain, "x")).await,
            Err(Refusal::NotARepo(plain.clone()))
        );

        git(root.path(), &["init", "--quiet", "--bare", "bare.git"]);
        let bare = fs::canonicalize(root.path().join("bare.git")).unwrap();
        assert_eq!(
            worktree(&git_job(), &ask(&bare, "x")).await,
            Err(Refusal::Bare(bare.clone()))
        );

        let none = Git {
            exe: None,
            ..git_job()
        };
        assert_eq!(
            worktree(&none, &ask(&plain, "x")).await,
            Err(Refusal::NoGit)
        );
    }

    #[tokio::test]
    async fn nothing_else_changes() {
        let root = root();
        let (_, main) = cloned(root.path());
        fs::write(main.join("README"), "changed, not committed\n").unwrap();
        fs::write(main.join("scratch"), "untracked\n").unwrap();
        let seen = || {
            (
                commit_of(&main, "HEAD"),
                git(&main, &["branch", "--show-current"]),
                git(&main, &["status", "--porcelain"]),
            )
        };
        let before = seen();
        made(&main, "x").await;
        assert_eq!(seen(), before);
    }

    /// On a disk that ignores case, `refs/heads/fix` may be `Fix`'s file: whatever git does,
    /// the answer says what is there.
    #[tokio::test]
    async fn a_branch_differing_only_by_case() {
        let root = root();
        let main = git_repo(&root.path().join("main"));
        git(&main, &["branch", "Fix"]);
        let result = worktree(&git_job(), &ask(&main, "fix")).await;
        println!("asking for fix with Fix there: {result:?}");
        let listed = worktrees(&main);
        match &result {
            Ok(made) => {
                assert_eq!(made.branch, "fix");
                assert_eq!(listed, [main.clone(), made.path.clone()]);
            }
            Err(Refusal::BranchTaken(_) | Refusal::FolderTaken(_) | Refusal::Git(_)) => {
                assert_eq!(listed, std::slice::from_ref(&main));
            }
            Err(other) => panic!("an answer it can't be: {other:?}"),
        }
    }

    #[tokio::test]
    async fn the_longest_allowed_name_is_made() {
        let root = root();
        let main = git_repo(&root.path().join("main"));
        let branch = "a".repeat(250);
        let made = made(&main, &branch).await;
        assert_eq!(made.path, main.join(".claude/worktrees").join(&branch));
        assert!(git_succeeds(
            &main,
            &[
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch}")
            ]
        ));
        assert_eq!(worktrees(&main), [main.clone(), made.path.clone()]);
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Event {
        Started(u64),
        Done(GitDone),
    }

    /// Jobs that say when each starts, then wait for a go (job 666 panics instead), and are
    /// refused with their branch as taken.
    fn gated() -> (
        Gits,
        mpsc::UnboundedSender<Event>,
        mpsc::UnboundedReceiver<Event>,
        std_mpsc::Sender<()>,
    ) {
        let (events, heard) = mpsc::unbounded_channel();
        let (go, gate) = std_mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let said = events.clone();
        let gits = Gits::with(move |ask| {
            let _ = said.send(Event::Started(ask.job));
            assert_ne!(ask.job, 666, "the job panics");
            lock(&gate).recv().expect("a go");
            Err(Refusal::BranchTaken(ask.branch.clone()))
        });
        (gits, events, heard, go)
    }

    fn ask_job(gits: &Gits, events: &mpsc::UnboundedSender<Event>, job: u64) {
        let events = events.clone();
        let ask = GitAsk {
            job,
            folder: PathBuf::from("/w"),
            branch: format!("b{job}"),
        };
        gits.ask(ask, move |done| {
            let _ = events.send(Event::Done(done));
        });
    }

    async fn next(heard: &mut mpsc::UnboundedReceiver<Event>) -> Event {
        timeout(Duration::from_secs(10), heard.recv())
            .await
            .expect("an event in time")
            .expect("the channel stays")
    }

    /// Nothing more within a while.
    async fn quiet(heard: &mut mpsc::UnboundedReceiver<Event>) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(heard.try_recv().ok(), None);
    }

    fn done(job: u64) -> Event {
        Event::Done(GitDone {
            job,
            result: Err(Refusal::BranchTaken(format!("b{job}"))),
        })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn jobs_run_one_at_a_time_in_order_and_none_is_dropped() {
        let (gits, events, mut heard, go) = gated();
        ask_job(&gits, &events, 1);
        assert_eq!(next(&mut heard).await, Event::Started(1));
        // Two asks while job 1 runs: neither starts, and both wait their turn.
        ask_job(&gits, &events, 2);
        ask_job(&gits, &events, 3);
        quiet(&mut heard).await;

        for job in 1..=3 {
            go.send(()).unwrap();
            assert_eq!(next(&mut heard).await, done(job));
            if job < 3 {
                assert_eq!(next(&mut heard).await, Event::Started(job + 1));
                quiet(&mut heard).await;
            }
        }
        quiet(&mut heard).await;

        // Idle again: the next ask runs at once.
        ask_job(&gits, &events, 4);
        assert_eq!(next(&mut heard).await, Event::Started(4));
        go.send(()).unwrap();
        assert_eq!(next(&mut heard).await, done(4));
        quiet(&mut heard).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_job_that_panics_answers_and_the_next_still_runs() {
        let (gits, events, mut heard, go) = gated();
        ask_job(&gits, &events, 666);
        ask_job(&gits, &events, 2);
        assert_eq!(next(&mut heard).await, Event::Started(666));
        assert_eq!(
            next(&mut heard).await,
            Event::Done(GitDone {
                job: 666,
                result: Err(Refusal::Git("git couldn't be run".into())),
            })
        );
        assert_eq!(next(&mut heard).await, Event::Started(2));
        go.send(()).unwrap();
        assert_eq!(next(&mut heard).await, done(2));
        quiet(&mut heard).await;
    }
}
