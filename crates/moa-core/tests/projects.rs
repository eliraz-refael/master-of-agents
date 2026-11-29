//! `project show|add` on the typical brain (today is Sunday 2026-11-15, noon in New York).

mod common;

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use jiff::civil::date;
use moa_core::Now;
use moa_core::change::Change;
use moa_core::config::{BrainConfig, BrainName, Config};
use moa_core::effect::{Effect, Input, Publish, handle_checked, reply_of};
use moa_core::hook::HookKind;
use moa_core::model::{ProjectId, ProjectStatus, SessionId};
use moa_core::op::{ConnId, Done, Op, ReqId};
use moa_core::publish::CoreEvent;
use moa_core::state::{CallerInfo, Deps, Snapshot, State};
use moa_testkit::brain::{TypicalBrain, run};
use moa_testkit::ids::*;

use common::{PLUGIN, changes, envelope, link_up, send};

fn typical() -> (TypicalBrain, State) {
    let b = TypicalBrain::new();
    let st = b.state();
    (b, st)
}

fn ok(st: &mut State, op: Op, now: &Now) -> Done {
    run(st, op, now).unwrap()
}

fn err(st: &mut State, op: Op, now: &Now) -> String {
    run(st, op, now).unwrap_err().0
}

fn effects(st: &mut State, op: Op, now: &Now) -> Vec<Effect> {
    handle_checked(
        st,
        Input::Client {
            conn: ConnId(1),
            req: ReqId(1),
            caller: CallerInfo::default(),
            op,
        },
        now.clone(),
    )
}

fn activity_texts(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Persist(c) => Some(c.iter()),
            _ => None,
        })
        .flatten()
        .filter_map(|c| match c {
            Change::Activity(a) => Some(a.text.clone()),
            _ => None,
        })
        .collect()
}

fn ui_texts(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Publish(Publish::Event(CoreEvent::Ui { text })) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn persisted(fx: &[Effect]) -> bool {
    fx.iter().any(|e| matches!(e, Effect::Persist(_)))
}

fn show(name: &str) -> Op {
    Op::ProjectShow { name: name.into() }
}

fn add(name: &str, path: &Path, summary: Option<&str>) -> Op {
    Op::ProjectAdd {
        name: name.into(),
        path: path.to_path_buf(),
        summary: summary.map(Into::into),
    }
}

fn sid(st: &State, conv: &str) -> SessionId {
    st.resolve(conv).unwrap()
}

// ---------- show ----------

#[test]
fn project_show_matches_the_spike_layout() {
    let (b, mut st) = typical();
    let d = ok(&mut st, show("Lantern"), &b.now());
    // The temp dir is random; the layout is what the snapshot pins.
    let text = d.text.replace(b.home.to_str().unwrap(), "<home>");
    assert!(
        text.starts_with(
            "Lantern [active] <home>/private/lantern  last activity 2026-11-15\nA small lamp controller\n"
        ),
        "{text}"
    );
    insta::assert_snapshot!("project_show_lantern", text);
    assert_eq!(d.data["project"]["name"], "Lantern");
    assert_eq!(d.data["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(d.data["sessions"].as_array().unwrap().len(), 4);
    assert_eq!(d.data["notes"].as_array().unwrap().len(), 2);
}

#[test]
fn project_show_by_substring() {
    let (b, mut st) = typical();
    let now = b.now();
    let d = ok(&mut st, show("tide"), &now);
    let text = d.text.replace(b.home.to_str().unwrap(), "<home>");
    assert!(
        text.starts_with("Tidepool [idea] <home>/private/tidepool  last activity -\n\n"),
        "{text}"
    );
    assert!(text.contains("\n  task #3 Survey the tide flats [blocked] blocked on a permit"));
    assert!(text.contains("\n  note (thread-summary) Talked through the harbour layout"));
    // An exact name beats a substring match; case doesn't matter.
    assert!(
        ok(&mut st, show("DRIFTWOOD"), &now)
            .text
            .starts_with("Driftwood [paused] -  last activity 2026-10-20\nShelved for now")
    );
    // The lowest id wins among several substring matches.
    assert!(ok(&mut st, show("t"), &now).text.starts_with("Lantern "));
    // Spaces around the name don't matter, and spaces alone match nothing.
    assert!(
        ok(&mut st, show("  driftwood "), &now)
            .text
            .starts_with("Driftwood [paused]")
    );
    assert_eq!(err(&mut st, show("   "), &now), "no project matches '   '");
}

#[test]
fn no_project_matches() {
    let (b, mut st) = typical();
    assert_eq!(
        err(&mut st, show("nope"), &b.now()),
        "no project matches 'nope'"
    );
    assert_eq!(err(&mut st, show(""), &b.now()), "no project matches ''");
}

// ---------- add ----------

/// The Typical sessions all work in `<home>/private/lantern`.
fn lantern(b: &TypicalBrain) -> PathBuf {
    b.home.join("private").join("lantern")
}

#[test]
fn project_add_links_sessions_and_logs() {
    let (b, mut st) = typical();
    let now = b.now();
    assert!(
        st.sessions()
            .all(|s| s.cwd.as_deref() == lantern(&b).to_str())
    );
    let harbour = lantern(&b).join("harbour");
    let fx = effects(&mut st, add("Harbour", &harbour, Some("Boats")), &now);
    assert_eq!(
        reply_of(&fx).unwrap().as_ref().unwrap().text,
        format!("project Harbour added for {}", harbour.display())
    );
    assert_eq!(
        ui_texts(&fx),
        [format!("new project Harbour ({})", harbour.display())]
    );
    assert!(activity_texts(&fx).contains(&"new project Harbour (active)".to_string()));
    let p = st.projects().find(|p| p.name == "Harbour").unwrap();
    assert_eq!(p.id.0, 4);
    assert_eq!(p.status, ProjectStatus::Active);
    assert_eq!(p.summary.as_deref(), Some("Boats"));
    assert_eq!(p.last_activity_on, Some(date(2026, 11, 15)));
    assert_eq!((p.created_at, p.updated_at), (now.wall, now.wall));
    assert_eq!(p.path.as_deref(), harbour.to_str());

    // A fresh brain: the whole of `private` takes the three sessions with no project.
    let (b, mut st) = typical();
    let private = b.home.join("private");
    let fx = effects(&mut st, add("Shore", &private, None), &now);
    let d = reply_of(&fx).unwrap().as_ref().unwrap();
    assert_eq!(
        d.text,
        format!(
            "project Shore added for {}; 3 sessions linked",
            private.display()
        )
    );
    let want: Vec<SessionId> = [S2_IDLE, S7_ELSEWHERE, S8_CODEX]
        .iter()
        .map(|c| sid(&st, c))
        .collect();
    let mut got: Vec<SessionId> = serde_json::from_value(d.data["linked"].clone()).unwrap();
    got.sort();
    let mut want_sorted = want.clone();
    want_sorted.sort();
    assert_eq!(got, want_sorted);
    let texts = activity_texts(&fx);
    for c in [S2_IDLE, S7_ELSEWHERE, S8_CODEX] {
        let line = format!("linked session {} → Shore", &c[..8]);
        assert_eq!(texts.iter().filter(|t| **t == line).count(), 1, "{line}");
        assert_eq!(
            st.session(sid(&st, c)).unwrap().project_id.map(|p| p.0),
            Some(4)
        );
    }
    // S1 keeps Lantern.
    assert_eq!(
        st.session(sid(&st, S1_WORKING))
            .unwrap()
            .project_id
            .map(|p| p.0),
        Some(1)
    );
    assert!(texts.contains(&"new project Shore (active)".to_string()));
    assert_eq!(
        ui_texts(&fx),
        [format!("new project Shore ({})", private.display())]
    );
    assert_eq!(texts.len(), 5);
}

#[test]
fn one_linked_session_reads_in_the_singular() {
    let b = TypicalBrain::new();
    let mut snapshot = b.snapshot();
    // Only S2 is left without a project.
    let s2 = b.state().resolve(S2_IDLE).unwrap();
    for s in &mut snapshot.sessions {
        if s.id != s2 && s.project_id.is_none() {
            s.project_id = Some(ProjectId(1));
        }
    }
    let mut st = State::new(BrainName::default_brain(), b.config());
    handle_checked(&mut st, Input::Startup(Box::new(snapshot)), b.now());
    let path = b.home.join("private");
    let text = ok(&mut st, add("Shore", &path, None), &b.now()).text;
    assert_eq!(
        text,
        format!(
            "project Shore added for {}; 1 session linked",
            path.display()
        )
    );
}

#[test]
fn project_add_checks_the_folder_by_whole_components() {
    let (b, mut st) = typical();
    let now = b.now();
    let outside = b.home.join("private2").join("x");
    let fx = effects(&mut st, add("Out", &outside, None), &now);
    assert_eq!(
        reply_of(&fx).unwrap().as_ref().unwrap_err().0,
        format!(
            "{} isn't in this brain's folders; this brain doesn't track it",
            outside.display()
        )
    );
    assert!(!persisted(&fx));
    assert!(st.projects().all(|p| p.name != "Out"));
    // Not absolute, or climbing out with `..`, doesn't count either.
    for bad in [
        PathBuf::from("private/x"),
        b.home.join("private/../private2"),
    ] {
        assert!(
            err(&mut st, add("Out", &bad, None), &now).ends_with("this brain doesn't track it")
        );
    }
    // The folder itself is fine.
    let private = b.home.join("private");
    assert!(run(&mut st, add("Whole", &private, None), &now).is_ok());
}

#[test]
fn a_brain_with_no_folders_says_so() {
    let b = TypicalBrain::new();
    let mut st = State::new(BrainName::default_brain(), Config::default());
    handle_checked(&mut st, Input::Startup(Box::new(b.snapshot())), b.now());
    assert_eq!(
        err(
            &mut st,
            add("Any", &b.home.join("private/a"), None),
            &b.now()
        ),
        "the default brain has no folders yet; add them to moa.toml"
    );
}

#[test]
fn project_add_refuses_duplicates() {
    let (b, mut st) = typical();
    let now = b.now();
    let fresh = b.home.join("private").join("fresh");
    let e = format!(
        "there's already a project named 'lantern' or for {}",
        fresh.display()
    );
    assert_eq!(err(&mut st, add("lantern", &fresh, None), &now), e);
    // The same name in other letters, and in upper case.
    assert!(err(&mut st, add("TIDEPOOL", &fresh, None), &now).starts_with("there's already"));
    let theirs = lantern(&b);
    assert_eq!(
        err(&mut st, add("New name", &theirs, None), &now),
        format!(
            "there's already a project named 'New name' or for {}",
            theirs.display()
        )
    );
    assert_eq!(st.projects().count(), 3);
    // A refusal changes nothing: the same add with a free name and path works.
    assert!(run(&mut st, add("Fresh", &fresh, None), &now).is_ok());
}

#[test]
fn a_project_needs_a_name() {
    let (b, mut st) = typical();
    assert_eq!(
        err(
            &mut st,
            add("  ", &b.home.join("private/z"), None),
            &b.now()
        ),
        "a project needs a name"
    );
}

/// `default = ["~"]` beside `work = ["~/work"]`: the most specific folder owns a path.
fn nested(b: &TypicalBrain) -> Config {
    let mut c = Config::default();
    c.brains.insert(
        BrainName::default_brain(),
        BrainConfig {
            folders: vec![b.home.clone()],
            ..BrainConfig::default()
        },
    );
    c.brains.insert(
        BrainName::parse("work").unwrap(),
        BrainConfig {
            folders: vec![b.home.join("work")],
            ..BrainConfig::default()
        },
    );
    c
}

fn brain_state(b: &TypicalBrain, brain: &str, config: Config) -> State {
    let mut st = State::new(BrainName::parse(brain).unwrap(), config);
    handle_checked(&mut st, Input::Startup(Box::new(b.snapshot())), b.now());
    st
}

#[test]
fn project_add_refuses_a_folder_a_more_specific_brain_owns() {
    let b = TypicalBrain::new();
    let now = b.now();
    let foo = b.home.join("work").join("foo");

    let mut default = brain_state(&b, "default", nested(&b));
    let fx = effects(&mut default, add("Foo", &foo, None), &now);
    assert_eq!(
        reply_of(&fx).unwrap().as_ref().unwrap_err().0,
        format!(
            "{} belongs to the work brain; add it from there",
            foo.display()
        )
    );
    assert!(!persisted(&fx));
    assert!(default.projects().all(|p| p.name != "Foo"));
    // The work folder itself is the work brain's too.
    assert!(
        err(&mut default, add("Work", &b.home.join("work"), None), &now)
            .ends_with("belongs to the work brain; add it from there")
    );
    // A lookalike sibling isn't inside `~/work`: it stays the default brain's.
    let work2 = b.home.join("work2").join("foo");
    assert!(run(&mut default, add("Work2", &work2, None), &now).is_ok());

    let mut work = brain_state(&b, "work", nested(&b));
    assert!(run(&mut work, add("Foo", &foo, None), &now).is_ok());
    // And the work brain can't take the default brain's folders through the nesting.
    assert_eq!(
        err(&mut work, add("Home", &b.home.join("notes"), None), &now),
        format!(
            "{} isn't in this brain's folders; this brain doesn't track it",
            b.home.join("notes").display()
        )
    );
}

// ---------- canonical folders (L14) ----------

thread_local! {
    /// Every path `counted` was asked for, in this test's thread.
    static CANONICAL_CALLS: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

/// The shell's canonical form, counted: `Deps.canonical` is a `fn`, so the count is a static.
fn counted(p: &Path) -> PathBuf {
    CANONICAL_CALLS.with(|c| c.borrow_mut().push(p.to_path_buf()));
    moa_platform::canonical(p)
}

/// The paths `counted` was asked for since the last call.
fn calls() -> Vec<PathBuf> {
    CANONICAL_CALLS.with(|c| std::mem::take(&mut *c.borrow_mut()))
}

/// Brain `default` over `~/private`, opening with `acct-a`.
const TOML: &str = r#"
[brains.default]
folders = ["~/private"]
open_account = "acct-a"

[accounts.acct-a]
kind = "claude"
store = "~/.claude-acct-a"
launcher = "/opt/claude"
"#;

/// `b` under [`TOML`], started from `snapshot` with the counting `canonical`, and what its
/// start said. The config's folders are made canonical first, as the daemon's config loader
/// does; the count starts at `Startup`.
fn counted_state(b: &TypicalBrain, snapshot: Snapshot) -> (State, Vec<Effect>) {
    let mut config = Config::parse(TOML, &b.home).unwrap();
    config.canonicalize_with(counted);
    let deps = Deps {
        canonical: counted,
        home: b.home.clone(),
        session_plugin: PathBuf::from(PLUGIN),
        ..Deps::default()
    };
    let mut st = State::new(BrainName::default_brain(), config).with_deps(deps);
    calls();
    let fx = handle_checked(&mut st, Input::Startup(Box::new(snapshot)), b.now());
    (st, fx)
}

fn open_op(path: &Path) -> Op {
    Op::SessionOpen {
        path: path.to_path_buf(),
        account: None,
        title: None,
        group: None,
        prompt: None,
        bg: false,
    }
}

/// The project of the one session the effects save.
fn opened_project(fx: &[Effect]) -> Option<ProjectId> {
    let sessions: Vec<_> = changes(fx)
        .into_iter()
        .filter_map(|c| match c {
            Change::Session(s) => Some(s.project_id),
            _ => None,
        })
        .collect();
    assert_eq!(sessions.len(), 1, "{fx:?}");
    sessions[0]
}

#[test]
fn canonical_runs_once_per_project_at_start() {
    let b = TypicalBrain::new();
    let (mut st, _) = counted_state(&b, b.snapshot());
    let stored: Vec<PathBuf> = st
        .projects()
        .filter_map(|p| p.path.as_deref().map(PathBuf::from))
        .collect();
    assert_eq!(
        stored.len(),
        2,
        "Lantern and Tidepool have folders, Driftwood none"
    );
    // Once per project with a folder, at `Startup`.
    let mut at_start = calls();
    at_start.sort();
    let mut want = stored.clone();
    want.sort();
    assert_eq!(at_start, want);
    for p in st.projects() {
        let want = p
            .path
            .as_deref()
            .map(|q| moa_platform::canonical(Path::new(q)));
        assert_eq!(
            st.project_dir(p.id).map(Path::to_path_buf),
            want,
            "{}",
            p.name
        );
    }

    // `project add` makes its typed path canonical, once, and no stored one again.
    let harbour = lantern(&b).join("harbour");
    ok(&mut st, add("Harbour", &harbour, None), &b.now());
    assert_eq!(calls(), std::slice::from_ref(&harbour));
    let id = st.projects().find(|p| p.name == "Harbour").unwrap().id;
    assert_eq!(
        st.project_dir(id),
        Some(moa_platform::canonical(&harbour).as_path())
    );
    // A refused duplicate is the same: its own path, once.
    let theirs = lantern(&b);
    assert!(err(&mut st, add("Again", &theirs, None), &b.now()).starts_with("there's already"));
    assert_eq!(calls(), std::slice::from_ref(&theirs));

    // A session opened in a project's folder finds it without making any stored folder
    // canonical.
    link_up(&b, &mut st);
    calls();
    let fx = send(&b, &mut st, 1, open_op(&theirs.join("src")));
    let lantern_id = st.projects().find(|p| p.name == "Lantern").unwrap().id;
    assert_eq!(opened_project(&fx), Some(lantern_id));
    let asked = calls();
    for folder in stored.iter().chain([&harbour]) {
        assert!(
            !asked.contains(folder),
            "{} again: {asked:?}",
            folder.display()
        );
    }
}

/// Roadmap slice 8, the third spelling: a project imported from the spike as
/// `<root>/link/lantern`, where `link` is a link to `real`, and a session in
/// `<root>/real/lantern/src` as the shell spells it.
fn third_spelling() -> (TypicalBrain, State, Vec<Effect>, PathBuf, ProjectId) {
    let b = TypicalBrain::new();
    let root = b.home.join("private");
    std::fs::create_dir_all(root.join("real/lantern/src")).unwrap();
    std::os::unix::fs::symlink("real", root.join("link")).unwrap();
    let linked = root.join("link/lantern");
    let mut snapshot = b.snapshot();
    let lantern = snapshot
        .projects
        .iter_mut()
        .find(|p| p.name == "Lantern")
        .unwrap();
    lantern.path = Some(linked.display().to_string());
    // Last active before today, so today's first hook in it saves the project's row again.
    lantern.last_activity_on = Some(date(2026, 11, 1));
    let id = lantern.id;
    let (st, fx) = counted_state(&b, snapshot);
    (b, st, fx, linked, id)
}

#[test]
fn the_third_spelling_links_its_session() {
    let (b, mut st, _, linked, lantern_id) = third_spelling();
    let root = b.home.join("private");
    // `/tmp` is itself a link on macOS: the shell's spelling starts `/private/tmp`.
    let real = std::fs::canonicalize(root.join("real/lantern")).unwrap();
    assert_eq!(st.project_dir(lantern_id), Some(real.as_path()));

    link_up(&b, &mut st);
    let fx = send(&b, &mut st, 1, open_op(&real.join("src")));
    assert_eq!(opened_project(&fx), Some(lantern_id));

    // Another spelling of the folder is the same project.
    let dotted = PathBuf::from(format!("{}/./link//lantern", root.display()));
    for again in [dotted, real.clone()] {
        assert_eq!(
            err(&mut st, add("Lamp", &again, None), &b.now()),
            format!(
                "there's already a project named 'Lamp' or for {}",
                real.display()
            ),
            "{}",
            again.display()
        );
    }
    assert!(st.projects().all(|p| p.name != "Lamp"));
    assert_eq!(
        st.projects()
            .find(|p| p.id == lantern_id)
            .unwrap()
            .path
            .as_deref(),
        linked.to_str()
    );
}

/// The day's first hook in a project saves its row with a new `last_activity_on` and the
/// same path: the canonical folder is kept, not replaced by the row's spike spelling.
#[test]
fn a_projects_folder_survives_its_daily_hook() {
    let (b, mut st, _, linked, lantern_id) = third_spelling();
    let real = std::fs::canonicalize(b.home.join("private/real/lantern")).unwrap();
    let hook = envelope(
        "",
        S1_WORKING,
        b.now().wall,
        1,
        HookKind::TurnStarted {
            prompt: "one".into(),
        },
    );
    let hook = moa_core::hook::HookEnvelope { slot: None, ..hook };
    let fx = handle_checked(
        &mut st,
        Input::Hook {
            reply: None,
            envelope: hook,
        },
        b.now(),
    );
    let bumped: Vec<_> = changes(&fx)
        .into_iter()
        .filter_map(|c| match c {
            Change::Project(p) => Some(p),
            _ => None,
        })
        .collect();
    assert_eq!(bumped.len(), 1, "{fx:?}");
    assert_eq!(bumped[0].id, lantern_id);
    assert_eq!(bumped[0].path.as_deref(), linked.to_str());
    assert_eq!(bumped[0].last_activity_on, Some(b.now().local_day));

    assert_eq!(st.project_dir(lantern_id), Some(real.as_path()));
    link_up(&b, &mut st);
    let fx = send(&b, &mut st, 1, open_op(&real.join("src")));
    assert_eq!(opened_project(&fx), Some(lantern_id));
}

#[test]
fn the_store_keeps_the_spikes_spelling() {
    let (b, st, fx, linked, id) = third_spelling();
    // The folder is canonical in memory only: no project row is saved, and the row keeps
    // the spike's text, so the export round-trips.
    assert!(
        !changes(&fx).iter().any(|c| matches!(c, Change::Project(_))),
        "{fx:?}"
    );
    let p = st.projects().find(|p| p.id == id).unwrap();
    assert_eq!(p.path.as_deref(), linked.to_str());
    let real = std::fs::canonicalize(b.home.join("private/real/lantern")).unwrap();
    assert_eq!(st.project_dir(id), Some(real.as_path()));
}
