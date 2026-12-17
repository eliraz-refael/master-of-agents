//! `worktree.new`: the checks before git, the git job, and what its answer records and opens.
//! git's answer is fed by hand: no git runs here.

mod common;

use std::fs;
use std::path::{Component, Path, PathBuf};

use moa_core::change::Change;
use moa_core::effect::{Down, Effect, Input, TmuxIn, TmuxToken, handle_checked};
use moa_core::model::{
    CreatedBy, Project, ProjectId, ProjectStatus, Session, SessionId, Workspace,
};
use moa_core::op::{ConnId, Op, OpError, ReqId};
use moa_core::state::{CallerInfo, Deps, State};
use moa_core::tmux::cmd::Cmd;
use moa_core::worktree::{Fetch, GitAsk, GitDone, Made, Refusal};
use moa_testkit::brain::TypicalBrain;
use serde_json::json;

use common::*;

/// Brain `default` (folder `~/private`, opening with `acct-a`) and a `work` brain beside it.
const TOML: &str = r#"
[brains.default]
folders = ["~/private"]
open_account = "acct-a"

[brains.work]
folders = ["~/office"]

[accounts.acct-a]
kind = "claude"
store = "~/.claude-a"
launcher = "/opt/claude"
"#;

/// [`TOML`] opening with `acct-d`, which may only work in Lantern's folder.
const ONLY_LANTERN: &str = r#"
[brains.default]
folders = ["~/private"]
open_account = "acct-d"

[accounts.acct-d]
kind = "claude"
store = "~/.claude-d"
launcher = "/opt/claude"
only = ["~/private/lantern"]
"#;

fn typical() -> (TypicalBrain, State) {
    let (b, mut st) = loaded(TOML);
    link_up(&b, &mut st);
    (b, st)
}

fn by_project(name: &str) -> Op {
    Op::WorktreeNew {
        project: Some(name.into()),
        folder: None,
        name: "toast-width".into(),
        bg: false,
        account: None,
    }
}

fn by_folder(folder: PathBuf) -> Op {
    Op::WorktreeNew {
        project: None,
        folder: Some(folder),
        name: "toast-width".into(),
        bg: false,
        account: None,
    }
}

fn lantern(b: &TypicalBrain) -> PathBuf {
    b.home.join("private/lantern")
}

fn gits(fx: &[Effect]) -> Vec<&GitAsk> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Git(ask) => Some(ask),
            _ => None,
        })
        .collect()
}

/// The one git job asked in `fx`.
fn the_git(fx: &[Effect]) -> GitAsk {
    match gits(fx).as_slice() {
        [ask] => (*ask).clone(),
        other => panic!("one git job, got {other:?}"),
    }
}

/// What git makes of `branch` in the repository whose main checkout is `main`.
fn made(main: &Path, branch: &str) -> Made {
    Made {
        main: main.to_path_buf(),
        path: main
            .join(".claude/worktrees")
            .join(branch.replace('/', "-")),
        branch: branch.into(),
        base_ref: "origin/main".into(),
        base_commit: "0123abcd".into(),
        fetch: Fetch::Fresh,
        but: None,
    }
}

fn answer(
    b: &TypicalBrain,
    st: &mut State,
    job: u64,
    result: Result<Made, Refusal>,
) -> Vec<Effect> {
    handle_checked(st, Input::Git(GitDone { job, result }), b.now())
}

/// `op` refused at once: its sentence, with nothing saved and no git job.
fn refused(b: &TypicalBrain, st: &mut State, op: Op) -> String {
    let fx = send(b, st, 1, op);
    assert!(changes(&fx).is_empty(), "{fx:?}");
    assert!(gits(&fx).is_empty(), "{fx:?}");
    match replies(&fx).as_slice() {
        [(_, Err(e))] => e.0.clone(),
        other => panic!("one refusal, got {other:?}"),
    }
}

fn workspaces(fx: &[Effect]) -> Vec<&Workspace> {
    changes(fx)
        .into_iter()
        .filter_map(|c| match c {
            Change::Workspace(w) => Some(w),
            _ => None,
        })
        .collect()
}

fn the_workspace(fx: &[Effect]) -> Workspace {
    match workspaces(fx).as_slice() {
        [w] => (*w).clone(),
        other => panic!("one workspace, got {other:?}"),
    }
}

fn new_sessions(fx: &[Effect]) -> Vec<&Session> {
    changes(fx)
        .into_iter()
        .filter_map(|c| match c {
            Change::Session(s) => Some(s),
            _ => None,
        })
        .collect()
}

fn tab_bound(b: &TypicalBrain, st: &mut State, id: SessionId, pane: &str) -> Vec<Effect> {
    feed(
        b,
        st,
        TmuxIn::Replies {
            conn: 1,
            token: TmuxToken::Open(id),
            results: vec![Ok(vec![format!("P {pane} 4242")])],
        },
    )
}

fn shown(b: &TypicalBrain, path: &Path) -> String {
    let rest = path.strip_prefix(&b.home).unwrap();
    format!("~/{}", rest.display())
}

#[test]
fn a_request_checks_then_asks_git() {
    let (b, mut st) = typical();
    let fx = send(&b, &mut st, 1, by_project("Lantern"));
    assert_eq!(
        the_git(&fx),
        GitAsk {
            job: 1,
            folder: lantern(&b),
            branch: "toast-width".into(),
        }
    );
    assert!(changes(&fx).is_empty(), "{fx:?}");
    assert!(replies(&fx).is_empty(), "{fx:?}");
    // The next job takes the next number.
    let fx = send(&b, &mut st, 2, by_project("lant"));
    assert_eq!(the_git(&fx).job, 2);
}

#[test]
fn a_bad_name_an_unknown_project_and_a_folder_outside_the_brain_are_refused_at_once() {
    let (b, mut st) = typical();
    let named = |name: &str| Op::WorktreeNew {
        project: Some("Lantern".into()),
        folder: None,
        name: name.into(),
        bg: false,
        account: None,
    };
    assert_eq!(refused(&b, &mut st, named("  ")), "a worktree needs a name");
    assert_eq!(
        refused(&b, &mut st, named("a..b")),
        "a branch name can't have '..' in it"
    );
    assert_eq!(
        refused(&b, &mut st, named("x.lock")),
        "'x.lock' can't be a branch name"
    );
    assert_eq!(
        refused(&b, &mut st, by_project("Nowhere")),
        "no project matches 'Nowhere'"
    );
    // Driftwood has no folder.
    assert_eq!(
        refused(&b, &mut st, by_project("Driftwood")),
        "no folder for Driftwood"
    );
    let outside = b.home.join("elsewhere/repo");
    assert_eq!(
        refused(&b, &mut st, by_folder(outside.clone())),
        format!(
            "{} isn't in this brain's folders; this brain doesn't track it",
            outside.display()
        )
    );
    let neither = Op::WorktreeNew {
        project: None,
        folder: None,
        name: "x".into(),
        bg: false,
        account: None,
    };
    assert_eq!(
        refused(&b, &mut st, neither),
        "worktree new needs a project or a folder"
    );
    let both = Op::WorktreeNew {
        project: Some("Lantern".into()),
        folder: Some(lantern(&b)),
        name: "x".into(),
        bg: false,
        account: None,
    };
    assert_eq!(
        refused(&b, &mut st, both),
        "worktree new needs a project or a folder"
    );
}

/// git takes the branch as an argument: only a name `branch_name` accepted ever reaches it,
/// so none can be read as a flag.
#[test]
fn a_name_starting_with_a_dash_never_reaches_git() {
    let (b, mut st) = typical();
    for name in ["-x", "--force", " -b main"] {
        let op = Op::WorktreeNew {
            project: Some("Lantern".into()),
            folder: None,
            name: name.into(),
            bg: false,
            account: None,
        };
        let fx = send(&b, &mut st, 1, op);
        assert!(gits(&fx).is_empty(), "{name}: {fx:?}");
        assert!(
            matches!(replies(&fx).as_slice(), [(_, Err(e))] if e.0.ends_with("can't be a branch name")),
            "{name}: {fx:?}"
        );
    }
}

#[test]
fn an_account_that_cant_open_there_is_refused_before_git() {
    let (b, mut st) = loaded(ONLY_LANTERN);
    link_up(&b, &mut st);
    assert_eq!(
        refused(&b, &mut st, by_project("Tidepool")),
        "acct-d can't open sessions in that folder"
    );
    // In its own folder it asks git.
    let fx = send(&b, &mut st, 1, by_project("Lantern"));
    assert_eq!(the_git(&fx).job, 1);
}

#[test]
fn without_a_terminal_it_is_refused_before_git() {
    let (b, mut st) = loaded(TOML);
    assert_eq!(
        refused(&b, &mut st, by_project("Lantern")),
        "moa isn't open in a terminal yet; run moa first"
    );
}

#[test]
fn gits_answer_records_the_worktree_and_opens_its_session() {
    let (b, mut st) = typical();
    let ask = the_git(&send(&b, &mut st, 3, by_project("Lantern")));
    let made = made(&lantern(&b), "toast-width");
    let fx = answer(&b, &mut st, ask.job, Ok(made.clone()));
    let (id, cmds) = the_open(&fx);
    assert!(
        cmds[0]
            .argv()
            .ends_with(&["--name".into(), "toast-width".into()])
    );
    let path = made.path.display().to_string();
    let lantern_id = ProjectId(1);
    let s = st.session(id).unwrap();
    assert_eq!(s.cwd.as_deref(), Some(path.as_str()));
    assert_eq!(s.title.as_deref(), Some("toast-width"));
    assert_eq!(s.project_id, Some(lantern_id));
    assert_eq!(
        the_workspace(&fx),
        Workspace {
            id: moa_core::model::WorkspaceId(1),
            path: path.clone(),
            repo: lantern(&b).display().to_string(),
            branch: "toast-width".into(),
            base_ref: "origin/main".into(),
            base_commit: "0123abcd".into(),
            created_by: CreatedBy::You,
            project_id: Some(lantern_id),
            session_id: Some(id),
            created_at: b.now().wall,
        }
    );
    // One commit, and the new window after it.
    let persists = fx
        .iter()
        .filter(|e| matches!(e, Effect::Persist(_)))
        .count();
    assert_eq!(persists, 1, "{fx:?}");
    let at_persist = fx.iter().position(|e| matches!(e, Effect::Persist(_)));
    let at_window = fx.iter().position(|e| {
        matches!(
            e,
            Effect::Tmux {
                token: Some(TmuxToken::Open(_)),
                ..
            }
        )
    });
    assert!(at_persist < at_window, "{fx:?}");
    assert!(replies(&fx).is_empty(), "{fx:?}");

    let fx = tab_bound(&b, &mut st, id, "%7");
    let text = format!(
        "worktree toast-width created from origin/main at {} · opened toast-width with acct-a in {path}",
        shown(&b, &made.path)
    );
    match replies(&fx).as_slice() {
        [(ReqId(3), Ok(done))] => {
            assert_eq!(done.text, text);
            assert_eq!(
                done.data,
                json!({
                    "path": path,
                    "branch": "toast-width",
                    "base": "origin/main",
                    "session": id,
                    "note": null,
                })
            );
        }
        other => panic!("one answer, got {other:?}"),
    }
    // A later answer for the same job finds nobody waiting.
    let fx = answer(&b, &mut st, ask.job, Ok(made));
    assert!(changes(&fx).is_empty(), "{fx:?}");
}

#[test]
fn a_worktree_made_while_git_complained_opens_as_usual() {
    let (b, mut st) = typical();
    let ask = the_git(&send(&b, &mut st, 3, by_project("Lantern")));
    let made = Made {
        but: Some(Refusal::Git("husky - command not found".into())),
        ..made(&lantern(&b), "toast-width")
    };
    let fx = answer(&b, &mut st, ask.job, Ok(made.clone()));
    let id = the_open(&fx).0;
    assert_eq!(the_workspace(&fx).session_id, Some(id));
    let fx = tab_bound(&b, &mut st, id, "%7");
    let want = format!(
        "worktree toast-width created from origin/main at {} · but git said: husky - command not found · opened toast-width",
        shown(&b, &made.path)
    );
    assert!(
        matches!(replies(&fx).as_slice(), [(_, Ok(d))] if d.text.starts_with(&want)),
        "{fx:?}"
    );
}

#[test]
fn a_repository_that_isnt_a_project_becomes_one() {
    let (b, mut st) = typical();
    let kiln = b.home.join("private/kiln");
    let ask = the_git(&send(&b, &mut st, 1, by_folder(kiln.clone())));
    assert_eq!(ask.folder, kiln);
    let fx = answer(&b, &mut st, ask.job, Ok(made(&kiln, "toast-width")));
    let project = st.projects().find(|p| p.name == "kiln").cloned().unwrap();
    assert_eq!(project.path.as_deref(), Some(kiln.to_str().unwrap()));
    assert!(
        changes(&fx)
            .iter()
            .any(|c| matches!(c, Change::Project(p) if p.id == project.id))
    );
    let id = the_open(&fx).0;
    assert_eq!(st.session(id).unwrap().project_id, Some(project.id));
    assert_eq!(the_workspace(&fx).project_id, Some(project.id));

    // With `kiln` taken by then, the next is `kiln 2`, then `kiln 3`.
    for (n, repo) in [(2, "kilns/kiln"), (3, "other/kiln")] {
        let main = b.home.join("private").join(repo);
        let ask = the_git(&send(&b, &mut st, 1, by_folder(main.clone())));
        let fx = answer(&b, &mut st, ask.job, Ok(made(&main, "toast-width")));
        let want = format!("kiln {n}");
        let p = st.projects().find(|p| p.name == want).cloned();
        let p = p.unwrap_or_else(|| panic!("no project {want}: {fx:?}"));
        assert_eq!(p.path.as_deref(), Some(main.to_str().unwrap()));
        assert_eq!(the_workspace(&fx).project_id, Some(p.id));
    }
}

/// A folder inside a project asks git from there, for that project: nothing new is made.
#[test]
fn a_folder_inside_a_project_is_that_projects() {
    let (b, mut st) = typical();
    let src = lantern(&b).join("src");
    let ask = the_git(&send(&b, &mut st, 1, by_folder(src.clone())));
    assert_eq!(ask.folder, src);
    let fx = answer(&b, &mut st, ask.job, Ok(made(&lantern(&b), "toast-width")));
    assert!(
        !changes(&fx).iter().any(|c| matches!(c, Change::Project(_))),
        "{fx:?}"
    );
    assert_eq!(the_workspace(&fx).project_id, Some(ProjectId(1)));
}

/// A project gets the folder while git runs: no second project is made for it, and the
/// session goes to the one that has it.
#[test]
fn a_folder_taken_while_git_runs_makes_no_project() {
    let (b, mut st) = typical();
    let kiln = b.home.join("private/kiln");
    let ask = the_git(&send(&b, &mut st, 1, by_folder(kiln.clone())));
    let add = Op::ProjectAdd {
        name: "Kiln".into(),
        path: kiln.clone(),
        summary: None,
    };
    assert!(matches!(
        replies(&send(&b, &mut st, 2, add)).as_slice(),
        [(_, Ok(_))]
    ));
    let kiln_id = st.projects().find(|p| p.name == "Kiln").unwrap().id;
    let fx = answer(&b, &mut st, ask.job, Ok(made(&kiln, "toast-width")));
    assert!(
        !changes(&fx).iter().any(|c| matches!(c, Change::Project(_))),
        "{fx:?}"
    );
    let id = the_open(&fx).0;
    assert_eq!(st.session(id).unwrap().project_id, Some(kiln_id));
    assert_eq!(the_workspace(&fx).project_id, Some(kiln_id));
}

fn add_project(b: &TypicalBrain, st: &mut State, name: &str, path: &Path) -> ProjectId {
    let add = Op::ProjectAdd {
        name: name.into(),
        path: path.to_path_buf(),
        summary: None,
    };
    let fx = send(b, st, 9, add);
    assert!(matches!(replies(&fx).as_slice(), [(_, Ok(_))]), "{fx:?}");
    st.projects().find(|p| p.name == name).unwrap().id
}

#[test]
fn a_projects_subfolder_is_where_the_session_opens() {
    let (b, mut st) = typical();
    let mono = b.home.join("private/mono");
    let pkg = add_project(&b, &mut st, "Pkg", &mono.join("packages/a"));
    let ask = the_git(&send(&b, &mut st, 1, by_project("Pkg")));
    assert_eq!(ask.folder, mono.join("packages/a"));
    let made = made(&mono, "toast-width");
    let fx = answer(&b, &mut st, ask.job, Ok(made.clone()));
    let id = the_open(&fx).0;
    let s = st.session(id).unwrap();
    let want = made.path.join("packages/a");
    assert_eq!(s.cwd.as_deref(), Some(want.to_str().unwrap()));
    assert_eq!(s.project_id, Some(pkg));
    let w = the_workspace(&fx);
    assert_eq!(w.path, made.path.display().to_string());
    assert_eq!(w.project_id, Some(pkg));
}

/// [`typical`] under `toml`, whose folders are as they are on disk (`Path::is_dir`): a
/// repository is a `.git` folder made under the brain's own temporary home ([`repo_at`]).
fn on_disk(toml: &str) -> (TypicalBrain, State) {
    let b = TypicalBrain::new();
    let deps = Deps {
        session_plugin: PathBuf::from(PLUGIN),
        home: b.home.clone(),
        is_dir: Path::is_dir,
        ..Deps::default()
    };
    let snapshot = b.snapshot();
    let mut st = loaded_with(&b, toml, deps, snapshot);
    link_up(&b, &mut st);
    (b, st)
}

/// Makes `main` a repository's main checkout (a `.git` folder in it), and the folders in
/// `inside` under it.
fn repo_at(main: &Path, inside: &[&str]) {
    fs::create_dir_all(main.join(".git")).unwrap();
    for f in inside {
        fs::create_dir_all(main.join(f)).unwrap();
    }
}

/// [`TOML`] with the brain's folders covering only a package of the `mono` repository.
const ONLY_A_PACKAGE: &str = r#"
[brains.default]
folders = ["~/private/mono/packages/a"]
open_account = "acct-a"

[accounts.acct-a]
kind = "claude"
store = "~/.claude-a"
launcher = "/opt/claude"
"#;

/// [`TOML`] opening with `acct-d`, which may only work in a package of the `mono` repository.
const ACCOUNT_IN_A_PACKAGE: &str = r#"
[brains.default]
folders = ["~/private"]
open_account = "acct-d"

[accounts.acct-d]
kind = "claude"
store = "~/.claude-d"
launcher = "/opt/claude"
only = ["~/private/mono/packages/a"]
"#;

/// The repository will become a project for its main checkout, which this brain's folders
/// don't reach: refused before git, naming that folder, though the package asked from is in
/// the brain.
#[test]
fn a_brain_that_covers_only_a_subfolder_refuses_before_git() {
    let (b, mut st) = on_disk(ONLY_A_PACKAGE);
    let mono = b.home.join("private/mono");
    repo_at(&mono, &["packages/a"]);
    assert_eq!(
        refused(&b, &mut st, by_folder(mono.join("packages/a"))),
        format!(
            "{} isn't in this brain's folders; this brain doesn't track it",
            mono.display()
        )
    );
}

/// The session opens in the new worktree, which an account limited to a package of the
/// repository can't open in: refused before git, by project and by folder, with `open`'s
/// own sentence.
#[test]
fn an_account_limited_to_a_subfolder_refuses_before_git() {
    let (b, mut st) = on_disk(ACCOUNT_IN_A_PACKAGE);
    let mono = b.home.join("private/mono");
    repo_at(&mono, &["packages/a"]);
    let refusal = "acct-d can't open sessions in that folder";
    assert_eq!(
        refused(&b, &mut st, by_folder(mono.join("packages/a"))),
        refusal
    );
    add_project(&b, &mut st, "Pkg", &mono.join("packages/a"));
    assert_eq!(refused(&b, &mut st, by_project("Pkg")), refusal);
    assert_eq!(
        refused(&b, &mut st, by_folder(mono.join("packages/a"))),
        refusal
    );
}

/// The brain covers the repository: the same git job as ever, asked from the folder itself.
#[test]
fn in_the_ordinary_layout_it_asks_git_as_before() {
    let (b, mut st) = on_disk(TOML);
    repo_at(&lantern(&b), &["src"]);
    let kiln = b.home.join("private/kiln");
    repo_at(&kiln, &[]);
    for (n, (op, folder)) in [
        (by_project("Lantern"), lantern(&b)),
        (by_folder(lantern(&b).join("src")), lantern(&b).join("src")),
        (by_folder(kiln.clone()), kiln),
    ]
    .into_iter()
    .enumerate()
    {
        let job = n as u64 + 1;
        assert_eq!(
            the_git(&send(&b, &mut st, job, op)),
            GitAsk {
                job,
                folder,
                branch: "toast-width".into(),
            }
        );
    }
}

/// No `.git` folder at or above the folder asked from (not a repository, or one whose
/// `.git` is elsewhere): the folder asked from is checked, as before, and git says the rest.
#[test]
fn without_a_git_folder_the_folder_asked_from_is_checked() {
    let (b, mut st) = on_disk(ONLY_A_PACKAGE);
    let pkg = b.home.join("private/mono/packages/a");
    fs::create_dir_all(&pkg).unwrap();
    let ask = the_git(&send(&b, &mut st, 1, by_folder(pkg.clone())));
    assert_eq!(ask.folder, pkg);
    let (b, mut st) = on_disk(ACCOUNT_IN_A_PACKAGE);
    let pkg = b.home.join("private/mono/packages/a");
    fs::create_dir_all(&pkg).unwrap();
    let ask = the_git(&send(&b, &mut st, 1, by_folder(pkg.clone())));
    assert_eq!(ask.folder, pkg);
    // Outside the brain, refused as before.
    let outside = b.home.join("elsewhere/repo");
    assert_eq!(
        refused(&b, &mut st, by_folder(outside.clone())),
        format!(
            "{} isn't in this brain's folders; this brain doesn't track it",
            outside.display()
        )
    );
}

/// `..` resolved lexically: a stand-in for `Deps::canonical`.
fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// A project stored with a spelling that isn't canonical: its folder is compared as
/// `Deps::canonical` spells it, so the session's folder stays inside the worktree.
#[test]
fn a_projects_folder_is_taken_canonical() {
    let b = TypicalBrain::new();
    let deps = Deps {
        session_plugin: PathBuf::from(PLUGIN),
        home: b.home.clone(),
        canonical: lexical,
        ..Deps::default()
    };
    let mono = b.home.join("private/mono");
    let mut snapshot = b.snapshot();
    snapshot.projects.push(Project {
        id: ProjectId(9),
        name: "Spelled".into(),
        path: Some(format!("{}/z/../packages/a", mono.display())),
        status: ProjectStatus::Active,
        summary: None,
        last_activity_on: None,
        created_at: b.now().wall,
        updated_at: b.now().wall,
        look_at: None,
        hint: None,
    });
    let mut st = loaded_with(&b, TOML, deps, snapshot);
    link_up(&b, &mut st);
    let ask = the_git(&send(&b, &mut st, 1, by_project("Spelled")));
    assert_eq!(ask.folder, mono.join("packages/a"));
    let made = made(&mono, "toast-width");
    let fx = answer(&b, &mut st, ask.job, Ok(made.clone()));
    let id = the_open(&fx).0;
    let want = made.path.join("packages/a");
    assert_eq!(
        st.session(id).unwrap().cwd.as_deref(),
        Some(want.to_str().unwrap())
    );
}

#[test]
fn a_refusal_from_git_is_the_answer_and_nothing_is_recorded() {
    let (b, mut st) = typical();
    let ask = the_git(&send(&b, &mut st, 4, by_project("Lantern")));
    let fx = answer(&b, &mut st, ask.job, Err(Refusal::RemoteTaken("x".into())));
    assert!(changes(&fx).is_empty(), "{fx:?}");
    assert_eq!(
        replies(&fx),
        [(
            ReqId(4),
            Err(OpError("origin already has a branch x".into()))
        )]
    );
    // A branch left behind is told too, and no worktree is recorded.
    let ask = the_git(&send(&b, &mut st, 5, by_project("Lantern")));
    let left = Refusal::BranchLeft("x".into(), Box::new(Refusal::Slow));
    let fx = answer(&b, &mut st, ask.job, Err(left));
    assert!(changes(&fx).is_empty(), "{fx:?}");
    assert_eq!(
        replies(&fx),
        [(
            ReqId(5),
            Err(OpError(
                "git took too long and was stopped · the branch x was created and is still there"
                    .into()
            ))
        )]
    );
}

#[test]
fn the_session_refusing_after_git_keeps_the_record() {
    let (b, mut st) = typical();
    let ask = the_git(&send(&b, &mut st, 6, by_project("Lantern")));
    feed(&b, &mut st, TmuxIn::Down(Down::Lost));
    let made = made(&lantern(&b), "toast-width");
    let fx = answer(&b, &mut st, ask.job, Ok(made.clone()));
    let w = the_workspace(&fx);
    assert_eq!(w.session_id, None);
    assert_eq!(w.path, made.path.display().to_string());
    assert!(new_sessions(&fx).is_empty(), "{fx:?}");
    let said = format!(
        "worktree toast-width created from origin/main at {}",
        shown(&b, &made.path)
    );
    assert_eq!(
        replies(&fx),
        [(
            ReqId(6),
            Err(OpError(format!(
                "{said} · but its session didn't open: moa isn't open in a terminal yet; run moa first"
            )))
        )]
    );
    assert!(st.workspaces().any(|x| *x == w));
}

#[test]
fn a_tab_that_fails_says_where_the_worktree_is() {
    let (b, mut st) = typical();
    let ask = the_git(&send(&b, &mut st, 7, by_project("Lantern")));
    let made = made(&lantern(&b), "toast-width");
    let fx = answer(&b, &mut st, ask.job, Ok(made.clone()));
    let id = the_open(&fx).0;
    let fx = feed(
        &b,
        &mut st,
        TmuxIn::Replies {
            conn: 1,
            token: TmuxToken::Open(id),
            results: vec![Err("create window failed".into())],
        },
    );
    let said = format!(
        "worktree toast-width created from origin/main at {}",
        shown(&b, &made.path)
    );
    assert_eq!(
        replies(&fx),
        [(
            ReqId(7),
            Err(OpError(format!(
                "{said} · but its session didn't open: couldn't open a tab for it; see moa's log"
            )))
        )]
    );
    // The record stays.
    assert!(st.workspaces().any(|w| w.session_id == Some(id)));
}

/// The launch is lost before its tab is bound. moa's terminal goes away: the answer names the
/// worktree's folder, and the record stays. A reload that finds the session's commit wasn't
/// saved answers the launch through the same sentence; the record went into that same
/// commit, so the reload has neither, and only the answer is looked at there.
#[test]
fn a_launch_lost_after_git_still_names_the_worktree() {
    let (b, mut st) = typical();
    let ask = the_git(&send(&b, &mut st, 7, by_project("Lantern")));
    let made = made(&lantern(&b), "toast-width");
    let fx = answer(&b, &mut st, ask.job, Ok(made.clone()));
    let id = the_open(&fx).0;
    let fx = feed(&b, &mut st, TmuxIn::Down(Down::Lost));
    let said = format!(
        "worktree toast-width created from origin/main at {}",
        shown(&b, &made.path)
    );
    assert_eq!(
        replies(&fx),
        [(
            ReqId(7),
            Err(OpError(format!(
                "{said} · but its session didn't open: moa's terminal went away before it opened"
            )))
        )]
    );
    assert!(
        st.workspaces()
            .any(|w| w.session_id == Some(id) && w.path == made.path.display().to_string())
    );

    let (b, mut st) = typical();
    let ask = the_git(&send(&b, &mut st, 8, by_project("Lantern")));
    let made = crate::made(&lantern(&b), "toast-width");
    the_open(&answer(&b, &mut st, ask.job, Ok(made.clone())));
    let said = format!(
        "worktree toast-width created from origin/main at {}",
        shown(&b, &made.path)
    );
    let fx = handle_checked(
        &mut st,
        Input::Reload {
            snapshot: Box::new(b.snapshot()),
            refuse_writes: None,
        },
        b.now(),
    );
    assert_eq!(
        replies(&fx),
        [(
            ReqId(8),
            Err(OpError(format!(
                "{said} · but its session didn't open: moa couldn't save that session; nothing was opened, try again"
            )))
        )]
    );
}

/// A reload while git runs (writes still allowed) doesn't drop the job: git's answer is
/// still recorded, opened and told.
#[test]
fn a_reload_while_git_runs_keeps_the_job() {
    let (b, mut st) = typical();
    let ask = the_git(&send(&b, &mut st, 3, by_project("Lantern")));
    let fx = handle_checked(
        &mut st,
        Input::Reload {
            snapshot: Box::new(b.snapshot()),
            refuse_writes: None,
        },
        b.now(),
    );
    assert!(replies(&fx).is_empty(), "{fx:?}");
    let made = made(&lantern(&b), "toast-width");
    let fx = answer(&b, &mut st, ask.job, Ok(made.clone()));
    let id = the_open(&fx).0;
    let w = the_workspace(&fx);
    assert_eq!(w.session_id, Some(id));
    assert_eq!(w.path, made.path.display().to_string());
    assert!(st.workspaces().any(|x| *x == w));
    let fx = tab_bound(&b, &mut st, id, "%7");
    let want = format!(
        "worktree toast-width created from origin/main at {} · opened toast-width",
        shown(&b, &made.path)
    );
    assert!(
        matches!(replies(&fx).as_slice(), [(ReqId(3), Ok(d))] if d.text.starts_with(&want)),
        "{fx:?}"
    );
}

#[test]
fn the_caller_leaving_doesnt_stop_it() {
    let (b, mut st) = typical();
    let ask = the_git(&send(&b, &mut st, 8, by_project("Lantern")));
    handle_checked(&mut st, Input::ClientGone(ConnId(1)), b.now());
    let fx = answer(&b, &mut st, ask.job, Ok(made(&lantern(&b), "toast-width")));
    let id = the_open(&fx).0;
    assert_eq!(the_workspace(&fx).session_id, Some(id));
    assert!(replies(&fx).is_empty(), "{fx:?}");
    let fx = tab_bound(&b, &mut st, id, "%7");
    assert!(
        changes(&fx)
            .iter()
            .any(|c| matches!(c, Change::PaneBinding(p) if p.session_id == id))
    );
    assert!(replies(&fx).is_empty(), "{fx:?}");

    // A refusal after it left is told to nobody.
    let ask = the_git(&send(&b, &mut st, 9, by_project("Lantern")));
    handle_checked(&mut st, Input::ClientGone(ConnId(1)), b.now());
    let fx = answer(&b, &mut st, ask.job, Err(Refusal::NoGit));
    assert!(replies(&fx).is_empty(), "{fx:?}");
}

/// Another connection's going leaves the job's caller waiting.
#[test]
fn another_caller_leaving_changes_nothing() {
    let (b, mut st) = typical();
    let ask = the_git(&send(&b, &mut st, 8, by_project("Lantern")));
    handle_checked(&mut st, Input::ClientGone(ConnId(2)), b.now());
    let fx = answer(&b, &mut st, ask.job, Err(Refusal::NoGit));
    assert_eq!(
        replies(&fx),
        [(ReqId(8), Err(OpError("can't find git".into())))]
    );
}

#[test]
fn an_answer_for_an_unknown_job_is_ignored() {
    let (b, mut st) = typical();
    let fx = answer(&b, &mut st, 41, Ok(made(&lantern(&b), "toast-width")));
    assert!(changes(&fx).is_empty(), "{fx:?}");
    assert!(replies(&fx).is_empty(), "{fx:?}");
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::Tmux { token: Some(_), .. })),
        "{fx:?}"
    );
    // Logged by its number only.
    let logs: Vec<_> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::Log(l) => Some(l.message.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert!(logs[0].contains("41"), "{logs:?}");
    assert!(!logs[0].contains("toast"), "{logs:?}");
    assert!(!logs[0].contains("lantern"), "{logs:?}");
}

fn send_as(b: &TypicalBrain, st: &mut State, caller: CallerInfo, op: Op) -> Vec<Effect> {
    handle_checked(
        st,
        Input::Client {
            conn: ConnId(1),
            req: ReqId(1),
            caller,
            op,
        },
        b.now(),
    )
}

#[test]
fn moa_and_an_agent_are_recorded_as_who_asked() {
    let (b, mut st) = typical();
    let agent = st.sessions().next().unwrap().id.to_string();
    for (moa_session, want) in [
        (Some("moa".to_string()), CreatedBy::Moa),
        (Some(agent), CreatedBy::Agent),
        (None, CreatedBy::You),
    ] {
        let caller = CallerInfo {
            moa_session,
            ..CallerInfo::default()
        };
        let ask = the_git(&send_as(&b, &mut st, caller, by_project("Lantern")));
        let fx = answer(&b, &mut st, ask.job, Ok(made(&lantern(&b), "toast-width")));
        assert_eq!(the_workspace(&fx).created_by, want);
    }
}

fn selects(fx: &[Effect]) -> Vec<&Cmd> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Tmux { cmds, .. } => Some(cmds.iter()),
            _ => None,
        })
        .flatten()
        .filter(|c| c.name().starts_with("select-"))
        .collect()
}

#[test]
fn bg_leaves_the_tab_in_the_background() {
    for bg in [false, true] {
        let (b, mut st) = typical();
        let op = Op::WorktreeNew {
            project: Some("Lantern".into()),
            folder: None,
            name: "toast-width".into(),
            bg,
            account: None,
        };
        let ask = the_git(&send(&b, &mut st, 1, op));
        let fx = answer(&b, &mut st, ask.job, Ok(made(&lantern(&b), "toast-width")));
        let id = the_open(&fx).0;
        let fx = tab_bound(&b, &mut st, id, "%7");
        assert_eq!(
            selects(&fx).len(),
            if bg { 0 } else { 2 },
            "bg {bg}: {fx:?}"
        );
    }
}

/// Asked from a folder inside another worktree of the repository: the folder counts as the
/// same one in the main checkout, so its project and subfolder are kept.
#[test]
fn asked_from_inside_a_worktree_the_project_and_subfolder_are_kept() {
    let (b, mut st) = typical();
    let mono = b.home.join("private/mono");
    let pkg = add_project(&b, &mut st, "Pkg", &mono.join("packages/a"));
    let projects = st.projects().count();
    let inside = mono.join(".claude/worktrees/y/packages/a");
    let ask = the_git(&send(&b, &mut st, 1, by_folder(inside.clone())));
    assert_eq!(ask.folder, inside);
    let made = made(&mono, "toast-width");
    let fx = answer(&b, &mut st, ask.job, Ok(made.clone()));
    let id = the_open(&fx).0;
    let s = st.session(id).unwrap();
    let want = made.path.join("packages/a");
    assert_eq!(s.cwd.as_deref(), Some(want.to_str().unwrap()));
    assert_eq!(s.project_id, Some(pkg));
    assert_eq!(the_workspace(&fx).project_id, Some(pkg));
    assert_eq!(st.projects().count(), projects, "no project made");

    // From another worktree's root, with a project for the repository: that project.
    let (b, mut st) = typical();
    let mono = b.home.join("private/mono");
    let made = crate::made(&mono, "toast-width");
    let root = add_project(&b, &mut st, "Mono", &mono);
    let projects = st.projects().count();
    let ask = the_git(&send(
        &b,
        &mut st,
        1,
        by_folder(mono.join(".claude/worktrees/y")),
    ));
    let fx = answer(&b, &mut st, ask.job, Ok(made.clone()));
    let id = the_open(&fx).0;
    let s = st.session(id).unwrap();
    assert_eq!(s.cwd.as_deref(), Some(made.path.to_str().unwrap()));
    assert_eq!(s.project_id, Some(root));
    assert_eq!(st.projects().count(), projects, "no project made");
}

/// A project registered at a worktree's own folder: asked from there, the request is that
/// project's, not the main checkout's, and no project is made.
#[test]
fn asked_from_a_worktree_that_is_a_project_it_is_that_project() {
    let (b, mut st) = typical();
    let mono = b.home.join("private/mono");
    let main = add_project(&b, &mut st, "Mono", &mono);
    let x = mono.join(".claude/worktrees/x");
    let wt = add_project(&b, &mut st, "Mono x", &x);
    assert_ne!(main, wt);
    let projects = st.projects().count();
    let ask = the_git(&send(&b, &mut st, 1, by_folder(x.clone())));
    assert_eq!(ask.folder, x);
    let fx = answer(&b, &mut st, ask.job, Ok(made(&mono, "toast-width")));
    let id = the_open(&fx).0;
    assert_eq!(st.session(id).unwrap().project_id, Some(wt));
    assert_eq!(the_workspace(&fx).project_id, Some(wt));
    assert_eq!(st.projects().count(), projects, "no project made");
}

/// While moa can't save, git isn't asked: nothing it made could be recorded.
#[test]
fn while_moa_cant_save_git_isnt_asked() {
    let (b, mut st) = typical();
    let refuse = moa_core::effect::RefuseWrites {
        until: moa_core::UtcMs(b.now().wall.0 + 60_000),
        reason: "the disk is full".into(),
    };
    handle_checked(
        &mut st,
        Input::Reload {
            snapshot: Box::new(b.snapshot()),
            refuse_writes: Some(refuse),
        },
        b.now(),
    );
    assert_eq!(
        refused(&b, &mut st, by_project("Lantern")),
        "moa can't save right now (the disk is full); nothing was changed"
    );
}

/// A project the job waited with is gone by git's answer (a reload dropped it): it goes on
/// as if none had been asked.
#[test]
fn a_project_gone_while_git_runs_isnt_used() {
    let (b, mut st) = typical();
    let mono = b.home.join("private/mono");
    let pkg = add_project(&b, &mut st, "Pkg", &mono.join("packages/a"));
    let ask = the_git(&send(&b, &mut st, 1, by_project("Pkg")));
    handle_checked(
        &mut st,
        Input::Reload {
            snapshot: Box::new(b.snapshot()),
            refuse_writes: None,
        },
        b.now(),
    );
    assert!(st.projects().all(|p| p.id != pkg));
    let made = made(&mono, "toast-width");
    let fx = answer(&b, &mut st, ask.job, Ok(made.clone()));
    let mono_id = st.projects().find(|p| p.name == "mono").map(|p| p.id);
    assert!(mono_id.is_some(), "the repository became a project: {fx:?}");
    let id = the_open(&fx).0;
    let s = st.session(id).unwrap();
    assert_eq!(s.project_id, mono_id);
    assert_eq!(s.cwd.as_deref(), Some(made.path.to_str().unwrap()));
    assert_eq!(the_workspace(&fx).project_id, mono_id);
}

/// The reply's data says what the worktree's sentence added after its folder, if anything.
#[test]
fn the_replys_note_is_what_the_fetch_left() {
    for (fetch, note) in [
        (Fetch::Fresh, json!(null)),
        (
            Fetch::Stale { last: None },
            json!("never fetched: fetch failed"),
        ),
    ] {
        let (b, mut st) = typical();
        let ask = the_git(&send(&b, &mut st, 1, by_project("Lantern")));
        let made = Made {
            fetch,
            ..made(&lantern(&b), "toast-width")
        };
        let id = the_open(&answer(&b, &mut st, ask.job, Ok(made))).0;
        let fx = tab_bound(&b, &mut st, id, "%7");
        match replies(&fx).as_slice() {
            [(_, Ok(done))] => assert_eq!(done.data["note"], note, "{done:?}"),
            other => panic!("one answer, got {other:?}"),
        }
    }
}

/// moa can't save by the time git has made the worktree: the answer says it is there, and
/// that it isn't recorded and no session opened. Nothing is tried, and nothing is deleted.
#[test]
fn moa_cant_save_when_git_answers_names_the_worktree() {
    let (b, mut st) = typical();
    let ask = the_git(&send(&b, &mut st, 5, by_project("Lantern")));
    let refuse = moa_core::effect::RefuseWrites {
        until: moa_core::UtcMs(b.now().wall.0 + 60_000),
        reason: "the disk is full".into(),
    };
    handle_checked(
        &mut st,
        Input::Reload {
            snapshot: Box::new(b.snapshot()),
            refuse_writes: Some(refuse),
        },
        b.now(),
    );
    let made = made(&lantern(&b), "toast-width");
    let fx = answer(&b, &mut st, ask.job, Ok(made.clone()));
    assert!(workspaces(&fx).is_empty(), "{fx:?}");
    assert!(new_sessions(&fx).is_empty(), "{fx:?}");
    assert!(changes(&fx).is_empty(), "{fx:?}");
    assert!(
        !fx.iter().any(|e| matches!(
            e,
            Effect::Tmux {
                token: Some(TmuxToken::Open(_)),
                ..
            }
        )),
        "{fx:?}"
    );
    let said = format!(
        "worktree toast-width created from origin/main at {}",
        shown(&b, &made.path)
    );
    assert_eq!(
        replies(&fx),
        [(
            ReqId(5),
            Err(OpError(format!(
                "{said} · but moa can't save right now (the disk is full): the worktree isn't recorded and no session was opened"
            )))
        )]
    );
    // The log names the job only.
    let logs: Vec<_> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::Log(l) => Some(l.message.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(logs, ["the record of git job 1 was not saved"]);
}

/// A worktree made where moa made one before (removed since): the store keeps one row a
/// folder, so the new record takes the old one's id and replaces it.
#[test]
fn a_folder_used_again_replaces_its_record() {
    let (b, mut st) = typical();
    let ask = the_git(&send(&b, &mut st, 3, by_project("Lantern")));
    let first = made(&lantern(&b), "toast-width");
    let before = the_workspace(&answer(&b, &mut st, ask.job, Ok(first.clone())));

    let ask = the_git(&send(&b, &mut st, 4, by_project("Lantern")));
    let again = Made {
        base_commit: "4567cdef".into(),
        ..first
    };
    let fx = answer(&b, &mut st, ask.job, Ok(again));
    let (id, _) = the_open(&fx);
    let after = the_workspace(&fx);
    assert_eq!(after.id, before.id);
    assert_eq!(after.path, before.path);
    assert_eq!(after.base_commit, "4567cdef");
    assert_eq!(after.session_id, Some(id));
    assert_eq!(st.workspaces().count(), 1);
}

/// An upgrade wanted while git runs waits for git's answer: the next image would never hear
/// it, and the worktree would be left unrecorded, with no session.
#[test]
fn an_upgrade_waits_for_the_git_job() {
    let execs = |fx: &[Effect]| fx.iter().filter(|e| matches!(e, Effect::Exec)).count();
    let (b, mut st) = typical();
    let ask = the_git(&send(&b, &mut st, 3, by_project("Lantern")));
    let wanted = Input::Upgrade(moa_core::upgrade::Why::Rebuilt);
    let fx = handle_checked(&mut st, wanted, b.now());
    assert_eq!(execs(&fx), 0, "{fx:?}");

    let fx = answer(&b, &mut st, ask.job, Err(Refusal::NoGit));
    assert_eq!(replies(&fx).len(), 1, "{fx:?}");
    assert_eq!(execs(&fx), 1, "{fx:?}");
}

/// Two Claude accounts and no `open_account`.
const TWO_NO_DEFAULT: &str = r#"
[brains.default]
folders = ["~/private"]

[accounts.acct-a]
kind = "claude"
store = "~/.claude-a"
launcher = "/opt/claude"

[accounts.acct-b]
kind = "claude"
store = "~/.claude-b"
launcher = "/opt/claude"
"#;

/// [`TWO_NO_DEFAULT`] with `acct-a` as the brain's `open_account`.
fn two_with_default() -> String {
    TWO_NO_DEFAULT.replace(
        "folders = [\"~/private\"]",
        "folders = [\"~/private\"]\nopen_account = \"acct-a\"",
    )
}

/// [`TWO_NO_DEFAULT`] without `acct-b`.
const ONE_NO_DEFAULT: &str = r#"
[brains.default]
folders = ["~/private"]

[accounts.acct-a]
kind = "claude"
store = "~/.claude-a"
launcher = "/opt/claude"
"#;

fn typical_under(toml: &str) -> (TypicalBrain, State) {
    let (b, mut st) = loaded(toml);
    link_up(&b, &mut st);
    (b, st)
}

/// A session of `account` opened in `folder`, `secs` seconds after the brain's now.
fn session_of(
    b: &TypicalBrain,
    st: &mut State,
    account: &str,
    folder: &Path,
    secs: i64,
) -> SessionId {
    let op = Op::SessionOpen {
        path: folder.to_path_buf(),
        account: Some(account.into()),
        title: None,
        group: None,
        prompt: None,
        bg: true,
    };
    let now = at(moa_core::UtcMs(b.now().wall.0 + secs * 1000));
    let fx = handle_checked(
        st,
        Input::Client {
            conn: ConnId(1),
            req: ReqId(50),
            caller: CallerInfo::default(),
            op,
        },
        now,
    );
    the_open(&fx).0
}

/// The account of the session the git answer opens.
fn opened_under(b: &TypicalBrain, st: &mut State, ask: &GitAsk, main: &Path) -> String {
    let fx = answer(b, st, ask.job, Ok(made(main, "toast-width")));
    let id = the_open(&fx).0;
    st.session(id).unwrap().account.clone().unwrap()
}

fn kiln(b: &TypicalBrain, st: &mut State) -> PathBuf {
    let dir = b.home.join("private/kiln");
    add_project(b, st, "Kiln", &dir);
    dir
}

#[test]
fn with_no_open_account_the_only_eligible_account_is_used() {
    // Kiln has no session, so no earlier step answers.
    let (b, mut st) = typical_under(ONE_NO_DEFAULT);
    let dir = kiln(&b, &mut st);
    let ask = the_git(&send(&b, &mut st, 1, by_project("Kiln")));
    assert_eq!(opened_under(&b, &mut st, &ask, &dir), "acct-a");
}

#[test]
fn the_account_of_the_projects_latest_session_is_used() {
    let (b, mut st) = typical_under(TWO_NO_DEFAULT);
    let dir = kiln(&b, &mut st);
    session_of(&b, &mut st, "acct-a", &dir, 10);
    session_of(&b, &mut st, "acct-b", &dir, 20);
    let ask = the_git(&send(&b, &mut st, 1, by_project("Kiln")));
    assert_eq!(opened_under(&b, &mut st, &ask, &dir), "acct-b");
}

#[test]
fn two_accounts_and_no_session_to_go_by_is_refused_before_git() {
    let (b, mut st) = typical_under(TWO_NO_DEFAULT);
    let plain = b.home.join("private/plain");
    assert_eq!(
        refused(&b, &mut st, by_folder(plain)),
        "no account to open with: set open_account in moa.toml"
    );
}

#[test]
fn the_projects_latest_account_beats_open_account() {
    let (b, mut st) = typical_under(&two_with_default());
    let dir = kiln(&b, &mut st);
    session_of(&b, &mut st, "acct-b", &dir, 10);
    let ask = the_git(&send(&b, &mut st, 1, by_project("Kiln")));
    assert_eq!(opened_under(&b, &mut st, &ask, &dir), "acct-b");
}

#[test]
fn an_asking_session_s_account_wins() {
    let (b, mut st) = typical_under(TWO_NO_DEFAULT);
    let dir = kiln(&b, &mut st);
    let asker = session_of(&b, &mut st, "acct-a", &dir, 10);
    session_of(&b, &mut st, "acct-b", &dir, 20);
    let caller = CallerInfo {
        moa_session: Some(asker.to_string()),
        ..CallerInfo::default()
    };
    let ask = the_git(&send_as(&b, &mut st, caller, by_project("Kiln")));
    assert_eq!(opened_under(&b, &mut st, &ask, &dir), "acct-a");
}

#[test]
fn a_latest_account_that_is_no_longer_listed_is_skipped() {
    let (b, mut st) = typical_under(TWO_NO_DEFAULT);
    let dir = kiln(&b, &mut st);
    session_of(&b, &mut st, "acct-b", &dir, 10);
    // acct-b leaves moa.toml: the next step applies, here the one account left.
    let config = moa_core::config::Config::parse(ONE_NO_DEFAULT, &b.home).unwrap();
    handle_checked(&mut st, Input::Config(Ok(config)), b.now());
    let ask = the_git(&send(&b, &mut st, 1, by_project("Kiln")));
    assert_eq!(opened_under(&b, &mut st, &ask, &dir), "acct-a");
}

#[test]
fn the_account_is_fixed_before_git_runs() {
    // Kiln has no session, so choosing again after git would take the new `open_account`.
    let (b, mut st) = typical_under(ONE_NO_DEFAULT);
    let dir = kiln(&b, &mut st);
    let ask = the_git(&send(&b, &mut st, 1, by_project("Kiln")));
    // acct-b appears and acct-a's folders are unchanged, but a default now names acct-b.
    let toml = TWO_NO_DEFAULT.replace(
        "folders = [\"~/private\"]",
        "folders = [\"~/private\"]\nopen_account = \"acct-b\"",
    );
    let config = moa_core::config::Config::parse(&toml, &b.home).unwrap();
    handle_checked(&mut st, Input::Config(Ok(config)), b.now());
    assert_eq!(opened_under(&b, &mut st, &ask, &dir), "acct-a");
}

/// `acct-d`, the brain's `open_account`, may only work in Lantern's folder; `acct-a` may
/// work anywhere.
const DEFAULT_CANT_OPEN_HERE: &str = r#"
[brains.default]
folders = ["~/private"]
open_account = "acct-d"

[accounts.acct-a]
kind = "claude"
store = "~/.claude-a"
launcher = "/opt/claude"

[accounts.acct-d]
kind = "claude"
store = "~/.claude-d"
launcher = "/opt/claude"
only = ["~/private/lantern"]
"#;

#[test]
fn an_open_account_that_cant_open_there_is_refused_not_stepped_over() {
    let (b, mut st) = typical_under(DEFAULT_CANT_OPEN_HERE);
    kiln(&b, &mut st);
    assert_eq!(
        refused(&b, &mut st, by_project("Kiln")),
        "acct-d can't open sessions in that folder"
    );
}

/// A session of project `Kiln` (id 9, at `~/private/kiln`) as the store could hold it:
/// `n` makes its id, and `activity_at` may be none.
fn kiln_session(n: u32, account: &str, activity_at: Option<i64>, created_at: i64) -> Session {
    Session {
        id: format!("00000000-0000-4000-8000-{n:012}").parse().unwrap(),
        agent_kind: moa_core::model::AgentKind::Claude,
        account: Some(account.into()),
        cwd: None,
        start_cwd: None,
        project_id: Some(ProjectId(9)),
        title: None,
        title_locked: false,
        group_path: None,
        lifecycle: moa_core::model::Lifecycle::Ended,
        activity: moa_core::model::Activity::Idle,
        activity_at: activity_at.map(moa_core::UtcMs),
        activity_why: None,
        last_prompt: None,
        last_turn_end_at: None,
        seen_at: None,
        asleep_at: None,
        archived_at: None,
        location: moa_core::model::Location::Here,
        resume_failed: false,
        created_at: moa_core::UtcMs(created_at),
        last_seen_at: None,
    }
}

/// `toml`'s brain holding project Kiln and `sessions` of it, its link up.
fn with_kiln_sessions(toml: &str, sessions: Vec<Session>) -> (TypicalBrain, State) {
    let b = TypicalBrain::new();
    let deps = Deps {
        session_plugin: PathBuf::from(PLUGIN),
        home: b.home.clone(),
        ..Deps::default()
    };
    let mut snapshot = b.snapshot();
    snapshot.projects.push(Project {
        id: ProjectId(9),
        name: "Kiln".into(),
        path: Some(b.home.join("private/kiln").display().to_string()),
        status: ProjectStatus::Active,
        summary: None,
        last_activity_on: None,
        created_at: b.now().wall,
        updated_at: b.now().wall,
        look_at: None,
        hint: None,
    });
    snapshot.sessions.extend(sessions);
    let mut st = loaded_with(&b, toml, deps, snapshot);
    link_up(&b, &mut st);
    (b, st)
}

/// A session with no `activity_at` counts from its `created_at`, so a newer one without it
/// is not ranked below an older one that has it.
#[test]
fn a_session_with_no_activity_time_counts_from_its_creation() {
    let now = TypicalBrain::new().now().wall.0;
    let sessions = vec![
        kiln_session(1, "acct-a", Some(1_000), 1_000),
        kiln_session(2, "acct-b", None, now),
    ];
    let (b, mut st) = with_kiln_sessions(TWO_NO_DEFAULT, sessions);
    let ask = the_git(&send(&b, &mut st, 1, by_project("Kiln")));
    assert_eq!(
        opened_under(&b, &mut st, &ask, &b.home.join("private/kiln")),
        "acct-b"
    );
}

/// The project's latest session is under an account moa.toml no longer lists: the one
/// before it is used.
#[test]
fn an_older_session_s_account_is_used_when_the_latest_cant_open() {
    let sessions = vec![
        kiln_session(1, "acct-b", Some(1_000), 1_000),
        kiln_session(2, "acct-gone", Some(2_000), 2_000),
    ];
    let (b, mut st) = with_kiln_sessions(TWO_NO_DEFAULT, sessions);
    let ask = the_git(&send(&b, &mut st, 1, by_project("Kiln")));
    assert_eq!(
        opened_under(&b, &mut st, &ask, &b.home.join("private/kiln")),
        "acct-b"
    );
}

/// `by_project` with `account` given.
fn by_project_as(name: &str, account: &str) -> Op {
    match by_project(name) {
        Op::WorktreeNew {
            project,
            folder,
            name,
            bg,
            ..
        } => Op::WorktreeNew {
            project,
            folder,
            name,
            bg,
            account: Some(account.into()),
        },
        other => other,
    }
}

#[test]
fn a_given_account_beats_the_asker_the_latest_session_and_open_account() {
    let (b, mut st) = typical_under(&two_with_default());
    let dir = kiln(&b, &mut st);
    let asker = session_of(&b, &mut st, "acct-a", &dir, 10);
    session_of(&b, &mut st, "acct-a", &dir, 20);
    let caller = CallerInfo {
        moa_session: Some(asker.to_string()),
        ..CallerInfo::default()
    };
    // Everything the rule looks at says acct-a; acct-b is asked for.
    let ask = the_git(&send_as(
        &b,
        &mut st,
        caller,
        by_project_as("Kiln", "acct-b"),
    ));
    assert_eq!(opened_under(&b, &mut st, &ask, &dir), "acct-b");
}

#[test]
fn a_given_account_open_refuses_is_refused_with_opens_sentence_before_git() {
    let (b, mut st) = typical_under(DEFAULT_CANT_OPEN_HERE);
    kiln(&b, &mut st);
    // acct-a would be taken; acct-d, given, can't work in Kiln's folder.
    assert_eq!(
        refused(&b, &mut st, by_project_as("Kiln", "acct-d")),
        "acct-d can't open sessions in that folder"
    );
    assert_eq!(
        refused(&b, &mut st, by_project_as("Kiln", "acct-nobody")),
        "there's no account called acct-nobody"
    );
}

/// What `worktree.accounts` says for `folder`: its `pick` and its `accounts`.
fn accounts_at(b: &TypicalBrain, st: &mut State, folder: &Path) -> (Option<String>, Vec<String>) {
    let op = Op::WorktreeAccounts {
        folder: folder.to_path_buf(),
    };
    let fx = send(b, st, 1, op);
    assert!(changes(&fx).is_empty(), "{fx:?}");
    let answers = replies(&fx);
    let [(_, Ok(done))] = answers.as_slice() else {
        panic!("one answer, got {answers:?}");
    };
    let pick = done.data["pick"].as_str().map(String::from);
    let list = done.data["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_string())
        .collect();
    (pick, list)
}

#[test]
fn the_accounts_are_the_rules_pick_first_then_the_others_in_config_order() {
    let (b, mut st) = typical_under(&two_with_default());
    let dir = kiln(&b, &mut st);
    // open_account is acct-a, and nothing earlier in the rule applies.
    let (pick, list) = accounts_at(&b, &mut st, &dir);
    assert_eq!(pick.as_deref(), Some("acct-a"));
    assert_eq!(list, ["acct-a", "acct-b"]);
    // The project's latest session is under acct-b: it is the pick, and comes first.
    session_of(&b, &mut st, "acct-b", &dir, 10);
    let (pick, list) = accounts_at(&b, &mut st, &dir);
    assert_eq!(pick.as_deref(), Some("acct-b"));
    assert_eq!(list, ["acct-b", "acct-a"]);
}

#[test]
fn the_accounts_with_no_pick_are_those_open_would_take() {
    // Two accounts, no default, no session: the rule refuses, but both could open there.
    let (b, mut st) = typical_under(TWO_NO_DEFAULT);
    let dir = kiln(&b, &mut st);
    let (pick, list) = accounts_at(&b, &mut st, &dir);
    assert_eq!(pick, None);
    assert_eq!(list, ["acct-a", "acct-b"]);
}

#[test]
fn the_accounts_leave_out_those_that_cant_open_there() {
    let (b, mut st) = typical_under(DEFAULT_CANT_OPEN_HERE);
    let dir = kiln(&b, &mut st);
    // acct-d is the open_account but may only work in Lantern: the rule refuses, and only
    // acct-a is offered.
    let (pick, list) = accounts_at(&b, &mut st, &dir);
    assert_eq!(pick, None);
    assert_eq!(list, ["acct-a"]);
    // In Lantern's folder both can open; Lantern's own sessions decide the pick, which leads.
    let (pick, list) = accounts_at(&b, &mut st, &lantern(&b));
    assert_eq!(pick.as_deref(), list.first().map(String::as_str));
    let mut both = list.clone();
    both.sort();
    assert_eq!(both, ["acct-a", "acct-d"]);
}

#[test]
fn the_accounts_of_a_folder_outside_the_brain_are_refused() {
    let (b, mut st) = typical();
    let op = Op::WorktreeAccounts {
        folder: b.home.join("elsewhere"),
    };
    let fx = send(&b, &mut st, 1, op);
    assert!(matches!(replies(&fx).as_slice(), [(_, Err(_))]), "{fx:?}");
}
