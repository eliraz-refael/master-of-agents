//! The new-worktree popup on the Lantern fixture: the project it starts on, the name and what
//! it previews, the request Enter sends and what its reply does, the search for a project or
//! a found repository, and its keys.

use std::collections::BTreeMap;
use std::path::PathBuf;

use moa_core::model::ProjectId;
use moa_core::op::{Done, Op};
use moa_core::panel::View;
use moa_core::publish::Topic;
use moa_view::ctx::Ctx;
use moa_view::data::Data;
use moa_view::fixture::lantern;
use moa_view::geometry::Size;
use moa_view::keys::Key;
use moa_view::line::{Item, Line, Tone};
use moa_view::panel::{Out, Panel, Screen};
use moa_view::text;
use moa_view::views::worktree::{
    ACCOUNT_HINT, BUSY, BUSY_HINT, CLOSE_HINT, LOOKING, NO_ACCOUNT, NO_MATCH, NOTHING_FOUND,
    PICK_HINT, Repos, Start,
};
use serde_json::{Value, json};

const SIZE: Size = Size { w: 80, h: 16 };

/// The form's hint on its name line.
const NAME_HINT: &str = "↵ create · tab project · esc cancel";

/// A project row, as the daemon publishes one, active since the fixture's first day.
fn project(id: i64, name: &str, path: &str, last: Option<&str>) -> Value {
    json!({
        "key": id.to_string(),
        "id": id,
        "name": name,
        "path": path,
        "status": "active",
        "summary": null,
        "last_activity_on": last,
        "created_at": 0,
        "updated_at": 0,
        "look_at": null,
        "hint": null,
    })
}

fn opened_in(folder: &str) -> Start {
    Start {
        folder: Some(PathBuf::from(folder)),
        project: None,
    }
}

fn done(text: &str, data: Value) -> Done {
    Done {
        text: text.to_string(),
        data,
    }
}

fn texts(lines: &[Line]) -> Vec<String> {
    lines.iter().map(Line::text).collect()
}

/// The body's words as they were before wrapping: each row without its indent, joined by a
/// space, or by nothing where a word was broken across rows.
fn unwrapped(screen: &Screen) -> String {
    let mut out = String::new();
    for (line, _) in &screen.body {
        let row = line.text();
        if !out.is_empty() && !line.broken {
            out.push(' ');
        }
        out.push_str(row.trim_start());
    }
    out
}

struct T {
    panel: Panel,
    data: Data,
    ctx: Ctx,
    size: Size,
    /// The tag the last op sent went out under.
    tag: u64,
    /// The tag the last accounts question went out under.
    ask_tag: u64,
}

impl T {
    fn new(start: Start) -> T {
        let (data, ctx) = lantern();
        T::with(data, ctx, start)
    }

    /// The popup as `moa panel worktree --once` draws it, started on `start`.
    fn with(data: Data, ctx: Ctx, start: Start) -> T {
        let mut panel = Panel::new(View::Worktree);
        panel.set_popup(true);
        panel.set_start(start);
        panel.screen(&data, &ctx, SIZE);
        T {
            panel,
            data,
            ctx,
            size: SIZE,
            tag: 0,
            ask_tag: 100,
        }
    }

    fn key(&mut self, k: Key) -> Vec<Out> {
        let outs = self.panel.key(k, &self.data, &self.ctx, self.size);
        for _ in outs.iter().filter(|o| matches!(o, Out::Send(_))) {
            self.tag += 1;
            self.panel.sent(self.tag);
        }
        outs
    }

    /// What the loop does after a turn: asks moa the accounts for the folder on the project
    /// line, when it wants them. The folder asked, if one was.
    fn asks(&mut self) -> Option<PathBuf> {
        self.screen();
        let folder = self.panel.wants_accounts(&self.data)?;
        self.ask_tag += 1;
        self.panel.accounts_asked(folder.clone(), self.ask_tag);
        Some(folder)
    }

    /// moa answers the last accounts question: the rule's `pick` and the `accounts`.
    fn accounts(&mut self, pick: Option<&str>, accounts: &[&str]) {
        let data = json!({ "pick": pick, "accounts": accounts });
        assert_eq!(self.panel.replied(self.ask_tag, Ok(done("", data))), None);
    }

    fn replied(&mut self, result: Result<Done, String>) -> Option<Out> {
        self.panel.replied(self.tag, result)
    }

    fn typed(&mut self, text: &str) {
        for c in text.chars() {
            assert_eq!(self.key(Key::Char(c)), Vec::new(), "typing {c:?}");
        }
    }

    fn screen(&mut self) -> Screen {
        self.panel.screen(&self.data, &self.ctx, self.size)
    }

    fn head(&mut self, row: usize) -> String {
        self.screen().head[row].text()
    }

    fn body(&mut self) -> Vec<String> {
        self.screen().body.iter().map(|(l, _)| l.text()).collect()
    }

    fn footer(&mut self) -> String {
        self.screen().footer.text
    }

    /// The selected row, as the next frame shows it.
    fn selected(&mut self) -> Option<Item> {
        self.screen();
        self.panel.selected().cloned()
    }

    /// The request Enter sends now, if it sends one.
    fn sent(&mut self) -> Option<Op> {
        match self.key(Key::Enter).as_slice() {
            [Out::Send(op)] => Some(op.clone()),
            [] => None,
            other => panic!("one request or none, got {other:?}"),
        }
    }
}

/// What a request for `name` from `folder` looks like.
fn request(folder: &str, name: &str) -> Op {
    Op::WorktreeNew {
        project: None,
        folder: Some(PathBuf::from(folder)),
        name: name.to_string(),
        bg: false,
        account: None,
    }
}

// ---------- where it starts ----------

#[test]
fn it_starts_on_the_project_of_the_folder_it_opened_in() {
    let mut t = T::new(opened_in("/h/private/kite/src"));
    assert_eq!(t.head(0), "project › Kite  ~/private/kite");
    assert_eq!(t.head(1), "name    › ");
    assert_eq!(t.footer(), NAME_HINT);
    // A folder in one of Kite's worktrees is Kite's.
    let mut t = T::new(opened_in("/h/private/kite/.claude/worktrees/x"));
    assert_eq!(t.head(0), "project › Kite  ~/private/kite");

    // A project in a subfolder of its repository, asked from the same subfolder of one of
    // the repository's worktrees; and a project registered at a worktree's own folder.
    let (mut data, ctx) = lantern();
    data.upsert(
        Topic::Projects,
        vec![
            project(5, "Mono", "/h/private/mono", None),
            project(6, "Pkg", "/h/private/mono/packages/a", None),
            project(7, "Mono z", "/h/private/mono/.claude/worktrees/z", None),
        ],
    );
    let start = opened_in("/h/private/mono/.claude/worktrees/y/packages/a");
    let mut t = T::with(data.clone(), ctx.clone(), start);
    assert_eq!(t.head(0), "project › Pkg  ~/private/mono/packages/a");
    let start = opened_in("/h/private/mono/.claude/worktrees/z/src");
    let mut t = T::with(data, ctx, start);
    assert_eq!(
        t.head(0),
        "project › Mono z  ~/private/mono/.claude/worktrees/z"
    );
}

#[test]
fn a_project_flag_wins_over_the_folder() {
    let start = Start {
        project: Some(ProjectId(3)),
        ..opened_in("/h/private/kite")
    };
    let mut t = T::new(start);
    assert_eq!(t.head(0), "project › Harbor  ~/private/harbor");
    // Beacon has no folder: the folder decides.
    let start = Start {
        project: Some(ProjectId(4)),
        ..opened_in("/h/private/kite")
    };
    let mut t = T::new(start);
    assert_eq!(t.head(0), "project › Kite  ~/private/kite");
}

/// Beacon, named with no folder of its own, counts for nothing: opened outside every project,
/// or in no folder, the search opens as if no project were named. (Opened inside a project,
/// the folder decides: `a_project_flag_wins_over_the_folder`.)
#[test]
fn a_project_flag_without_a_folder_is_as_if_none_were_named() {
    for folder in [Some(PathBuf::from("/h/elsewhere")), None] {
        let start = Start {
            project: Some(ProjectId(4)),
            folder: folder.clone(),
        };
        let mut t = T::new(start);
        assert_eq!(t.head(0), "project › ", "{folder:?}");
        assert_eq!(t.footer(), PICK_HINT, "{folder:?}");
    }
}

#[test]
fn outside_any_project_the_search_is_open() {
    for start in [opened_in("/h/elsewhere"), Start::default()] {
        let mut t = T::new(start);
        let screen = t.screen();
        assert_eq!(screen.head[0].text(), "project › ");
        assert_eq!(screen.head[0].spans[0].tone, Tone::Head);
        assert_eq!(screen.head[1].spans[0].tone, Tone::Dim, "the name waits");
        // The cursor stands on the project line, after `project › `.
        assert_eq!(screen.cursor, Some((2 + 10, 1)));
        assert_eq!(t.footer(), PICK_HINT);
        assert_eq!(t.selected(), Some(Item::Project(ProjectId(2))));
    }
}

// ---------- the name ----------

#[test]
fn typing_a_name_shows_the_branch_and_the_folder() {
    let mut t = T::new(opened_in("/h/private/lantern"));
    assert_eq!(t.body(), Vec::<String>::new(), "nothing before a name");
    t.typed("v1/toast width");
    let screen = t.screen();
    assert_eq!(screen.head[1].text(), "name    › v1/toast width");
    // The cursor stands after the name.
    assert_eq!(screen.cursor, Some((2 + 10 + 14, 2)));
    assert_eq!(
        t.body(),
        [
            "  branch v1/toast-width, from the main branch",
            "  ~/private/lantern/.claude/worktrees/v1-toast-width",
        ]
    );
    let screen = t.screen();
    assert!(
        screen
            .body
            .iter()
            .all(|(l, _)| l.spans[0].tone == Tone::Dim)
    );

    // A name git can't take says why, in place of both.
    t.key(Key::Ctrl('u'));
    t.typed("a..b");
    assert_eq!(t.body(), ["  a branch name can't have '..' in it"]);
    assert_eq!(t.screen().body[0].0.spans[0].tone, Tone::Warn);
    t.key(Key::Ctrl('u'));
    assert_eq!(t.body(), Vec::<String>::new());

    // A project in a worktree previews a folder under the main checkout.
    let (mut data, ctx) = lantern();
    data.upsert(
        Topic::Projects,
        vec![project(
            5,
            "Mono y",
            "/h/private/mono/.claude/worktrees/y",
            None,
        )],
    );
    let mut t = T::with(data, ctx, opened_in("/h/private/mono/.claude/worktrees/y"));
    t.typed("x");
    assert_eq!(t.body()[1], "  ~/private/mono/.claude/worktrees/x");

    // Once the walk answers, the folder is under the project's repository.
    let (mut data, ctx) = lantern();
    data.upsert(
        Topic::Projects,
        vec![project(5, "Pkg", "/h/private/mono/packages/a", None)],
    );
    let mut t = T::with(data, ctx, opened_in("/h/private/mono/packages/a"));
    t.typed("x");
    assert_eq!(
        t.body()[1],
        "  ~/private/mono/packages/a/.claude/worktrees/x"
    );
    t.panel.set_repos(Repos {
        found: vec![PathBuf::from("/h/private/mono")],
        roots: BTreeMap::from([(
            PathBuf::from("/h/private/mono/packages/a"),
            Some(PathBuf::from("/h/private/mono")),
        )]),
        ..Repos::default()
    });
    assert_eq!(t.body()[1], "  ~/private/mono/.claude/worktrees/x");
}

#[test]
fn enter_sends_the_request_and_ok_closes() {
    let mut t = T::new(opened_in("/h/private/lantern/src"));
    t.typed("v1/toast width");
    assert_eq!(
        t.sent(),
        Some(request("/h/private/lantern", "v1/toast width"))
    );
    assert_eq!(
        t.body().last().map(String::as_str),
        Some("  creating the worktree…")
    );
    assert_eq!(BUSY, "creating the worktree…");
    // The hint offers only what works: Esc closes, and moa goes on.
    assert_eq!(t.footer(), BUSY_HINT);
    assert_eq!(BUSY_HINT, "esc close · moa still makes the worktree");
    // While it waits, another Enter sends nothing, and typing waits too.
    assert_eq!(t.sent(), None);
    assert_eq!(t.key(Key::Char('x')), Vec::new());
    assert_eq!(t.key(Key::Tab), Vec::new());
    assert_eq!(t.key(Key::Ctrl('g')), Vec::new());
    assert_eq!(t.head(1), "name    › v1/toast width");
    // The reply with nothing to add closes the popup.
    let data = json!({"path": "/p", "branch": "v1/toast-width", "base": "origin/main", "session": null, "note": null});
    assert_eq!(t.replied(Ok(done("worktree …", data))), Some(Out::Close));

    // So does an `Ok` with no data at all.
    let mut t = T::new(opened_in("/h/private/lantern"));
    t.typed("x");
    assert!(t.sent().is_some());
    assert_eq!(t.replied(Ok(done("", Value::Null))), Some(Out::Close));

    // Esc closes while it waits.
    let mut t = T::new(opened_in("/h/private/lantern"));
    t.typed("x");
    assert!(t.sent().is_some());
    assert_eq!(t.key(Key::Esc), [Out::Close]);
}

#[test]
fn a_refusal_stays_open_and_can_be_retried() {
    let mut t = T::new(opened_in("/h/private/lantern"));
    t.typed("v1/toast width");
    assert!(t.sent().is_some());
    let refused = "the branch v1/toast-width already exists";
    assert_eq!(t.replied(Err(refused.to_string())), None);
    let screen = t.screen();
    let (last, _) = screen.body.last().unwrap();
    assert_eq!(last.text(), format!("  {refused}"));
    assert_eq!(last.spans[0].tone, Tone::Warn);
    assert_eq!(t.head(1), "name    › v1/toast width");
    assert_eq!(t.footer(), NAME_HINT);
    // Another Enter sends it again; the refusal goes.
    assert_eq!(
        t.sent(),
        Some(request("/h/private/lantern", "v1/toast width"))
    );
    assert!(!t.body().iter().any(|l| l.contains(refused)));
    // A refusal for another op's tag is not the request's.
    assert_eq!(t.panel.replied(t.tag + 7, Err("other".into())), None);
    assert_eq!(
        t.body().last().map(String::as_str),
        Some("  creating the worktree…")
    );

    // With a name git can't take, nothing is sent; with none, Enter says it needs one.
    let mut t = T::new(opened_in("/h/private/lantern"));
    t.typed("a..b");
    assert_eq!(t.sent(), None);
    t.key(Key::Ctrl('u'));
    assert_eq!(t.sent(), None);
    assert_eq!(t.body(), ["  a worktree needs a name"]);
}

// ---------- the search ----------

/// The fixture with what the walk found: Kite's folder (a project's already), two
/// repositories no project has, and Kite without a repository of its own.
fn walked(t: &mut T, kite: Option<&str>) {
    t.panel.set_repos(Repos {
        found: vec![
            PathBuf::from("/h/code/alpha"),
            PathBuf::from("/h/private/kite"),
            PathBuf::from("/h/private/zebra"),
        ],
        roots: BTreeMap::from([
            (
                PathBuf::from("/h/private/lantern"),
                Some(PathBuf::from("/h/private/lantern")),
            ),
            (PathBuf::from("/h/private/kite"), kite.map(PathBuf::from)),
            (
                PathBuf::from("/h/private/harbor"),
                Some(PathBuf::from("/h/private/harbor")),
            ),
        ]),
        ..Repos::default()
    });
}

#[test]
fn tab_searches_projects_then_found_repositories() {
    let mut t = T::new(opened_in("/h/private/lantern"));
    walked(&mut t, Some("/h/private/kite"));
    assert_eq!(t.key(Key::Tab), Vec::new());
    assert_eq!(t.head(0), "project › ");
    assert_eq!(t.footer(), PICK_HINT);
    // Projects with a folder, the most recently active first (Kite and Lantern today, by
    // name), then the repositories no project has, by path.
    let items: Vec<Option<Item>> = t
        .screen()
        .body
        .iter()
        .map(|(l, _)| l.item.clone())
        .collect();
    assert_eq!(
        items,
        [
            Some(Item::Project(ProjectId(2))),
            Some(Item::Project(ProjectId(1))),
            Some(Item::Project(ProjectId(3))),
            Some(Item::Repo("/h/code/alpha".into())),
            Some(Item::Repo("/h/private/zebra".into())),
        ]
    );
    let body = t.body();
    assert!(body[0].starts_with(" Kite "), "{body:?}");
    assert!(body[0].trim_end().ends_with("~/private/kite"), "{body:?}");
    assert!(body[3].starts_with(" alpha "), "{body:?}");
    assert!(body[3].trim_end().ends_with("~/code/alpha"), "{body:?}");
    // ↓, Ctrl-n, ↑ and Ctrl-p move.
    t.key(Key::Down);
    t.key(Key::Ctrl('n'));
    assert_eq!(t.selected(), Some(Item::Project(ProjectId(3))));
    t.key(Key::Up);
    assert_eq!(t.selected(), Some(Item::Project(ProjectId(1))));
    t.key(Key::Ctrl('p'));
    assert_eq!(t.selected(), Some(Item::Project(ProjectId(2))));

    // Typing filters, as the picker's query does.
    t.typed("zeb");
    assert_eq!(t.head(0), "project › zeb");
    assert_eq!(t.body().len(), 1);
    assert_eq!(t.selected(), Some(Item::Repo("/h/private/zebra".into())));
    t.typed("q");
    assert_eq!(t.body(), ["  no project or repository matches"]);
    t.key(Key::Backspace);
    // Enter picks, and moves to the name.
    assert_eq!(t.key(Key::Enter), Vec::new());
    assert_eq!(t.head(0), "project › zebra  ~/private/zebra");
    assert_eq!(t.footer(), NAME_HINT);
    t.typed("x");
    assert_eq!(t.sent(), Some(request("/h/private/zebra", "x")));

    // A click on a row picks it too.
    let mut t = T::new(opened_in("/h/private/lantern"));
    t.key(Key::Tab);
    let body = t.screen().geometry.body;
    let clicked = moa_view::panel::Mouse::Click {
        x: body.x + 1,
        y: body.y + 2,
    };
    let (data, ctx, size) = (t.data.clone(), t.ctx.clone(), t.size);
    t.panel.mouse(clicked, &data, &ctx, size);
    assert_eq!(t.head(0), "project › Harbor  ~/private/harbor");
}

#[test]
fn a_project_without_a_repository_is_dim_and_refused() {
    let mut t = T::new(opened_in("/h/private/lantern"));
    // Before the walk answers, nothing is dim.
    t.key(Key::Tab);
    let screen = t.screen();
    assert!(screen.body[0].0.spans.iter().any(|s| s.tone == Tone::Text));
    walked(&mut t, None);
    let screen = t.screen();
    let kite = &screen.body[0].0;
    assert_eq!(kite.item, Some(Item::Project(ProjectId(2))));
    assert!(kite.spans.iter().all(|s| s.tone == Tone::Dim), "{kite:?}");
    let lantern = &screen.body[1].0;
    assert!(lantern.spans.iter().any(|s| s.tone == Tone::Text));
    // Picking it says why, and stays in the search.
    assert_eq!(t.key(Key::Enter), Vec::new());
    assert_eq!(t.footer(), "~/private/kite isn't a git repository");
    assert_eq!(t.head(0), "project › ");
    assert_eq!(t.selected(), Some(Item::Project(ProjectId(2))));
}

/// A project stored under another spelling of the folder the popup opened in (a link): it
/// is found once the walk answers with the folder's canonical form, and listed once.
#[test]
fn a_project_stored_under_another_spelling_is_found_once_the_walk_answers() {
    let (mut data, ctx) = lantern();
    data.upsert(
        Topic::Projects,
        vec![project(5, "Mono", "/h/private/link-to-mono", None)],
    );
    let walked = Repos {
        found: vec![PathBuf::from("/h/private/mono")],
        roots: BTreeMap::from([(
            PathBuf::from("/h/private/link-to-mono"),
            Some(PathBuf::from("/h/private/mono")),
        )]),
        canonical: BTreeMap::from([(
            PathBuf::from("/h/private/link-to-mono"),
            PathBuf::from("/h/private/mono"),
        )]),
    };
    let mut t = T::with(data.clone(), ctx.clone(), opened_in("/h/private/mono/src"));
    // Before the walk answers, the stored folders are all there is.
    assert_eq!(t.head(0), "project › ");
    t.panel.set_repos(walked.clone());
    assert_eq!(t.head(0), "project › Mono  ~/private/link-to-mono");
    assert_eq!(
        t.footer(),
        NAME_HINT,
        "the search it opened for want of one closed"
    );
    t.key(Key::Tab);
    let items: Vec<Option<Item>> = t
        .screen()
        .body
        .iter()
        .map(|(l, _)| l.item.clone())
        .collect();
    assert!(items.contains(&Some(Item::Project(ProjectId(5)))));
    assert!(
        !items.contains(&Some(Item::Repo("/h/private/mono".into()))),
        "{items:?}"
    );

    // Something done in the search keeps it open; the line still takes the project.
    let mut t = T::with(data.clone(), ctx.clone(), opened_in("/h/private/mono/src"));
    t.typed("mo");
    t.panel.set_repos(walked.clone());
    assert_eq!(t.head(0), "project › mo");
    t.key(Key::Esc);
    assert_eq!(t.head(0), "project › Mono  ~/private/link-to-mono");

    // A project on the line never changes: one picked stays.
    let mut t = T::with(data, ctx, opened_in("/h/private/mono/src"));
    t.typed("kite");
    t.key(Key::Enter);
    assert_eq!(t.head(0), "project › Kite  ~/private/kite");
    t.panel.set_repos(walked);
    assert_eq!(t.head(0), "project › Kite  ~/private/kite");
}

/// With nothing typed and nothing to list, the search says it is looking until the walk
/// answers, then that there is nothing; with something typed, that nothing matches.
#[test]
fn an_empty_search_says_why() {
    let (mut data, ctx) = lantern();
    data.projects.clear();
    data.touch();
    let mut t = T::with(data, ctx, opened_in("/h/elsewhere"));
    assert_eq!(t.body(), [format!("  {LOOKING}")]);
    assert_eq!(LOOKING, "looking for repositories…");
    t.panel.set_repos(Repos::default());
    assert_eq!(t.body(), [format!("  {NOTHING_FOUND}")]);
    assert_eq!(
        NOTHING_FOUND,
        "no projects or repositories under this brain's folders"
    );
    t.typed("zz");
    assert_eq!(t.body(), [format!("  {NO_MATCH}")]);
}

/// A folder that draws nothing (a lone joiner) beside a name as wide as its room: the row
/// and the project line draw no gap for it, and nothing goes past the width.
#[test]
fn a_folder_with_no_width_adds_nothing_to_a_row() {
    let (mut data, ctx) = lantern();
    data.projects.clear();
    data.upsert(
        Topic::Projects,
        vec![project(9, "<AA a-aa", "\u{200d}", None)],
    );
    // Body widths 20, 18 and 10 (the popup's body is 2 cells narrower than it).
    for w in [22, 20, 12] {
        let mut t = T::with(data.clone(), ctx.clone(), opened_in("/h/elsewhere"));
        t.size = Size { w, h: 12 };
        let limit = usize::from(w - 2);
        let screen = t.screen();
        let row = screen.body[0].0.text();
        assert_eq!(row.trim_end(), " <AA a-aa", "at {limit}");
        assert!(text::width(&row) <= limit, "{row:?} at {limit}");
        // Picked, it is on the project line, with no gap after its name.
        assert_eq!(t.key(Key::Enter), Vec::new());
        let head = t.head(0);
        assert_eq!(head.trim_end(), head, "at {limit}");
        assert!(head.ends_with("<AA a-aa"), "{head:?} at {limit}");
        assert!(text::width(&head) <= limit, "{head:?} at {limit}");
    }
    // A panel narrower than a body can be (the views' least width, 10).
    let mut panel = Panel::new(View::Worktree);
    panel.set_start(opened_in("/h/elsewhere"));
    let size = Size { w: 4, h: 8 };
    let screen = panel.screen(&data, &ctx, size);
    for (line, _) in &screen.body {
        assert!(text::width(&line.text()) <= 10, "{:?}", line.text());
    }
}

// ---------- the keys ----------

#[test]
fn j_k_q_and_space_are_typed() {
    let mut t = T::new(opened_in("/h/private/lantern"));
    t.typed("j k q");
    assert_eq!(t.head(1), "name    › j k q");
    t.panel.paste("a\nb");
    assert_eq!(t.head(1), "name    › j k qa b");
    t.key(Key::Tab);
    t.typed("jkq g");
    assert_eq!(t.head(0), "project › jkq g");
    assert_eq!(t.head(1), "name    › j k qa b");
}

#[test]
fn esc_in_the_search_goes_back_and_on_the_name_closes() {
    let mut t = T::new(opened_in("/h/private/lantern"));
    t.typed("x");
    for back in [Key::Esc, Key::Tab] {
        t.key(Key::Tab);
        t.key(Key::Down);
        t.key(Key::Down);
        assert_eq!(t.key(back), Vec::new(), "{back:?}");
        assert_eq!(t.head(0), "project › Lantern  ~/private/lantern");
        assert_eq!(t.head(1), "name    › x");
        assert_eq!(t.footer(), NAME_HINT);
    }
    for close in [Key::Esc, Key::Ctrl('g'), Key::Ctrl('c')] {
        assert_eq!(t.key(close), [Out::Close], "{close:?}");
        assert!(t.panel.quits(close), "{close:?}");
    }
    assert!(!t.panel.quits(Key::Char('q')));
}

#[test]
fn ok_with_a_note_stays_open_until_enter() {
    let text = "worktree v1/toast-width created from origin/main at \
                ~/private/lantern/.claude/worktrees/v1-toast-width as of 3d ago: fetch failed · \
                opened v1/toast-width with acct-a in \
                ~/private/lantern/.claude/worktrees/v1-toast-width";
    let data = json!({
        "path": "/h/private/lantern/.claude/worktrees/v1-toast-width",
        "branch": "v1/toast-width",
        "base": "origin/main",
        "session": null,
        "note": "as of 3d ago: fetch failed",
    });
    let noted = || {
        let mut t = T::new(opened_in("/h/private/lantern"));
        t.typed("v1/toast width");
        assert!(t.sent().is_some());
        assert_eq!(t.replied(Ok(done(text, data.clone()))), None);
        t
    };
    for w in [70, 40, 20] {
        let mut t = noted();
        t.size = Size { w, h: 24 };
        let screen = t.screen();
        // The whole text, wrapped, never cut.
        for (line, _) in &screen.body {
            assert!(text::width(&line.text()) <= usize::from(screen.geometry.body.w));
        }
        assert_eq!(unwrapped(&screen), text, "at {w}");
        assert_eq!(screen.footer.text, CLOSE_HINT, "at {w}");
        assert_eq!(CLOSE_HINT, "↵ close");
    }
    // Other keys do nothing; Enter, Esc, Ctrl-c and Ctrl-g close it.
    for close in [Key::Enter, Key::Esc, Key::Ctrl('c'), Key::Ctrl('g')] {
        let mut t = noted();
        for other in [Key::Char('x'), Key::Tab, Key::Down, Key::Backspace] {
            assert_eq!(t.key(other), Vec::new(), "{other:?}");
        }
        assert_eq!(t.head(1), "name    › v1/toast width");
        assert_eq!(t.key(close), [Out::Close], "{close:?}");
    }
}

#[test]
fn nothing_is_cut_at_narrow_widths() {
    let fits = |t: &mut T, what: &str| {
        let screen = t.screen();
        let w = usize::from(screen.geometry.body.w);
        for line in screen.head.iter().chain(screen.body.iter().map(|(l, _)| l)) {
            assert!(
                text::width(&line.text()) <= w,
                "{what}: {:?} at {w}",
                line.text()
            );
        }
        let footer = usize::from(screen.geometry.footer.w);
        assert!(
            text::width(&screen.footer.text) <= footer,
            "{what}: footer {:?} at {footer}",
            screen.footer.text
        );
        if let Some((x, y)) = screen.cursor {
            assert!(screen.geometry.head.unwrap().contains(x, y), "{what}");
        }
    };
    for w in [40, 20] {
        let mut t = T::new(opened_in("/h/private/lantern"));
        walked(&mut t, None);
        t.size = Size { w, h: 24 };
        t.typed("設計レビュー/とても長い名前のブランチ");
        fits(&mut t, "a CJK name");
        let shown = unwrapped(&t.screen());
        let branch = "branch 設計レビュー/とても長い名前のブランチ, from the main branch";
        assert!(shown.starts_with(branch), "{shown}");
        let folder = "~/private/lantern/.claude/worktrees/設計レビュー-とても長い名前のブランチ";
        assert!(shown.ends_with(folder), "{shown}");
        t.key(Key::Ctrl('u'));
        t.typed("設計..レビュー");
        fits(&mut t, "a refused name");
        assert!(t.sent().is_none());
        t.key(Key::Tab);
        fits(&mut t, "the search");
        t.typed("zz");
        fits(&mut t, "no match");
        t.key(Key::Tab);
        t.key(Key::Ctrl('u'));
        t.typed("v1/a");
        assert!(t.sent().is_some());
        fits(&mut t, "busy");
        t.replied(Err(format!("git said: {}", "fatal: 設計 ".repeat(8))));
        fits(&mut t, "refused");
    }
    // A 200-character name is previewed whole, its cursor in the head; a 251-byte one is
    // refused, and the refusal shows in full.
    for w in [70, 40, 20] {
        let mut t = T::new(opened_in("/h/private/lantern"));
        t.size = Size { w, h: 40 };
        let long = format!("v1/{}", "a".repeat(197));
        t.panel.paste(&long);
        fits(&mut t, "a 200-character name");
        let shown = unwrapped(&t.screen());
        let branch = format!("branch {long}, from the main branch");
        assert!(shown.starts_with(&branch), "at {w}: {shown}");
        let folder = format!("~/private/lantern/.claude/worktrees/v1-{}", "a".repeat(197));
        assert!(shown.ends_with(&folder), "at {w}: {shown}");
        assert!(t.screen().cursor.is_some());
        t.panel.paste(&"b".repeat(51));
        fits(&mut t, "a 251-byte name");
        let refused = "a worktree's name can be at most 250 bytes";
        assert_eq!(unwrapped(&t.screen()), refused, "at {w}");
        assert!(t.sent().is_none());
    }
}

#[test]
fn the_view_has_its_word_label_and_hint() {
    assert_eq!(View::Worktree.word(), "worktree");
    assert_eq!(View::Worktree.label(), "new worktree");
    assert_eq!(PICK_HINT, "↵ pick · tab back · esc back");
    assert!(View::Worktree.is_popup());
    assert_eq!(moa_view::keys::hint(View::Worktree, false), NAME_HINT);
    assert_eq!(moa_core::panel::WORKTREE_SIZE, "-w 70% -h 50%");
    assert_eq!(moa_core::panel::WORKTREE_TITLE, "⑂ new worktree");
    // The builder on its own draws the form as it starts: nothing typed.
    let (data, ctx) = lantern();
    let lines = moa_view::views::build(
        View::Worktree,
        &data,
        &ctx,
        &moa_view::views::ViewUi::default(),
        80,
    );
    assert!(texts(&lines).iter().all(|l| text::width(l) <= 80));
}

// ---------- choosing the account ----------

/// The form's hint on its name line with accounts to choose between.
const ACCOUNT_HINT_LINE: &str = "↵ create · tab project · ⇧tab account · esc cancel";

/// The popup on Lantern's folder, its accounts question asked and answered: the rule picks
/// `pick`, and `list` can open there.
fn with_accounts(pick: Option<&str>, list: &[&str]) -> T {
    let mut t = T::new(opened_in("/h/private/lantern"));
    assert_eq!(t.asks(), Some(PathBuf::from("/h/private/lantern")));
    t.accounts(pick, list);
    t
}

/// The request Enter sends for `name` from Lantern, naming `account`.
fn request_as(name: &str, account: Option<&str>) -> Op {
    match request("/h/private/lantern", name) {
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
            account: account.map(String::from),
        },
        other => other,
    }
}

#[test]
fn with_two_choices_the_line_shows_the_pick_and_backtab_steps_and_wraps() {
    let mut t = with_accounts(Some("acct-b"), &["acct-b", "acct-a"]);
    assert_eq!(t.head(0), "project › Lantern  ~/private/lantern");
    assert_eq!(t.head(1), "account › acct-b");
    assert_eq!(t.head(2), "name    › ");
    assert!(t.head(3).starts_with('─'));
    assert_eq!(t.footer(), ACCOUNT_HINT_LINE);
    assert_eq!(ACCOUNT_HINT, ACCOUNT_HINT_LINE);
    // The cursor stays on the name line, which moved down a row.
    assert_eq!(
        t.screen().cursor.map(|(_, y)| y),
        t.screen().geometry.head.map(|h| h.y + 2)
    );
    t.key(Key::BackTab);
    assert_eq!(t.head(1), "account › acct-a");
    t.key(Key::BackTab);
    assert_eq!(t.head(1), "account › acct-b");
    t.key(Key::BackTab);
    t.typed("x");
    assert_eq!(t.sent(), Some(request_as("x", Some("acct-a"))));
}

#[test]
fn enter_sends_the_account_shown() {
    let mut t = with_accounts(Some("acct-b"), &["acct-b", "acct-a"]);
    t.typed("x");
    assert_eq!(t.sent(), Some(request_as("x", Some("acct-b"))));
    // While it waits the hint is the busy one, and the account line stays.
    assert_eq!(t.footer(), BUSY_HINT);
    assert_eq!(t.head(1), "account › acct-b");
}

#[test]
fn with_one_choice_or_none_there_is_no_line_no_hint_and_no_account() {
    for list in [&["acct-a"][..], &[][..]] {
        let mut t = with_accounts(list.first().copied(), list);
        assert_eq!(t.head(1), "name    › ", "{list:?}");
        assert_eq!(t.footer(), NAME_HINT);
        assert_eq!(t.key(Key::BackTab), Vec::new());
        assert_eq!(t.head(1), "name    › ");
        t.typed("x");
        assert_eq!(t.sent(), Some(request_as("x", None)), "{list:?}");
    }
}

#[test]
fn with_no_pick_the_line_asks_for_a_choice_and_enter_sends_none_until_one_is_made() {
    let mut t = with_accounts(None, &["acct-a", "acct-b"]);
    assert_eq!(t.head(1), format!("account › {NO_ACCOUNT}"));
    assert_eq!(t.footer(), ACCOUNT_HINT_LINE);
    t.typed("x");
    // Left alone, no account is named: it is the core's rule that refuses, as before. The
    // request goes out and the popup waits, so the same form is made again from its refusal.
    assert_eq!(t.sent(), Some(request_as("x", None)));
    assert_eq!(t.replied(Err("no account to open with".into())), None);
    t.key(Key::BackTab);
    assert_eq!(t.head(1), "account › acct-a");
    t.key(Key::BackTab);
    assert_eq!(t.head(1), "account › acct-b");
    assert_eq!(t.sent(), Some(request_as("x", Some("acct-b"))));
}

#[test]
fn before_the_answer_there_is_no_line_and_no_account() {
    let mut t = T::new(opened_in("/h/private/lantern"));
    // Asked, not answered: nothing shows, BackTab does nothing, Enter names no account.
    assert!(t.asks().is_some());
    assert_eq!(t.head(1), "name    › ");
    assert_eq!(t.footer(), NAME_HINT);
    t.key(Key::BackTab);
    t.typed("x");
    assert_eq!(t.sent(), Some(request_as("x", None)));
    // It isn't asked again for the same folder.
    assert_eq!(t.asks(), None);
}

#[test]
fn a_refused_question_leaves_no_line_and_isnt_asked_again() {
    let mut t = T::new(opened_in("/h/private/lantern"));
    assert!(t.asks().is_some());
    assert_eq!(t.panel.replied(t.ask_tag, Err("no".into())), None);
    assert_eq!(t.head(1), "name    › ");
    assert_eq!(t.asks(), None);
    // Its reply is not the footer's.
    assert_eq!(t.footer(), NAME_HINT);
}

#[test]
fn changing_the_project_resets_the_choice_and_hides_the_old_places_accounts() {
    let mut t = with_accounts(Some("acct-a"), &["acct-a", "acct-b"]);
    t.key(Key::BackTab);
    assert_eq!(t.head(1), "account › acct-b");
    // Tab, then pick Kite: Lantern's accounts are never shown for Kite.
    t.key(Key::Tab);
    t.typed("kite");
    t.key(Key::Enter);
    assert_eq!(t.head(0), "project › Kite  ~/private/kite");
    assert_eq!(t.head(1), "name    › ");
    assert_eq!(t.asks(), Some(PathBuf::from("/h/private/kite")));
    t.accounts(Some("acct-c"), &["acct-c", "acct-a"]);
    assert_eq!(t.head(1), "account › acct-c");
    // Back to Lantern: asked again, and its choice starts at the rule's pick, not at the
    // acct-b that was stepped to before.
    t.key(Key::Tab);
    t.typed("lantern");
    t.key(Key::Enter);
    assert_eq!(t.head(1), "name    › ");
    assert_eq!(t.asks(), Some(PathBuf::from("/h/private/lantern")));
    t.accounts(Some("acct-a"), &["acct-a", "acct-b"]);
    assert_eq!(t.head(1), "account › acct-a");
}

#[test]
fn a_late_answer_for_a_folder_left_is_dropped() {
    let mut t = T::new(opened_in("/h/private/lantern"));
    assert!(t.asks().is_some());
    let first = t.ask_tag;
    t.key(Key::Tab);
    t.typed("kite");
    t.key(Key::Enter);
    assert_eq!(t.asks(), Some(PathBuf::from("/h/private/kite")));
    // Lantern's answer comes after Kite was asked for: not used, and not the footer's.
    let late = done(
        "acct-a, acct-b",
        json!({"pick": "acct-a", "accounts": ["acct-a", "acct-b"]}),
    );
    assert_eq!(t.panel.replied(first, Ok(late)), None);
    assert_eq!(t.head(1), "name    › ");
    assert_eq!(t.footer(), NAME_HINT);
}

#[test]
fn backtab_in_the_search_and_after_the_request_changes_nothing() {
    let mut t = with_accounts(Some("acct-a"), &["acct-a", "acct-b"]);
    t.key(Key::Tab);
    t.key(Key::BackTab);
    assert_eq!(t.footer(), PICK_HINT);
    t.key(Key::Tab);
    assert_eq!(t.head(1), "account › acct-a");
    t.typed("x");
    assert!(t.sent().is_some());
    t.key(Key::BackTab);
    assert_eq!(t.head(1), "account › acct-a");
}

#[test]
fn the_account_name_is_cleaned_and_every_line_fits() {
    let mut t = with_accounts(
        Some("a\u{1b}[31mb\tc"),
        &["a\u{1b}[31mb\tc", "設計レビューのアカウント"],
    );
    for w in [80, 40, 20, 12] {
        t.size = Size { w, h: 24 };
        let screen = t.screen();
        let width = usize::from(screen.geometry.body.w);
        for line in &screen.head {
            let text = line.text();
            assert!(text::width(&text) <= width, "{text:?} at {w}");
            assert!(!text.chars().any(char::is_control), "{text:?}");
        }
    }
    t.size = SIZE;
    assert!(t.head(1).starts_with("account › a"));
    assert!(!t.head(1).contains('\u{1b}'));
    t.key(Key::BackTab);
    t.size = Size { w: 20, h: 24 };
    assert!(t.head(1).contains('…') || text::width(&t.head(1)) <= 20);
}

#[test]
fn going_back_to_a_folder_whose_neighbours_answer_is_in_flight_shows_no_old_choice() {
    let mut t = with_accounts(Some("acct-a"), &["acct-a", "acct-b"]);
    t.key(Key::BackTab);
    assert_eq!(t.head(1), "account › acct-b");
    // Kite is picked and asked for; before it answers, Lantern is picked back.
    t.key(Key::Tab);
    t.typed("kite");
    t.key(Key::Enter);
    assert_eq!(t.asks(), Some(PathBuf::from("/h/private/kite")));
    t.key(Key::Tab);
    t.typed("lantern");
    t.key(Key::Enter);
    assert_eq!(t.asks(), Some(PathBuf::from("/h/private/lantern")));
    // No line, and no account sent, until Lantern's new answer; then its pick, not acct-b.
    assert_eq!(t.head(1), "name    › ");
    t.typed("x");
    assert_eq!(t.sent(), Some(request_as("x", None)));
    assert_eq!(t.replied(Err("no".into())), None);
    t.accounts(Some("acct-a"), &["acct-a", "acct-b"]);
    assert_eq!(t.head(1), "account › acct-a");
}

#[test]
fn a_reconnects_answer_keeps_the_stepped_choice_only_for_the_same_accounts() {
    let mut t = with_accounts(Some("acct-a"), &["acct-a", "acct-b"]);
    t.key(Key::BackTab);
    assert_eq!(t.head(1), "account › acct-b");
    // The connection drops and comes back: the folder is asked again, and the same list
    // keeps what was stepped to.
    t.panel.forget_replies();
    assert_eq!(t.asks(), Some(PathBuf::from("/h/private/lantern")));
    t.accounts(Some("acct-a"), &["acct-a", "acct-b"]);
    assert_eq!(t.head(1), "account › acct-b");
    // Other accounts, or the same in another order: the new pick.
    for (pick, list) in [
        ("acct-a", ["acct-a", "acct-c"]),
        ("acct-b", ["acct-b", "acct-a"]),
    ] {
        t.panel.forget_replies();
        assert!(t.asks().is_some());
        t.accounts(Some(pick), &list);
        assert_eq!(t.head(1), format!("account › {pick}"), "{list:?}");
        t.key(Key::BackTab);
    }
    // Not stepped to: the new pick, even over the same list.
    let mut t = with_accounts(Some("acct-a"), &["acct-a", "acct-b"]);
    t.panel.forget_replies();
    assert!(t.asks().is_some());
    t.accounts(Some("acct-b"), &["acct-a", "acct-b"]);
    assert_eq!(t.head(1), "account › acct-b");
}

#[test]
fn a_short_head_leaves_out_the_account_line_not_the_name_line() {
    for h in 0..16 {
        let mut plain = T::new(opened_in("/h/private/lantern"));
        let mut t = with_accounts(Some("acct-a"), &["acct-a", "acct-b"]);
        for x in [&mut plain, &mut t] {
            x.size = Size { w: 60, h };
        }
        let (want, got) = (plain.screen(), t.screen());
        let names = |s: &Screen| s.head.iter().any(|l| l.text().starts_with("name"));
        assert_eq!(names(&got), names(&want), "name line at height {h}");
        assert_eq!(got.cursor.is_some(), want.cursor.is_some(), "cursor at {h}");
        // Shift-Tab still steps, and Enter sends what was stepped to.
        t.key(Key::BackTab);
        t.typed("x");
        assert_eq!(t.sent(), Some(request_as("x", Some("acct-b"))), "at {h}");
    }
}

#[test]
fn an_answer_that_comes_while_the_request_is_out_changes_nothing() {
    let mut t = T::new(opened_in("/h/private/lantern"));
    assert!(t.asks().is_some());
    t.typed("x");
    assert_eq!(t.sent(), Some(request_as("x", None)));
    t.accounts(Some("acct-a"), &["acct-a", "acct-b"]);
    assert_eq!(t.head(1), "name    › x");
    assert_eq!(t.footer(), BUSY_HINT);
    // It isn't asked again while the create is out.
    assert_eq!(t.asks(), None);
    // The refusal frees the form, still without a line.
    assert_eq!(t.replied(Err("no".into())), None);
    assert_eq!(t.head(1), "name    › x");
    // The answer that was dropped is asked for again, so the accounts can still be chosen.
    assert_eq!(t.asks(), Some(PathBuf::from("/h/private/lantern")));
    t.accounts(Some("acct-a"), &["acct-a", "acct-b"]);
    assert_eq!(t.head(1), "account › acct-a");
}

#[test]
fn a_question_left_unanswered_by_a_reconnect_takes_no_later_reply() {
    let mut t = T::new(opened_in("/h/private/lantern"));
    assert!(t.asks().is_some());
    let question = t.ask_tag;
    // The connection is replaced: its tags start again, and the create goes out under the
    // number the unanswered question had.
    t.panel.forget_replies();
    t.tag = question - 1;
    t.typed("x");
    assert_eq!(t.sent(), Some(request_as("x", None)));
    assert_eq!(t.tag, question);
    // Its reply is the create's: the form leaves its wait and shows the refusal.
    assert_eq!(t.replied(Err("git said no".into())), None);
    assert_eq!(t.footer(), NAME_HINT);
    assert!(
        t.body().iter().any(|l| l.contains("git said no")),
        "{:?}",
        t.body()
    );
}
