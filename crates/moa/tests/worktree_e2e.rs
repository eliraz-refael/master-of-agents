//! A new session in a new git worktree, end to end: `Ctrl-a w` and the tree's `w` open the
//! new-worktree popup, which asks moa for the worktree; and `moactl worktree new` does the
//! same. On a TempBrain's own terminal server, with a real daemon, real panels, fake-claude
//! sessions and real git repositories made under the test's root. Keys are typed on the
//! terminal as a user types them; a popup is no pane, so what it draws is read from the
//! terminal's screen. Every wait is for what tmux shows or moa says, never a fixed time.

mod common;

use std::path::{Path, PathBuf};

use moa_testkit::{
    FAKE_CODEX_LAUNCH, FakeStep, fake_claude, fake_codex, git, git_repo, wait_for, write_script,
};
use serde_json::Value;

use common::screen::Screen;
use common::*;

/// The title tmux draws on the new-worktree popup's border.
const TITLE: &str = "⑂ new worktree";

/// What the popup draws on its name line's hint while it can be typed in.
const READY: &str = "↵ create · tab project · esc cancel";

/// The name line's hint while the popup has accounts to step through.
const READY_ACCOUNTS: &str = "↵ create · tab project · ⇧tab account · esc cancel";

/// What the terminal sends for Shift-Tab.
const SHIFT_TAB: &[u8] = b"\x1b[Z";

/// `<root>/work/<name>`: a repository on `main` whose one commit holds fake-claude's script
/// (its start hook, then it hangs), so a session in any worktree of it starts and stays, as
/// one `open_session` starts in the main checkout. Its canonical folder.
fn repo(r: &Rig, name: &str) -> PathBuf {
    let dir = git_repo(&r.tb.root().join("work").join(name));
    write_script(&dir, &[start_hook(), FakeStep::Hang]);
    git(&dir, &["add", ".fake-claude.jsonl"]);
    git(&dir, &["commit", "--quiet", "-m", "the agent's script"]);
    dir
}

/// A second local repository, `<root>/origins/<name>.git`, made `dir`'s `origin` and fetched,
/// so `origin/main` is there.
fn with_origin(r: &Rig, dir: &Path, name: &str) -> PathBuf {
    let origin = r.tb.root().join("origins").join(format!("{name}.git"));
    let from = dir.display().to_string();
    let to = origin.display().to_string();
    git(r.tb.root(), &["clone", "--bare", "--quiet", &from, &to]);
    git(dir, &["remote", "add", "origin", &to]);
    git(dir, &["fetch", "--quiet", "origin"]);
    origin
}

/// `lantern`: a repository with an `origin`, made a project of this brain.
fn lantern(r: &Rig) -> PathBuf {
    let dir = repo(r, "lantern");
    with_origin(r, &dir, "lantern");
    let path = dir.display().to_string();
    moactl_ok(&r.tb, &r.term, &["project", "lantern", "--add", &path]);
    dir
}

/// Where a worktree named `name` of the repository at `main` goes.
fn worktree_of(main: &Path, name: &str) -> PathBuf {
    main.join(".claude/worktrees").join(name)
}

/// What a checkout looks like to git: its branch and its `git status`.
fn checkout(dir: &Path) -> (String, String) {
    (
        git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]),
        git(dir, &["status", "--porcelain", "--untracked-files=all"]),
    )
}

/// The stand-in agent's scratch file. fake-claude writes it into its folder after each
/// `SessionStart` hook has run: so after moa heard the start (`open_session` waits for that),
/// and after `moactl worktree new` answered (its tab is up before the agent starts), on the
/// agent's own schedule. Untracked, `git status` lists it once it is there.
const STAND_IN_FILE: &str = ".fake-claude.context";

/// A checkout as git saw it once the stand-in agent working in it had settled, to check that
/// nothing in it changes: its branch, and every tracked and untracked file.
struct Before {
    dir: PathBuf,
    seen: (String, String),
}

impl Before {
    /// Waits until the stand-in agent in `dir` has written its scratch file
    /// ([`STAND_IN_FILE`]), then takes git's picture of `dir`: the agent adds nothing more
    /// there while it hangs, so the picture can't change by itself afterwards.
    #[track_caller]
    fn settled(r: &Rig, dir: &Path) -> Before {
        let file = dir.join(STAND_IN_FILE);
        let written = wait_for(SHOWS, || file.exists().then_some(()));
        assert!(
            written.is_some(),
            "the agent in {} never wrote {STAND_IN_FILE}\n{}",
            dir.display(),
            what_happened(&r.tb, &r.term)
        );
        Before {
            dir: dir.to_path_buf(),
            seen: checkout(dir),
        }
    }

    /// git sees `dir` as it did: `what` says which checkout changed.
    #[track_caller]
    fn unchanged(&self, what: &str) {
        assert_eq!(checkout(&self.dir), self.seen, "{what}");
    }
}

/// The worktrees git lists for the repository at `main`, canonical.
fn worktrees(main: &Path) -> Vec<PathBuf> {
    git(main, &["worktree", "list", "--porcelain"])
        .lines()
        .filter_map(|l| l.strip_prefix("worktree "))
        .map(|p| moa_platform::canonical(Path::new(p)))
        .collect()
}

/// The session titled `title` in `moa ls --json`: its id and folder, once it is listed.
#[track_caller]
fn session_titled(r: &Rig, title: &str) -> (String, PathBuf) {
    let found = wait_for(SHOWS, || {
        let o = run(&r.tb, &["--json", "ls"], &[]);
        let rows: Value = serde_json::from_str(&out(&o)).ok()?;
        rows.as_array()?.iter().find_map(|row| {
            (row["title"] == title).then(|| {
                let id = row["id"].as_str()?.to_string();
                let cwd = row["cwd"].as_str()?;
                Some((id, moa_platform::canonical(Path::new(cwd))))
            })?
        })
    });
    found.unwrap_or_else(|| {
        panic!(
            "no session titled {title:?}: {}\n{}",
            out(&run(&r.tb, &["ls"], &[])),
            what_happened(&r.tb, &r.term)
        )
    })
}

/// Whether a session titled `title` is listed.
fn has_session(r: &Rig, title: &str) -> bool {
    let o = run(&r.tb, &["--json", "ls"], &[]);
    let rows: Value = serde_json::from_str(&out(&o)).unwrap();
    rows.as_array()
        .unwrap()
        .iter()
        .any(|row| row["title"] == title)
}

/// `moa sql`'s rows for `query`, under its header line.
fn sql(r: &Rig, query: &str) -> Vec<String> {
    let o = run(&r.tb, &["sql", query], &[]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    out(&o).lines().skip(1).map(str::to_string).collect()
}

/// Brings session `id`'s tab to the terminal (`moactl focus`), so a key is pressed in it;
/// its pane.
#[track_caller]
fn to_tab(r: &Rig, id: &str) -> String {
    let pane = session_pane(&r.tb, &r.term, id);
    moactl_ok(&r.tb, &r.term, &["focus", id]);
    shown_becomes(r, &pane);
    pane
}

/// Waits until the terminal shows `pane`.
#[track_caller]
fn shown_becomes(r: &Rig, pane: &str) {
    let shown = wait_for(SHOWS, || {
        (r.client_pane().as_deref() == Some(pane)).then_some(())
    });
    assert!(
        shown.is_some(),
        "the terminal never showed {pane}\n{}",
        what_happened(&r.tb, &r.term)
    );
}

/// The popup's words, each run of white space one space: a line it wraps is read whole.
fn popup_words(r: &Rig) -> Option<String> {
    let inside = popup_text(&r.term, TITLE)?;
    Some(inside.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Waits until the popup shows each of `texts`, read across the lines it wraps over.
#[track_caller]
fn popup_says(r: &Rig, texts: &[&str]) {
    let seen = wait_for(SHOWS, || {
        let words = popup_words(r)?;
        texts.iter().all(|t| words.contains(t)).then_some(())
    });
    assert!(
        seen.is_some(),
        "the popup never said {texts:?}; the terminal shows:\n{}\n{}",
        Screen::of(&r.term).text(),
        what_happened(&r.tb, &r.term)
    );
}

/// `press` opens the popup: its panel is connected to moa, and it draws each of `shows` and
/// the name line's hint, so what is typed next goes into the name.
#[track_caller]
fn popup_opens(r: &Rig, press: impl Fn(), shows: &[&str]) {
    press();
    let up = wait_for(SHOWS, || (popups(&r.tb, "worktree") == 1).then_some(()));
    assert!(
        up.is_some(),
        "the new-worktree popup never connected: {:?}\n{}",
        panels(&r.tb),
        what_happened(&r.tb, &r.term)
    );
    popup_shows(&r.term, TITLE, shows);
}

/// The popup is gone: its panel left moa, and tmux closed it, off the terminal's screen.
#[track_caller]
fn popup_goes(r: &Rig) {
    let gone = wait_for(SHOWS, || (popups(&r.tb, "worktree") == 0).then_some(()));
    assert!(
        gone.is_some(),
        "the new-worktree popup never closed\n{}",
        what_happened(&r.tb, &r.term)
    );
    popup_closes(&r.tb, &r.term, TITLE);
    let log = popup_log(&r.tb, "worktree");
    assert!(
        !log.iter().any(|l| l.starts_with("panicked")),
        "the popup panicked: {log:?}"
    );
}

/// Types `name` into the popup's name line, once its preview shows the branch it makes.
#[track_caller]
fn name_typed(r: &Rig, name: &str, branch: &str) {
    r.term.press(name.as_bytes());
    popup_says(r, &[&format!("branch {branch}, from the main branch")]);
}

/// Waits until `dir` is a worktree of the repository at `main` on branch `branch`.
#[track_caller]
fn is_worktree_on(main: &Path, dir: &Path, branch: &str) {
    let listed = wait_for(SHOWS, || {
        worktrees(main).iter().any(|w| w == dir).then_some(())
    });
    assert!(
        listed.is_some(),
        "{} isn't a worktree of {}: {:?}",
        dir.display(),
        main.display(),
        worktrees(main)
    );
    assert_eq!(
        git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
        branch
    );
}

/// `Ctrl-a w` in a session's tab opens the popup on that session's project; a typed name
/// and Enter make the worktree under the main checkout, on its own branch, and open a session
/// in it, titled after the branch, whose tab comes up. The first session's folder, branch and
/// `git status` don't change, and moa records the worktree as yours.
#[test]
fn ctrl_a_w_makes_a_worktree_and_opens_its_session() {
    let r = rig();
    let main = lantern(&r);
    let first = open_session(&r.tb, &r.term, "lantern", "Lamp", None);
    assert_eq!(first.dir, main);
    to_tab(&r, &first.id);
    let before = Before::settled(&r, &main);

    popup_opens(&r, || r.key("w"), &["project › lantern", READY]);
    name_typed(&r, "toast width", "toast-width");
    r.term.press(ENTER);
    popup_goes(&r);

    let (id, cwd) = session_titled(&r, "toast-width");
    let dir = worktree_of(&main, "toast-width");
    assert_eq!(cwd, moa_platform::canonical(&dir));
    is_worktree_on(&main, &cwd, "toast-width");
    let pane = session_pane(&r.tb, &r.term, &id);
    shown_becomes(&r, &pane);

    assert_eq!(
        ls_row(&r.tb, &first.id).unwrap()["cwd"],
        main.display().to_string()
    );
    before.unchanged("the first checkout changed");
    assert_eq!(sql(&r, "select created_by from workspaces"), ["you"]);
}

/// A repository under the brain's folders that is no project is found by typing in the
/// popup's search; the worktree is made there, and the repository becomes a project.
#[test]
fn another_project_is_found_by_typing() {
    let r = rig();
    lantern(&r);
    let kite = repo(&r, "kite");
    let o = run_exe(
        &r.tb,
        &moactl(&r.tb),
        &["project", "kite"],
        &[("MOA_BRAIN", B)],
    );
    assert!(
        !o.status.success(),
        "kite is a project already: {}",
        out(&o)
    );
    let first = open_session(&r.tb, &r.term, "lantern", "Lamp", None);
    to_tab(&r, &first.id);

    popup_opens(&r, || r.key("w"), &["project › lantern", READY]);
    r.term.press(b"\t");
    r.term.press(b"kit");
    // The walk's folder is canonical: on macOS `/tmp` is `/private/tmp`, so the root (the
    // test's home) isn't written `~` there. Its end is read.
    popup_shows(&r.term, TITLE, &[" kite  ", "/work/kite"]);
    r.term.press(ENTER);
    popup_shows(&r.term, TITLE, &["project › kite", READY]);
    name_typed(&r, "x", "x");
    r.term.press(ENTER);
    popup_goes(&r);

    let (_, cwd) = session_titled(&r, "x");
    assert_eq!(cwd, moa_platform::canonical(&worktree_of(&kite, "x")));
    is_worktree_on(&kite, &cwd, "x");
    let shown = moactl_ok(&r.tb, &r.term, &["project", "kite"]);
    assert!(shown.contains("kite"), "{shown}");
}

/// A name whose branch exists is refused: the popup stays open and says why, and Esc closes
/// it. Nothing is made: no folder, no worktree, no record, no session.
#[test]
fn a_taken_name_stays_open_and_says_why() {
    let r = rig();
    let main = lantern(&r);
    git(&main, &["branch", "dup"]);
    let first = open_session(&r.tb, &r.term, "lantern", "Lamp", None);
    to_tab(&r, &first.id);
    let before = Before::settled(&r, &main);

    popup_opens(&r, || r.key("w"), &["project › lantern", READY]);
    name_typed(&r, "dup", "dup");
    r.term.press(ENTER);
    popup_says(&r, &["the branch dup already exists", READY]);
    assert_eq!(popups(&r.tb, "worktree"), 1, "the popup closed");
    r.term.press(ESC);
    popup_goes(&r);

    assert!(!worktree_of(&main, "dup").exists(), "the folder was made");
    assert_eq!(worktrees(&main), std::slice::from_ref(&main));
    assert_eq!(sql(&r, "select count(*) from workspaces"), ["0"]);
    assert!(!has_session(&r, "dup"), "a session was opened");
    before.unchanged("the checkout changed");
}

/// The tree's `w` on a session's row opens the popup for that session's project.
#[test]
fn w_in_the_tree_opens_it_for_that_row() {
    let r = rig();
    lantern(&r);
    open_session(&r.tb, &r.term, "lantern", "Lamp", None);
    let tree = cockpit_panes(&r.tb)
        .into_iter()
        .find(|p| p.tag == "tree")
        .expect("the cockpit's tree");
    select_row(&r.tb, &tree.id, "Lamp");
    let press = || {
        tmux(&r.tb, &["send-keys", "-t", &tree.id, "w"]);
    };
    popup_opens(&r, press, &["project › lantern", READY]);
    r.term.press(ESC);
    popup_goes(&r);
}

/// The main menu's entry, from a session's tab, opens the popup in that tab's folder: it
/// starts on the session's project, ready for a name. Esc closes it, and nothing is made.
#[test]
fn the_menu_entry_opens_it_where_you_are() {
    let r = rig();
    let main = lantern(&r);
    let first = open_session(&r.tb, &r.term, "lantern", "Lamp", None);
    to_tab(&r, &first.id);
    let before = Before::settled(&r, &main);

    let press = || {
        r.key(" ");
        screen_shows(&r.term, &["New worktree session…"], true);
        r.term.press(b"w");
    };
    popup_opens(&r, press, &["project › lantern", READY]);
    r.term.press(ESC);
    popup_goes(&r);

    assert_eq!(worktrees(&main), std::slice::from_ref(&main));
    assert!(
        !main.join(".claude/worktrees").exists(),
        "a worktree folder was made"
    );
    assert_eq!(sql(&r, "select count(*) from workspaces"), ["0"]);
    before.unchanged("the checkout changed");
}

/// `moactl worktree new` makes the worktree and its session, and says what it made.
#[test]
fn moactl_worktree_new_does_the_same() {
    let r = rig();
    let main = lantern(&r);
    let said = moactl_ok(
        &r.tb,
        &r.term,
        &["worktree", "new", "lantern", "from-cli", "--bg"],
    );
    let want = "worktree from-cli created from origin/main at \
                ~/work/lantern/.claude/worktrees/from-cli · opened from-cli with acct-a in ";
    assert!(said.starts_with(want), "{said}");
    let dir = moa_platform::canonical(&worktree_of(&main, "from-cli"));
    is_worktree_on(&main, &dir, "from-cli");
    let (_, cwd) = session_titled(&r, "from-cli");
    assert_eq!(cwd, dir);
}

/// A fetch that fails doesn't stop the work, but the answer says so: the popup stays open
/// showing it, until Enter closes it. The worktree and its session are made.
#[test]
fn a_fetch_that_fails_is_said_before_the_popup_closes() {
    let r = rig();
    let main = lantern(&r);
    let nowhere = r.tb.root().join("nowhere").display().to_string();
    git(&main, &["remote", "set-url", "origin", &nowhere]);
    let first = open_session(&r.tb, &r.term, "lantern", "Lamp", None);
    to_tab(&r, &first.id);

    popup_opens(&r, || r.key("w"), &["project › lantern", READY]);
    name_typed(&r, "offline", "offline");
    r.term.press(ENTER);
    popup_says(
        &r,
        &[
            "worktree offline created from origin/main",
            "fetch failed",
            "↵ close",
        ],
    );
    assert_eq!(popups(&r.tb, "worktree"), 1, "the popup closed");
    r.term.press(ENTER);
    popup_goes(&r);

    let (_, cwd) = session_titled(&r, "offline");
    assert_eq!(cwd, moa_platform::canonical(&worktree_of(&main, "offline")));
    is_worktree_on(&main, &cwd, "offline");
}

/// The everyday case: `Ctrl-a w` from a session that is itself in a worktree starts on the
/// same project, and the second worktree goes beside the first, under the main checkout,
/// never inside the first.
#[test]
fn ctrl_a_w_from_a_session_in_a_worktree_stays_in_the_project() {
    let r = rig();
    let main = lantern(&r);
    moactl_ok(
        &r.tb,
        &r.term,
        &["worktree", "new", "lantern", "first", "--bg"],
    );
    let (id, cwd) = session_titled(&r, "first");
    assert_eq!(cwd, moa_platform::canonical(&worktree_of(&main, "first")));
    to_tab(&r, &id);
    let before = Before::settled(&r, &cwd);

    popup_opens(&r, || r.key("w"), &["project › lantern", READY]);
    name_typed(&r, "second", "second");
    r.term.press(ENTER);
    popup_goes(&r);

    let (_, second) = session_titled(&r, "second");
    assert_eq!(
        second,
        moa_platform::canonical(&worktree_of(&main, "second"))
    );
    is_worktree_on(&main, &second, "second");
    assert!(
        !worktree_of(&cwd, "second").exists(),
        "made inside the first"
    );
    before.unchanged("the first worktree changed");
}

/// With two accounts that can open sessions there, the popup shows the account moa would
/// pick, Shift-Tab steps to the other, and the worktree's session opens under the one shown.
#[test]
fn shift_tab_chooses_the_account_the_session_opens_under() {
    let more = format!(
        "\n[accounts.acct-b]\nkind = \"claude\"\nstore = \"~/.claude-b\"\nlauncher = \"{}\"\n",
        fake_claude().display()
    );
    let r = rig_with(TERM_SIZE, &more);
    std::fs::create_dir_all(r.tb.root().join(".claude-b")).unwrap();
    let main = lantern(&r);
    // Lantern's first session is under acct-a, the brain's account: the rule's pick.
    let first = open_session(&r.tb, &r.term, "lantern", "Lamp", None);
    to_tab(&r, &first.id);

    popup_opens(
        &r,
        || r.key("w"),
        &["project › lantern", "account › acct-a", READY_ACCOUNTS],
    );
    r.term.press(SHIFT_TAB);
    popup_says(&r, &["account › acct-b"]);
    name_typed(&r, "other account", "other-account");
    r.term.press(ENTER);
    popup_goes(&r);

    let (id, cwd) = session_titled(&r, "other-account");
    is_worktree_on(&main, &cwd, "other-account");
    assert_eq!(ls_row(&r.tb, &id).unwrap()["account"], "acct-b");
    assert_eq!(ls_row(&r.tb, &first.id).unwrap()["account"], "acct-a");
}

/// A Codex account that can open sessions is listed beside the Claude one: Shift-Tab steps to
/// it, and the worktree's session opens Codex in the worktree. Codex's trust is keyed on the
/// main checkout, so the new worktree needs no entry of its own and shows `not started yet`.
#[test]
fn the_popup_lists_a_codex_account_and_opens_codex_in_the_worktree() {
    let more = format!(
        "\n[accounts.acct-c]\nkind = \"codex\"\nstore = \"~/.codex-c\"\nlauncher = \"{}\"\n",
        fake_codex().display()
    );
    let r = rig_with(TERM_SIZE, &more);
    let store = r.tb.root().join(".codex-c");
    std::fs::create_dir_all(&store).unwrap();
    let main = lantern(&r);
    std::fs::write(
        store.join("config.toml"),
        format!(
            "[projects.\"{}\"]\ntrust_level = \"trusted\"\n",
            main.display()
        ),
    )
    .unwrap();
    let first = open_session(&r.tb, &r.term, "lantern", "Lamp", None);
    to_tab(&r, &first.id);

    popup_opens(
        &r,
        || r.key("w"),
        &["project › lantern", "account › acct-a", READY_ACCOUNTS],
    );
    r.term.press(SHIFT_TAB);
    popup_says(&r, &["account › acct-c"]);
    name_typed(&r, "codex try", "codex-try");
    r.term.press(ENTER);
    popup_goes(&r);

    let (id, cwd) = session_titled(&r, "codex-try");
    is_worktree_on(&main, &cwd, "codex-try");
    let seen = wait_for(SHOWS, || {
        let row = ls_row(&r.tb, &id)?;
        (row["display"] == "idle" && row["why"] == "not started yet").then_some(row)
    });
    let row = seen.unwrap_or_else(|| {
        panic!(
            "never idle, not started yet: {:?}\n{}",
            ls_row(&r.tb, &id),
            what_happened(&r.tb, &r.term)
        )
    });
    assert_eq!(row["account"], "acct-c", "{row}");
    let launched = wait_for(SHOWS, || cwd.join(FAKE_CODEX_LAUNCH).exists().then_some(()));
    assert!(
        launched.is_some(),
        "fake-codex never started in {}",
        cwd.display()
    );
}
