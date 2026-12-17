//! A worktree session's rules and words: how a typed name becomes a branch and a folder, the
//! data a git job passes between the daemon and the core, and moa's exact answers. No IO: the
//! caller supplies `is_dir` and `canonical`.

use crate::ops::term::with_tilde;
use crate::route::deepest_under;
use crate::time::{self, UtcMs};
use std::path::{Path, PathBuf};

/// Where, under a repository's main checkout, moa puts its worktrees.
pub const WORKTREES: &str = ".claude/worktrees";

/// What a git job is asked to make: the job's id, the folder asked from, and the branch.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct GitAsk {
    pub job: u64,
    pub folder: PathBuf,
    pub branch: String,
}

/// How the fetch before the new branch went.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Fetch {
    Fresh,
    /// The fetch failed; `last` is when `FETCH_HEAD` was last written, if ever.
    Stale {
        last: Option<UtcMs>,
    },
    NoRemote,
}

/// A worktree that exists, as git made it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Made {
    pub main: PathBuf,
    pub path: PathBuf,
    pub branch: String,
    pub base_ref: String,
    pub base_commit: String,
    pub fetch: Fetch,
    /// The worktree was made, but git complained (a failing or slow checkout hook).
    pub but: Option<Refusal>,
}

/// Why no worktree was made.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Refusal {
    NotARepo(PathBuf),
    Bare(PathBuf),
    BranchTaken(String),
    RemoteTaken(String),
    FolderTaken(PathBuf),
    NoMain,
    NoGit,
    /// Git's first line of stderr, for anything else.
    Git(String),
    /// `git worktree add` passed its limit and was stopped.
    Slow,
    /// No worktree, but git made the branch before it failed (the reason): it is left there.
    BranchLeft(String, Box<Refusal>),
}

/// A git job's answer.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct GitDone {
    pub job: u64,
    pub result: Result<Made, Refusal>,
}

/// The branch a typed name gives: trimmed, each space written `-`, at most 250 bytes; or why
/// it can't be one.
pub fn branch_name(typed: &str) -> Result<String, String> {
    let name = typed.trim().replace(' ', "-");
    if name.is_empty() {
        return Err("a worktree needs a name".into());
    }
    let bad = if name.chars().any(char::is_control) {
        Some("^?")
    } else {
        ["~", "^", ":", "?", "*", "[", "\\", "..", "//", "@{"]
            .into_iter()
            .find(|b| name.contains(b))
    };
    if let Some(bad) = bad {
        return Err(format!("a branch name can't have '{bad}' in it"));
    }
    let bad_part = |p: &str| p.starts_with('.') || p.ends_with(".lock");
    if name.starts_with(['-', '/', '.'])
        || name.ends_with(['/', '.'])
        || name.split('/').any(bad_part)
        || name == "@"
        || name == "HEAD"
    {
        return Err(format!("'{name}' can't be a branch name"));
    }
    // A file name has at most 255 bytes, and git writes `<branch>.lock` first. `git worktree
    // add -b` makes the branch before the folder: a name whose folder can't be made would
    // leave its branch behind.
    if name.len() > 250 {
        return Err("a worktree's name can be at most 250 bytes".into());
    }
    Ok(name)
}

/// The folder name for a branch: each `/` written `-`.
pub fn dir_name(branch: &str) -> String {
    branch.replace('/', "-")
}

/// Where a branch's worktree goes: always under the main checkout.
pub fn worktree_dir(main: &Path, branch: &str) -> PathBuf {
    main.join(WORKTREES).join(dir_name(branch))
}

/// The folder a session opens in: the project's own folder inside the new worktree when the
/// project is inside the main checkout (and not in a worktree of moa's) and that folder exists
/// there; else the worktree.
pub fn session_dir(
    main: &Path,
    worktree: &Path,
    project: &Path,
    is_dir: impl Fn(&Path) -> bool,
) -> PathBuf {
    let Ok(rel) = project.strip_prefix(main) else {
        return worktree.to_path_buf();
    };
    if rel.as_os_str().is_empty() || rel.starts_with(WORKTREES) {
        return worktree.to_path_buf();
    }
    let same = worktree.join(rel);
    if is_dir(&same) {
        same
    } else {
        worktree.to_path_buf()
    }
}

/// The folder a path inside one of a repository's worktrees stands for in its main
/// checkout: `<main>/.claude/worktrees/<dir>/<rest>` is `<main>/<rest>`, by whole components,
/// at the first worktree folder from the root. Any other path is itself.
pub fn in_main(path: &Path) -> PathBuf {
    let parts: Vec<_> = path.components().collect();
    let marker: Vec<_> = Path::new(WORKTREES).components().collect();
    let at = (0..parts.len())
        .find(|&i| parts.len() > i + marker.len() && parts[i..i + marker.len()] == marker[..]);
    match at {
        Some(i) => parts[..i]
            .iter()
            .chain(&parts[i + marker.len() + 1..])
            .collect(),
        None => path.to_path_buf(),
    }
}

/// The main checkout of the repository `folder` is in, as far as the core can tell: the
/// nearest folder at or above it that holds a `.git` folder. A main checkout's `.git` is a
/// folder; a worktree's (or a submodule's) is a file, and is passed over: a folder in one of
/// moa's worktrees is taken [`in_main`] first. `None` when there is no such folder.
pub fn main_checkout(folder: &Path, is_dir: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    folder
        .ancestors()
        .find(|d| is_dir(&d.join(".git")))
        .map(Path::to_path_buf)
}

/// The project of a folder, among `projects` (each with a folder; the oldest first): the
/// deepest one the folder itself is under, when that project's own folder is inside one of a
/// repository's worktrees (a project registered at a worktree); otherwise the deepest one
/// that the same folder in the main checkout ([`in_main`]) is under. "Deepest" is
/// [`deepest_under`]'s. `worktree.new` and the new-worktree popup both ask this.
pub fn project_of<T: Clone>(projects: &[(T, &Path)], folder: &Path) -> Option<T> {
    let own = deepest_under(projects.iter().map(|(t, f)| ((t, *f), *f)), folder);
    if let Some((t, f)) = own
        && in_main(f) != f
    {
        return Some(t.clone());
    }
    deepest_under(projects.iter().map(|(t, f)| (t, *f)), &in_main(folder)).cloned()
}

fn shown(path: &Path, home: &Path, canonical: fn(&Path) -> PathBuf) -> String {
    with_tilde(&path.display().to_string(), home, canonical)
}

impl Refusal {
    /// moa's answer for this refusal.
    pub fn text(&self, home: &Path, canonical: fn(&Path) -> PathBuf) -> String {
        match self {
            Refusal::NotARepo(p) => format!("{} isn't a git repository", shown(p, home, canonical)),
            Refusal::Bare(p) => format!(
                "{} is a bare repository; moa needs a checkout",
                shown(p, home, canonical)
            ),
            Refusal::BranchTaken(b) => format!("the branch {b} already exists"),
            Refusal::RemoteTaken(b) => format!("origin already has a branch {b}"),
            Refusal::FolderTaken(p) => format!("{} already exists", shown(p, home, canonical)),
            Refusal::NoMain => {
                "can't tell origin's main branch; run: git remote set-head origin --auto".into()
            }
            Refusal::NoGit => "can't find git".into(),
            Refusal::Git(line) => format!("git said: {line}"),
            Refusal::Slow => "git took too long and was stopped".into(),
            Refusal::BranchLeft(branch, why) => format!(
                "{} · the branch {branch} was created and is still there",
                why.text(home, canonical)
            ),
        }
    }
}

/// moa's answer for a worktree that was made, before the launch's own text.
pub fn said(made: &Made, now: UtcMs, home: &Path, canonical: fn(&Path) -> PathBuf) -> String {
    let mut s = format!(
        "worktree {} created from {} at {}",
        made.branch,
        made.base_ref,
        shown(&made.path, home, canonical)
    );
    for (join, words) in after_folder(made, now, home, canonical) {
        s.push_str(join);
        s.push_str(&words);
    }
    s
}

/// What [`said`] adds after the worktree's folder, as a sentence of its own; `None` when it
/// adds nothing.
pub fn note(
    made: &Made,
    now: UtcMs,
    home: &Path,
    canonical: fn(&Path) -> PathBuf,
) -> Option<String> {
    let mut parts = after_folder(made, now, home, canonical).into_iter();
    let (_, first) = parts.next()?;
    Some(parts.fold(first, |mut s, (join, words)| {
        s.push_str(join);
        s.push_str(&words);
        s
    }))
}

/// The words [`said`] adds after the folder, each with what joins it to what comes before:
/// how the fetch went when it failed, then git's complaint.
fn after_folder(
    made: &Made,
    now: UtcMs,
    home: &Path,
    canonical: fn(&Path) -> PathBuf,
) -> Vec<(&'static str, String)> {
    let mut parts = Vec::new();
    match &made.fetch {
        Fetch::Fresh | Fetch::NoRemote => {}
        Fetch::Stale { last: Some(at) } => parts.push((
            " ",
            format!("as of {} ago: fetch failed", time::age(Some(*at), now)),
        )),
        Fetch::Stale { last: None } => parts.push((", ", "never fetched: fetch failed".into())),
    }
    if let Some(but) = &made.but {
        parts.push((" · ", format!("but {}", but.text(home, canonical))));
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(p: &Path) -> PathBuf {
        p.to_path_buf()
    }

    fn made(fetch: Fetch) -> Made {
        Made {
            main: "/home/u/code/app".into(),
            path: "/home/u/code/app/.claude/worktrees/x".into(),
            branch: "x".into(),
            base_ref: "origin/main".into(),
            base_commit: "abc".into(),
            fetch,
            but: None,
        }
    }

    #[test]
    fn names_that_work() {
        let long = "a".repeat(200);
        for (typed, want) in [
            ("toast-width", "toast-width"),
            (" toast width ", "toast-width"),
            ("v1/toast width", "v1/toast-width"),
            ("設計", "設計"),
            (long.as_str(), long.as_str()),
        ] {
            assert_eq!(branch_name(typed), Ok(want.to_string()), "{typed}");
        }
    }

    #[test]
    fn an_empty_name_is_refused() {
        for typed in ["", "   "] {
            assert_eq!(branch_name(typed), Err("a worktree needs a name".into()));
        }
    }

    #[test]
    fn a_name_with_a_forbidden_thing_says_which() {
        for (typed, bad) in [
            ("a..b", ".."),
            ("a~b", "~"),
            ("a^b", "^"),
            ("a:b", ":"),
            ("a?b", "?"),
            ("a*b", "*"),
            ("a[b", "["),
            ("a\\b", "\\"),
            ("a//b", "//"),
            ("a@{b", "@{"),
            ("a\u{7}b", "^?"),
        ] {
            assert_eq!(
                branch_name(typed),
                Err(format!("a branch name can't have '{bad}' in it")),
                "{typed:?}"
            );
        }
    }

    #[test]
    fn the_first_forbidden_thing_is_by_list_order() {
        assert_eq!(
            branch_name("a..b~c"),
            Err("a branch name can't have '~' in it".into())
        );
    }

    #[test]
    fn names_that_cannot_be_branches() {
        for typed in [
            "-x", "/x", ".x", "x/", "x.", "x.lock", "a/.b", "a.lock/b", "@", "HEAD",
        ] {
            assert_eq!(
                branch_name(typed),
                Err(format!("'{typed}' can't be a branch name")),
                "{typed}"
            );
        }
    }

    #[test]
    fn the_answer_quotes_the_converted_name() {
        assert_eq!(
            branch_name(" -a b"),
            Err("'-a-b' can't be a branch name".into())
        );
    }

    #[test]
    fn a_name_is_at_most_250_bytes() {
        let longest = "a".repeat(250);
        assert_eq!(branch_name(&longest), Ok(longest.clone()));
        let too_long = "a worktree's name can be at most 250 bytes";
        assert_eq!(branch_name(&"a".repeat(251)), Err(too_long.into()));
        // 200 characters of three bytes each.
        let cjk = "設".repeat(200);
        assert_eq!(cjk.len(), 600);
        assert_eq!(branch_name(&cjk), Err(too_long.into()));
    }

    #[test]
    fn folder_names() {
        assert_eq!(dir_name("v1/a/b"), "v1-a-b");
        assert_eq!(
            worktree_dir(Path::new("/r"), "v1/x"),
            PathBuf::from("/r/.claude/worktrees/v1-x")
        );
    }

    #[test]
    fn the_session_opens_in_the_same_subfolder_when_there_is_one() {
        let main = Path::new("/r");
        let wt = Path::new("/r/.claude/worktrees/x");
        let there = |p: &Path| p == Path::new("/r/.claude/worktrees/x/packages/a");
        let dir = |project: &str, is_dir: &dyn Fn(&Path) -> bool| {
            session_dir(main, wt, Path::new(project), is_dir)
        };
        assert_eq!(dir("/r", &|_| true), wt);
        assert_eq!(dir("/r/packages/a", &there), wt.join("packages/a"));
        assert_eq!(dir("/r/packages/a", &|_| false), wt);
        assert_eq!(dir("/r/.claude/worktrees/old", &|_| true), wt);
        assert_eq!(dir("/elsewhere", &|_| true), wt);
    }

    #[test]
    fn a_folder_in_a_worktree_is_the_same_folder_in_the_main_checkout() {
        let m = Path::new("/r");
        assert_eq!(in_main(&m.join(".claude/worktrees/y")), m);
        assert_eq!(
            in_main(&m.join(".claude/worktrees/y/packages/a")),
            m.join("packages/a")
        );
        assert_eq!(in_main(&m.join("packages/a")), m.join("packages/a"));
        assert_eq!(
            in_main(&m.join(".claude/worktrees")),
            m.join(".claude/worktrees")
        );
        assert_eq!(
            in_main(&m.join(".claude/other/y")),
            m.join(".claude/other/y")
        );
        // Whole components only, and the first worktree from the root.
        assert_eq!(
            in_main(Path::new("/r/x.claude/worktrees/y")),
            Path::new("/r/x.claude/worktrees/y")
        );
        assert_eq!(
            in_main(Path::new("/r/.claude/worktrees/y/.claude/worktrees/z/a")),
            Path::new("/r/.claude/worktrees/z/a")
        );
    }

    #[test]
    fn the_main_checkout_is_the_nearest_folder_with_a_git_folder() {
        let git_in = |dirs: &'static [&'static str]| {
            move |p: &Path| dirs.iter().any(|d| p == Path::new(d).join(".git"))
        };
        let found = |folder: &str, dirs: &'static [&'static str]| {
            main_checkout(Path::new(folder), git_in(dirs))
        };
        // At the folder itself, and above it.
        assert_eq!(found("/r", &["/r"]), Some(PathBuf::from("/r")));
        assert_eq!(found("/r/packages/a", &["/r"]), Some(PathBuf::from("/r")));
        // The nearest one: a repository inside another.
        assert_eq!(
            found("/r/vendor/lib/src", &["/r", "/r/vendor/lib"]),
            Some(PathBuf::from("/r/vendor/lib"))
        );
        // None at or above it.
        assert_eq!(found("/r/packages/a", &["/r/packages/b"]), None);
        assert_eq!(found("/r", &[]), None);
        // A `.git` that isn't a folder (`/r/sub/.git`, a file: `is_dir` says no) is passed
        // over.
        let only_r = |p: &Path| p == Path::new("/r/.git");
        assert_eq!(
            main_checkout(Path::new("/r/sub/src"), only_r),
            Some(PathBuf::from("/r"))
        );
    }

    #[test]
    fn the_project_of_a_folder_in_a_worktree() {
        let mono = Path::new("/r");
        let projects = [
            (1, mono),
            (2, Path::new("/r/packages/a")),
            (3, Path::new("/r/.claude/worktrees/z")),
        ];
        let of = |p: &str| project_of(&projects, Path::new(p));
        assert_eq!(of("/r/src"), Some(1));
        assert_eq!(of("/r/packages/a/src"), Some(2));
        // The same folder in the main checkout.
        assert_eq!(of("/r/.claude/worktrees/y/packages/a"), Some(2));
        assert_eq!(of("/r/.claude/worktrees/y"), Some(1));
        // A project registered at a worktree is that worktree's.
        assert_eq!(of("/r/.claude/worktrees/z"), Some(3));
        assert_eq!(of("/r/.claude/worktrees/z/packages/a"), Some(3));
        assert_eq!(of("/elsewhere"), None);
    }

    #[test]
    fn the_note_is_what_said_adds_after_the_folder() {
        let home = Path::new("/home/u");
        let now = UtcMs(10 * 86_400_000);
        let three_days = UtcMs(now.0 - 3 * 86_400_000);
        let husky = Refusal::Git("husky - command not found".into());
        let note = |fetch, but| {
            let made = Made { but, ..made(fetch) };
            note(&made, now, home, same)
        };
        assert_eq!(note(Fetch::Fresh, None), None);
        assert_eq!(note(Fetch::NoRemote, None), None);
        assert_eq!(
            note(
                Fetch::Stale {
                    last: Some(three_days)
                },
                None
            )
            .as_deref(),
            Some("as of 3d ago: fetch failed")
        );
        assert_eq!(
            note(Fetch::Stale { last: None }, None).as_deref(),
            Some("never fetched: fetch failed")
        );
        assert_eq!(
            note(Fetch::Fresh, Some(husky.clone())).as_deref(),
            Some("but git said: husky - command not found")
        );
        assert_eq!(
            note(
                Fetch::Stale {
                    last: Some(three_days)
                },
                Some(husky)
            )
            .as_deref(),
            Some("as of 3d ago: fetch failed · but git said: husky - command not found")
        );
    }

    #[test]
    fn refusals_in_words() {
        let home = Path::new("/home/u");
        let t = |r: Refusal| r.text(home, same);
        assert_eq!(
            t(Refusal::NotARepo("/home/u/code".into())),
            "~/code isn't a git repository"
        );
        assert_eq!(
            t(Refusal::Bare("/home/u/code".into())),
            "~/code is a bare repository; moa needs a checkout"
        );
        assert_eq!(
            t(Refusal::BranchTaken("x".into())),
            "the branch x already exists"
        );
        assert_eq!(
            t(Refusal::RemoteTaken("x".into())),
            "origin already has a branch x"
        );
        assert_eq!(
            t(Refusal::FolderTaken("/home/u/code/w".into())),
            "~/code/w already exists"
        );
        assert_eq!(
            t(Refusal::NoMain),
            "can't tell origin's main branch; run: git remote set-head origin --auto"
        );
        assert_eq!(t(Refusal::NoGit), "can't find git");
        assert_eq!(t(Refusal::Git("boom".into())), "git said: boom");
        assert_eq!(t(Refusal::Slow), "git took too long and was stopped");
        assert_eq!(
            t(Refusal::BranchLeft(
                "x".into(),
                Box::new(Refusal::Git("boom".into()))
            )),
            "git said: boom · the branch x was created and is still there"
        );
        assert_eq!(
            t(Refusal::BranchLeft("v1/x".into(), Box::new(Refusal::Slow))),
            "git took too long and was stopped · the branch v1/x was created and is still there"
        );
    }

    #[test]
    fn the_success_sentence() {
        let home = Path::new("/home/u");
        let now = UtcMs(10 * 86_400_000);
        let base = "worktree x created from origin/main at ~/code/app/.claude/worktrees/x";
        let said = |f| said(&made(f), now, home, same);
        assert_eq!(said(Fetch::Fresh), base);
        assert_eq!(said(Fetch::NoRemote), base);
        let three_days = UtcMs(now.0 - 3 * 86_400_000);
        assert_eq!(
            said(Fetch::Stale {
                last: Some(three_days)
            }),
            format!("{base} as of 3d ago: fetch failed")
        );
        assert_eq!(
            said(Fetch::Stale { last: None }),
            format!("{base}, never fetched: fetch failed")
        );
    }

    #[test]
    fn a_worktree_made_while_git_complained_says_so() {
        let home = Path::new("/home/u");
        let now = UtcMs(10 * 86_400_000);
        let base = "worktree x created from origin/main at ~/code/app/.claude/worktrees/x";
        let said = |fetch, but| {
            let made = Made {
                but: Some(but),
                ..made(fetch)
            };
            said(&made, now, home, same)
        };
        let husky = Refusal::Git("husky - command not found".into());
        assert_eq!(
            said(Fetch::Fresh, husky.clone()),
            format!("{base} · but git said: husky - command not found")
        );
        assert_eq!(
            said(Fetch::Stale { last: None }, husky),
            format!(
                "{base}, never fetched: fetch failed · but git said: husky - command not found"
            )
        );
        assert_eq!(
            said(Fetch::NoRemote, Refusal::Slow),
            format!("{base} · but git took too long and was stopped")
        );
    }
}
