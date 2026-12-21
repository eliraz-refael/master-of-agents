//! The day's plan end to end: moa's opening turn drafts it with `moactl plan draft` (the
//! stand-in agent runs the command, as moa's agent does from a tool call), the plan panel and
//! the toast say so, and `Ctrl-a y` opens the popup that starts the day. On a TempBrain's own
//! terminal server with a real daemon and real panels. Every wait is for what the screen shows
//! or moa says, never for a fixed time.

mod common;

use std::fs;

use moa_testkit::{StubStep, TempBrain, Terminal, stub_moa_toml, wait_for, write_stub_script};

use common::*;

/// 160 columns by 40 rows: room for the popup over the cockpit.
const SIZE: (u16, u16) = (160, 40);

struct Rig {
    // Dropped before `tb`, as a test's own terminal is.
    term: Terminal,
    tb: TempBrain,
    /// The plan panel's pane.
    plan: String,
    /// The console's pane.
    console: String,
}

/// `moactl args…` before the cockpit is up, which must succeed; its stdout.
#[track_caller]
fn moactl_now(tb: &TempBrain, args: &[&str]) -> String {
    let o = run_exe(tb, &moactl(tb), args, &[("MOA_BRAIN", B)]);
    assert!(
        o.status.success(),
        "moactl {args:?}: {}{}",
        out(&o),
        err(&o)
    );
    out(&o)
}

/// The stub runs `moactl plan draft …` in its turn, then says `then`.
fn drafting(args: &[&str], then: &str) -> Vec<StubStep> {
    let mut argv: Vec<String> = ["moactl", "plan", "draft"].map(String::from).into();
    argv.extend(args.iter().map(|a| a.to_string()));
    vec![StubStep::Run { argv }, say(then, "m1"), end()]
}

/// A root opened yesterday, whose project `harbor` has the tasks `Lawyers page`, `Check the
/// import` and `Try the new popup` (1 to 3), and whose moa's agent runs `steps` in its first
/// turn: the opening one, which the cockpit's attach starts.
fn rig(steps: &[StubStep]) -> Rig {
    let tb = TempBrain::new(None);
    // The default brain's folders hold the project.
    let dir = tb.root().join("work/harbor");
    fs::create_dir_all(&dir).expect("the project's folder");
    let toml = stub_moa_toml().replacen(
        "[brains.default]\n",
        &format!(
            "[brains.default]\nfolders = [\"{}\"]\n",
            dir.parent().unwrap().display()
        ),
        1,
    );
    fs::create_dir_all(tb.paths().config_dir()).expect("the config folder");
    fs::write(tb.paths().config_file(), toml).expect("moa.toml");
    tb.opened_on(TempBrain::today().yesterday().expect("a day before today"));
    let agent = tb.paths().agent_dir(B);
    moa_platform::ensure_private_dir(&agent).expect("the agent folder");
    write_stub_script(&agent, steps);
    moactl_now(
        &tb,
        &["project", "harbor", "--add", &dir.display().to_string()],
    );
    for title in ["Lawyers page", "Check the import", "Try the new popup"] {
        let words: Vec<&str> = title.split(' ').collect();
        moactl_now(&tb, &[&["task", "add", "harbor"][..], &words].concat());
    }
    let term = cockpit_up_sized(&tb, SIZE);
    let pane = |tag: &str| {
        cockpit_panes(&tb)
            .into_iter()
            .find(|p| p.tag == tag)
            .unwrap_or_else(|| panic!("the {tag} panel's pane"))
            .id
    };
    let (plan, console) = (pane("plan"), pane("console"));
    Rig {
        term,
        tb,
        plan,
        console,
    }
}

impl Rig {
    /// Waits until the plan panel shows every one of `texts`.
    #[track_caller]
    fn panel_shows(&self, texts: &[&str]) {
        shows(&self.tb, &self.plan, texts);
    }

    /// Waits until the terminal's screen shows each of `texts`: what tmux draws over the
    /// panes, a popup.
    #[track_caller]
    fn screen_shows(&self, texts: &[&str]) {
        screen_shows(&self.term, texts, true);
    }

    /// `Ctrl-a y`, and waits until the popup is connected to moa and draws `texts`.
    #[track_caller]
    fn popup_opens(&self, texts: &[&str]) {
        ctrl_a(&self.tb, &self.term);
        self.term.press(b"y");
        let up = wait_for(SHOWS, || (popups(&self.tb, "day") == 1).then_some(()));
        assert!(
            up.is_some(),
            "the day popup never connected\n{}",
            what_happened(&self.tb, &self.term)
        );
        self.screen_shows(texts);
    }

    /// Waits until the popup is gone: its panel left moa and its hint is off the screen. (Its
    /// title can't tell: the plan panel's own begins the same.)
    #[track_caller]
    fn popup_goes(&self, hint: &str) {
        let gone = wait_for(SHOWS, || (popups(&self.tb, "day") == 0).then_some(()));
        assert!(
            gone.is_some(),
            "the day popup never closed\n{}",
            what_happened(&self.tb, &self.term)
        );
        wait_for(SHOWS, || {
            tmux(&self.tb, &["run-shell", "true"]);
            (!screen_text(&self.term).contains(hint)).then_some(())
        })
        .unwrap_or_else(|| panic!("tmux never closed the popup:\n{}", screen_text(&self.term)));
        let log = popup_log(&self.tb, "day");
        assert!(
            !log.iter().any(|l| l.starts_with("panicked")),
            "the popup panicked: {log:?}"
        );
    }

    /// `moactl args…`, which must succeed; its stdout.
    #[track_caller]
    fn ok(&self, args: &[&str]) -> String {
        moactl_ok(&self.tb, &self.term, args)
    }

    /// Waits for the stub's `run.done` line, which must say its command succeeded; its
    /// stdout and stderr.
    #[track_caller]
    fn ran(&self, nth: usize) -> String {
        let done = wait_for(SHOWS, || {
            let all = stub_logged(&self.tb, "run.done");
            all.get(nth).cloned()
        });
        let done = done.unwrap_or_else(|| {
            panic!(
                "the stub never ran its command\n{}",
                what_happened(&self.tb, &self.term)
            )
        });
        assert_eq!(done["code"], 0, "{done}");
        format!("{}{}", done["stdout"], done["stderr"])
    }
}

fn screen_text(term: &Terminal) -> String {
    screen::Screen::of(term).text()
}

/// The opening turn drafts the day: the plan panel says so, the toast names `Ctrl-a y`, and
/// the key opens the popup, where `2` swaps line 2 for the spare and Enter starts the day:
/// tasks 1 and 3 are today's, and the panel shows the plan with its tally.
#[test]
fn the_opening_drafts_and_ctrl_a_y_starts_the_day() {
    let r = rig(&drafting(
        &[
            "--line",
            "1:Harbor site is waiting on you",
            "--line",
            "2:it finished overnight",
            "--spare",
            "3:merged yesterday",
        ],
        "I drafted your day",
    ));

    r.panel_shows(&["☀ moa drafted your day", "⏎ or p opens it"]);
    assert!(
        r.term.wait_for_text("Ctrl-a y", SHOWS),
        "the toast never showed\n{}",
        what_happened(&r.tb, &r.term)
    );

    r.popup_opens(&[
        "moa's draft:",
        "Lawyers page",
        "Harbor site is waiting on you",
        "Check the import",
        "it finished overnight",
    ]);
    // What the user sees with the popup over the cockpit, for the look of it.
    println!("{}", screen_text(&r.term));

    r.term.press(b"2");
    r.screen_shows(&["Try the new popup", "merged yesterday"]);
    r.term.press(ENTER);
    r.popup_goes("start the day");

    let tasks = r.ok(&["task", "ls"]);
    let line = |n: u32| {
        tasks
            .lines()
            .find(|l| l.starts_with(&format!("- #{n} ")))
            .unwrap_or_else(|| panic!("no task {n}: {tasks}"))
            .to_string()
    };
    assert!(line(1).contains("today"), "{tasks}");
    assert!(!line(2).contains("today"), "{tasks}");
    assert!(line(3).contains("today"), "{tasks}");
    assert!(r.ok(&["plan", "show"]).contains("accepted"));
    r.panel_shows(&["☀ today · ", " · 0/2", "Lawyers page", "Try the new popup"]);
}

/// With no draft the popup says so and Enter asks moa: `/plan`, whose turn drafts.
#[test]
fn with_no_draft_enter_asks_moa() {
    // The script holds both turns: the opening ends without a draft, `/plan`'s drafts.
    let mut steps = vec![say("good morning", "m1"), end()];
    steps.extend(drafting(
        &["--line", "1:it is the one in your way"],
        "drafted",
    ));
    let r = rig(&steps);
    shows(&r.tb, &r.console, &["good morning", "● ready"]);
    r.panel_shows(&["no plan yet", "⏎ asks moa for one"]);

    r.popup_opens(&["moa hasn't drafted today's plan yet."]);
    r.term.press(ENTER);
    r.ran(0);
    r.screen_shows(&["moa's draft:", "it is the one in your way"]);
    let sent = stub_logged(&r.tb, "session/prompt");
    let last = sent.last().expect("the /plan prompt");
    assert_eq!(
        last["params"]["prompt"][0]["text"], "Please draft today's plan.",
        "{last}"
    );
}

/// `Ctrl-a p` goes to the plan panel; Tab flips it to the big picture and back.
#[test]
fn tab_flips_the_plan_panel() {
    let r = rig(&[say("good morning", "m1"), end()]);
    shows(&r.tb, &r.console, &["good morning", "● ready"]);
    r.panel_shows(&["☀ today"]);
    ctrl_a(&r.tb, &r.term);
    r.term.press(b"p");
    // Keys go to the panel the daemon has focused.
    let focused = wait_for(SHOWS, || {
        (client_field(&r.tb, &r.term, "#{pane_id}").as_deref() == Some(r.plan.as_str()))
            .then_some(())
    });
    assert!(
        focused.is_some(),
        "Ctrl-a p never focused the plan panel\n{}",
        what_happened(&r.tb, &r.term)
    );
    r.term.press(b"\t");
    r.panel_shows(&["◷ big picture"]);
    r.term.press(b"\t");
    r.panel_shows(&["☀ today"]);
    let screen = screen_of(&r.tb, &r.plan);
    assert!(!screen.contains("◷ big picture"), "{screen}");
}

/// An offer for a task that hasn't stalled is dropped, and the draft's answer says so.
#[test]
fn a_fresh_offer_is_dropped_and_said() {
    let r = rig(&drafting(
        &[
            "--line",
            "1:it is the one in your way",
            "--offer",
            "3:Open the popup",
        ],
        "drafted",
    ));
    let said = r.ran(0);
    assert!(
        said.contains("the parked offer was dropped: task #3 hasn't stalled"),
        "{said}"
    );
    r.panel_shows(&["☀ moa drafted your day"]);
}
