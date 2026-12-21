use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use moa_core::config::{AccountName, BrainName, Config, Form, caller_store};
use moa_core::model::AgentKind;

const HOME: &str = "/h";

fn home() -> &'static Path {
    Path::new(HOME)
}

fn brain(s: &str) -> BrainName {
    BrainName::parse(s).unwrap()
}

fn account(s: &str) -> AccountName {
    AccountName::parse(s).unwrap()
}

fn paths(v: &[&str]) -> Vec<PathBuf> {
    v.iter().map(PathBuf::from).collect()
}

fn err(text: &str) -> String {
    Config::parse(text, home()).unwrap_err().0
}

/// Spec §6.9's example, copied verbatim (comments included).
const SPEC_EXAMPLE: &str = r#"
[brains.default]
folders = ["~/private", "~/.config"]   # folders this brain owns: adopt, project add,
moa_account = "acct-b"                 #   untracked panes, seeding, new-session prefill
open_account = "acct-b"
[brains.work]
folders = ["~/work"]
moa_account = "acct-a"

[accounts.acct-a]
kind = "claude"
store = "~/.claude-acct-a"
brain = "work"                         # setup install acct-a --brain work --except …
except = ["~/private", "~/.config"]
[accounts.acct-b]
kind = "claude"
store = "~/.claude-acct-b"
only = ["~/private"]                   # setup only: the account works with moa only here
"#;

#[test]
fn the_spec_example_parses() {
    let c = Config::parse(SPEC_EXAMPLE, home()).unwrap();
    assert!(c.skipped_tables.is_empty());
    assert!(c.setup.skipped.is_empty());

    let d = &c.brains[&brain("default")];
    assert_eq!(d.folders, paths(&["/h/private", "/h/.config"]));
    assert_eq!(d.moa_account, Some(account("acct-b")));
    assert_eq!(d.open_account, Some(account("acct-b")));
    assert_eq!(d.spike_db, None);

    let w = &c.brains[&brain("work")];
    assert_eq!(w.folders, paths(&["/h/work"]));
    assert_eq!(w.moa_account, Some(account("acct-a")));
    assert_eq!(w.open_account, None);

    let a = &c.accounts[&account("acct-a")];
    assert_eq!(a.kind, AgentKind::Claude);
    assert_eq!(a.store, PathBuf::from("/h/.claude-acct-a"));
    assert_eq!(a.brain, Some(brain("work")));
    assert_eq!(a.except, paths(&["/h/private", "/h/.config"]));
    assert!(a.only.is_empty());

    let b = &c.accounts[&account("acct-b")];
    assert_eq!(b.kind, AgentKind::Claude);
    assert_eq!(b.store, PathBuf::from("/h/.claude-acct-b"));
    assert_eq!(b.launcher, None);
    assert_eq!(b.brain, None);
    assert_eq!(b.only, paths(&["/h/private"]));
    assert!(b.except.is_empty());
}

#[test]
fn no_file_means_one_default_brain() {
    let c = Config::from_file_text(None, home(), |p| p.to_path_buf()).unwrap();
    assert_eq!(c, Config::default());
    let d = c.brain(&BrainName::default_brain()).unwrap();
    assert!(d.folders.is_empty());
    assert_eq!(d.moa_account, None);
    assert!(c.brain(&brain("work")).is_none());
}

#[test]
fn from_file_text_parses_then_canonicalizes() {
    let text = "[brains.default]\nfolders = [\"~/link\"]\n";
    let c = Config::from_file_text(Some(text), home(), |p| {
        if p == Path::new("/h/link") {
            PathBuf::from("/real")
        } else {
            p.to_path_buf()
        }
    })
    .unwrap();
    assert_eq!(c.brains[&brain("default")].folders, paths(&["/real"]));
    assert!(Config::from_file_text(Some("[brains.Bad]"), home(), |p| p.to_path_buf()).is_err());
}

#[test]
fn a_configured_default_brain_is_returned_as_is() {
    let c = Config::parse("[brains.default]\nfolders = [\"/x\"]\n", home()).unwrap();
    assert_eq!(c.brain(&brain("default")).unwrap().folders, paths(&["/x"]));
}

#[test]
fn an_unknown_top_level_table_is_skipped() {
    let c = Config::parse("[layouts]\nx = 1\n[brains.default]\nfolders = []\n", home()).unwrap();
    assert_eq!(c.skipped_tables, vec!["layouts".to_string()]);
    assert!(c.brains.contains_key(&brain("default")));
}

#[test]
fn setup_skipped_is_read() {
    let c = Config::parse("[setup]\nskipped = [\"acct-a\"]\n", home()).unwrap();
    assert_eq!(c.setup.skipped, vec![account("acct-a")]);
    assert!(err("[setup]\nbogus = 1\n").starts_with("moa.toml line 2:"));
}

#[test]
fn empty_folder_entries_are_kept() {
    let c = Config::parse("[brains.default]\nfolders = [\"\", \"/x\"]\n", home()).unwrap();
    assert_eq!(c.brains[&brain("default")].folders, paths(&["", "/x"]));
}

#[test]
fn errors_are_one_plain_line() {
    let acct = |body: &str| format!("[accounts.acct-a]\nstore = \"/s\"\nkind = \"claude\"\n{body}");
    let cases: Vec<(String, &str)> = vec![
        (
            "[brains.Work]\n".into(),
            "moa.toml: \"Work\" isn't a brain name (use lowercase letters, digits, - and _)",
        ),
        (
            acct("except = [\"/x\"]\n"),
            "moa.toml: acct-a has except folders but no brain to send the rest to",
        ),
        (
            acct("brain = \"work\"\nonly = [\"/x\"]\n[brains.work]\n"),
            "moa.toml: acct-a can't both go to a brain and be limited to folders",
        ),
        (
            acct("brain = \"work\"\n"),
            "moa.toml: acct-a sends its sessions to the work brain, which isn't in moa.toml",
        ),
        (
            "[brains.default]\nmoa_account = \"acct-z\"\n".into(),
            "moa.toml: the default brain's moa_account acct-z isn't in [accounts]",
        ),
        (
            "[brains.default]\nfolders = [\"src\"]\n".into(),
            "moa.toml: the folder src in brains.default must start with / or ~",
        ),
        (
            "[brains.default]\nfolders = [\"~bob/x\"]\n".into(),
            "moa.toml: ~bob/x: only ~ or ~/… is understood",
        ),
        (
            "[accounts.acct-a]\nstore = \"/s\"\nkind = \"gemini\"\n".into(),
            "moa.toml: acct-a's kind must be claude or codex",
        ),
    ];
    for (input, want) in cases {
        let got = err(&input);
        assert_eq!(got, want, "input: {input}");
        assert!(!got.contains('\n'));
    }

    let got = err("[brains.default]\nfolder = []\n");
    assert!(got.starts_with("moa.toml line 2:"), "{got}");
    assert!(!got.contains('\n'));

    let got = err("[brains.default\n");
    assert!(got.starts_with("moa.toml line 1:"), "{got}");
    assert!(!got.contains('\n'));
}

#[test]
fn canonicalize_with_rewrites_every_path() {
    let mut c = Config::parse(
        r#"
[brains.default]
folders = ["~/link/a", ""]
[brains.work]
[accounts.acct-a]
kind = "claude"
store = "~/link"
brain = "work"
except = ["~/link/e", ""]
[accounts.acct-b]
kind = "claude"
store = "/s"
only = ["~/link/o"]
"#,
        home(),
    )
    .unwrap();
    c.canonicalize_with(|p| match p.strip_prefix("/h/link") {
        Ok(rest) => Path::new("/real").join(rest),
        Err(_) => p.to_path_buf(),
    });
    assert_eq!(c.brains[&brain("default")].folders, paths(&["/real/a", ""]));
    let a = &c.accounts[&account("acct-a")];
    assert_eq!(a.store, PathBuf::from("/real"));
    assert_eq!(a.except, paths(&["/real/e", ""]));
    let b = &c.accounts[&account("acct-b")];
    assert_eq!(b.store, PathBuf::from("/s"));
    assert_eq!(b.only, paths(&["/real/o"]));
}

#[test]
fn account_for_store_matches_the_store() {
    let c = Config::parse(SPEC_EXAMPLE, home()).unwrap();
    assert_eq!(
        c.account_for_store(Path::new("/h/.claude-acct-a")),
        Some(&account("acct-a"))
    );
    assert_eq!(
        c.account_for_store(Path::new("/h/.claude-acct-b")),
        Some(&account("acct-b"))
    );
    assert_eq!(c.account_for_store(Path::new("/h/.claude")), None);
}

#[test]
fn only_a_config_with_accounts_refuses_an_unlisted_one() {
    let listed = Config::parse(SPEC_EXAMPLE, home()).unwrap();
    assert!(listed.refuses_unlisted(None));
    assert!(!listed.refuses_unlisted(Some(&account("acct-a"))));
    let none = Config::parse("[brains.default]\nfolders = []\n", home()).unwrap();
    assert!(!none.refuses_unlisted(None));
}

#[test]
fn caller_store_defaults_to_dot_claude() {
    assert_eq!(caller_store(None, home()), PathBuf::from("/h/.claude"));
    assert_eq!(
        caller_store(Some(OsStr::new("")), home()),
        PathBuf::from("/h/.claude")
    );
    assert_eq!(
        caller_store(Some(OsStr::new("/x")), home()),
        PathBuf::from("/x")
    );
}

#[test]
fn an_explicit_empty_only_is_an_error() {
    let text = "[accounts.acct-b]\nkind = \"claude\"\nstore = \"~/.c\"\nonly = []\n";
    assert_eq!(
        Config::parse(text, home()).unwrap_err().to_string(),
        "moa.toml: only in accounts.acct-b is empty; remove it to let the account work everywhere"
    );
}

#[test]
fn two_spellings_of_one_store_are_caught_after_canonicalising() {
    let t = tempfile::Builder::new()
        .prefix("moa")
        .tempdir_in("/tmp")
        .unwrap();
    let r = t.path();
    std::fs::create_dir(r.join("real")).unwrap();
    std::os::unix::fs::symlink(r.join("real"), r.join("alias")).unwrap();
    let text = format!(
        "[accounts.acct-a]\nkind = \"claude\"\nstore = \"{r}/real\"\n\
         [accounts.acct-b]\nkind = \"claude\"\nstore = \"{r}/alias\"\n",
        r = r.display()
    );
    // Different spellings: parse alone can't tell.
    assert!(Config::parse(&text, home()).is_ok());
    let err = Config::from_file_text(Some(&text), home(), moa_platform::canonical).unwrap_err();
    assert!(
        err.to_string()
            .starts_with("moa.toml: acct-a and acct-b have the same store "),
        "{err}"
    );
}

#[test]
fn dotdot_in_a_path_is_an_error() {
    let cases = [
        (
            "[brains.default]\nfolders = [\"~/a/../b\"]\n",
            "moa.toml: the folder in brains.default can't contain ..",
        ),
        (
            "[accounts.x]\nkind = \"claude\"\nstore = \"~/.c\"\nbrain = \"default\"\nexcept = [\"/a/..\"]\n",
            "moa.toml: the folder in accounts.x.except can't contain ..",
        ),
        (
            "[accounts.x]\nkind = \"claude\"\nstore = \"~/.c\"\nonly = [\"~/../b\"]\n",
            "moa.toml: the folder in accounts.x.only can't contain ..",
        ),
        (
            "[accounts.x]\nkind = \"claude\"\nstore = \"/a/../.c\"\n",
            "moa.toml: the store in accounts.x can't contain ..",
        ),
        (
            "[accounts.x]\nkind = \"claude\"\nstore = \"~/.c\"\nlauncher = \"/a/../l\"\n",
            "moa.toml: the launcher in accounts.x can't contain ..",
        ),
        (
            "[brains.default]\nspike_db = \"/a/../d\"\n",
            "moa.toml: the spike_db in brains.default can't contain ..",
        ),
    ];
    for (text, want) in cases {
        assert_eq!(
            Config::parse(text, home()).unwrap_err().to_string(),
            want,
            "{text}"
        );
    }
}

#[test]
fn names_are_validated() {
    assert_eq!(BrainName::default_brain().as_str(), "default");
    assert_eq!(brain("work-2_x").to_string(), "work-2_x");
    for bad in ["", "Work", "-a", "_a", "a b", "a.b", &"a".repeat(33)] {
        assert!(BrainName::parse(bad).is_err(), "{bad}");
    }
    assert!(BrainName::parse(&"a".repeat(32)).is_ok());
    assert!(AccountName::parse("Acct.A-1_b").is_ok());
    for bad in ["", ".a", "-a", "a b", &"a".repeat(65)] {
        assert!(AccountName::parse(bad).is_err(), "{bad}");
    }
    assert!(AccountName::parse(&"a".repeat(64)).is_ok());
}

#[test]
fn a_misspelt_accounts_table_is_an_error() {
    assert_eq!(
        err("[acounts.x]\nkind = \"claude\"\n"),
        "moa.toml: [acounts] isn't a table moa knows; did you mean [accounts]?"
    );
}

#[test]
fn a_singular_brain_table_is_an_error() {
    assert_eq!(
        err("[brain.work]\nfolders = []\n"),
        "moa.toml: [brain] isn't a table moa knows; did you mean [brains]?"
    );
    // A distant name is still just skipped.
    assert!(Config::parse("[layouts]\nx = 1\n", home()).is_ok());
}

#[test]
fn empty_store_launcher_and_spike_db_are_errors() {
    assert_eq!(
        err("[accounts.acct-a]\nkind = \"claude\"\nstore = \"\"\n"),
        "moa.toml: the store in accounts.acct-a is empty; it must start with / or ~"
    );
    assert_eq!(
        err("[accounts.acct-a]\nkind = \"claude\"\nstore = \"/s\"\nlauncher = \"\"\n"),
        "moa.toml: the launcher in accounts.acct-a is empty; it must start with / or ~"
    );
    assert_eq!(
        err("[brains.default]\nspike_db = \"\"\n"),
        "moa.toml: the spike_db in brains.default is empty; it must start with / or ~"
    );
}

#[test]
fn acp_parses_and_expands() {
    let base = "[accounts.acct-a]\nkind = \"claude\"\nstore = \"~/.claude-acct-a\"\n";
    let c = Config::parse(&format!("{base}acp = \"~/bin/claude-agent-acp\"\n"), home()).unwrap();
    assert_eq!(
        c.accounts[&account("acct-a")].acp,
        Some(PathBuf::from("/h/bin/claude-agent-acp"))
    );
    let c = Config::parse(base, home()).unwrap();
    assert_eq!(c.accounts[&account("acct-a")].acp, None);
    // Refused as `launcher` is.
    assert_eq!(
        err(&format!("{base}acp = \"bin/acp\"\n")),
        "moa.toml: the acp bin/acp in accounts.acct-a must start with / or ~"
    );
    assert_eq!(
        err(&format!("{base}launcher = \"bin/claude\"\n")),
        "moa.toml: the launcher bin/claude in accounts.acct-a must start with / or ~"
    );
    assert_eq!(
        err(&format!("{base}acp = \"\"\n")),
        "moa.toml: the acp in accounts.acct-a is empty; it must start with / or ~"
    );
}

#[test]
fn two_accounts_cannot_share_a_store() {
    assert_eq!(
        err(
            "[accounts.acct-a]\nkind = \"claude\"\nstore = \"~/.c\"\n[accounts.acct-b]\nkind = \"claude\"\nstore = \"/h/.c\"\n"
        ),
        "moa.toml: acct-a and acct-b have the same store /h/.c"
    );
}

#[test]
fn one_folder_in_two_brains_is_an_error() {
    let text =
        "[brains.default]\nfolders = [\"~/shared\"]\n[brains.work]\nfolders = [\"~/shared/\"]\n";
    assert_eq!(
        err(text),
        "moa.toml: /h/shared is a folder of both brains.default and brains.work; a folder belongs to one brain"
    );
    // Listed twice in one brain is harmless; empty entries never clash.
    let fine =
        "[brains.default]\nfolders = [\"~/a\", \"~/a\", \"\"]\n[brains.work]\nfolders = [\"\"]\n";
    assert!(Config::parse(fine, home()).is_ok());
}

#[test]
fn one_folder_in_two_brains_is_caught_after_canonicalising() {
    let t = tempfile::Builder::new()
        .prefix("moa")
        .tempdir_in("/tmp")
        .unwrap();
    let r = t.path();
    std::fs::create_dir(r.join("real")).unwrap();
    std::os::unix::fs::symlink(r.join("real"), r.join("alias")).unwrap();
    let text = format!(
        "[brains.default]\nfolders = [\"{r}/real\"]\n[brains.work]\nfolders = [\"{r}/alias\"]\n",
        r = r.display()
    );
    // Different spellings: parse alone can't tell.
    assert!(Config::parse(&text, home()).is_ok());
    let err = Config::from_file_text(Some(&text), home(), moa_platform::canonical)
        .unwrap_err()
        .to_string();
    assert!(err.starts_with("moa.toml: "), "{err}");
    assert!(
        err.ends_with(
            " is a folder of both brains.default and brains.work; a folder belongs to one brain"
        ),
        "{err}"
    );
}

#[test]
fn the_most_specific_folder_owns_a_path() {
    let c = Config::parse(
        "[brains.default]\nfolders = [\"~\"]\n[brains.work]\nfolders = [\"~/work\"]\n\
         [brains.deep]\nfolders = [\"~/work/deep\"]\n",
        home(),
    )
    .unwrap();
    let owner = |p: &str| c.brain_for_folder(Path::new(p));
    assert_eq!(owner("/h/work/foo"), Some(brain("work")));
    assert_eq!(owner("/h/work"), Some(brain("work")));
    assert_eq!(owner("/h/work/deep/x"), Some(brain("deep")));
    assert_eq!(owner("/h/private/x"), Some(brain("default")));
    assert_eq!(owner("/h"), Some(brain("default")));
    // `~/work2` is not inside `~/work`.
    assert_eq!(owner("/h/work2/foo"), Some(brain("default")));
    // Outside every folder, relative, or climbing with `..`: nobody owns it.
    assert_eq!(owner("/elsewhere"), None);
    assert_eq!(owner("work/foo"), None);
    assert_eq!(owner("/h/work/../private"), None);
    // The order brains are listed in doesn't matter.
    let c = Config::parse(
        "[brains.work]\nfolders = [\"~/work\"]\n[brains.default]\nfolders = [\"~\"]\n",
        home(),
    )
    .unwrap();
    assert_eq!(
        c.brain_for_folder(Path::new("/h/work/x")),
        Some(brain("work"))
    );
    assert_eq!(Config::default().brain_for_folder(Path::new("/h")), None);
}

#[test]
fn a_brain_named_like_a_verb_is_refused() {
    for name in ["brief", "ls", "status", "daemon", "adopt-spike", "help"] {
        assert_eq!(
            err(&format!("[brains.{name}]\n")),
            format!("moa.toml: a brain can't be called {name}; moa uses that word for a command"),
        );
    }
    // A word that only looks like one is fine.
    Config::parse("[brains.briefs]\n", home()).unwrap();
}

/// Its scope file, `constitution.md`, would be moa's constitution file.
#[test]
fn a_brain_named_constitution_is_refused() {
    assert_eq!(
        err("[brains.constitution]\n"),
        "moa.toml: a brain can't be called constitution; moa's constitution file has that name"
    );
}

/// R17: how long an idle session waits before it goes to sleep, per brain. Absent is 6 hours,
/// `0` is never, and anything but a number of hours, 0 or more, is refused.
#[test]
fn sleep_after_hours_parses() {
    use moa_core::config::SleepAfter;
    let after =
        |text: &str| Config::parse(text, home()).map(|c| c.brains[&brain("default")].sleep_after);
    assert_eq!(after("[brains.default]\n").unwrap(), SleepAfter(21_600_000));
    assert_eq!(SleepAfter::default(), SleepAfter(21_600_000));
    assert_eq!(SleepAfter::default().ms(), Some(21_600_000));
    // An unconfigured default brain has the default too.
    let none = Config::default().brain(&brain("default")).unwrap();
    assert_eq!(none.sleep_after, SleepAfter::default());
    assert_eq!(
        after("[brains.default]\nsleep_after_hours = 0.5\n").unwrap(),
        SleepAfter(1_800_000)
    );
    assert_eq!(
        after("[brains.default]\nsleep_after_hours = 2\n").unwrap(),
        SleepAfter(7_200_000)
    );
    assert_eq!(
        after("[brains.default]\nsleep_after_hours = 0\n")
            .unwrap()
            .ms(),
        None
    );
    assert_eq!(
        after("[brains.default]\nsleep_after_hours = 0.0\n")
            .unwrap()
            .ms(),
        None
    );
    let refused =
        "moa.toml: sleep_after_hours in [brains.default] must be a number of hours, 0 or more";
    for bad in ["-1", "\"x\"", "-0.5", "nan", "inf", "true", "[1]"] {
        assert_eq!(
            err(&format!("[brains.default]\nsleep_after_hours = {bad}\n")),
            refused,
            "{bad}"
        );
    }
}

/// 5d: a terminal you haven't touched for `[ui] terminal_idle_hours` (default 2) shows as idle;
/// `0` turns the mark off, and anything but a number of hours, 0 or more, is refused.
/// `sleep_after_hours` reads its number the same way.
#[test]
fn terminal_idle_hours_parses() {
    use moa_core::config::{SleepAfter, hours_ms};
    let idle = |text: &str| Config::parse(text, home()).map(|c| c.ui.terminal_idle_ms);
    assert_eq!(idle("").unwrap(), 7_200_000);
    assert_eq!(Config::default().ui.terminal_idle_ms, 7_200_000);
    assert_eq!(
        idle("[ui]\nterminal_idle_hours = 0.5\n").unwrap(),
        1_800_000
    );
    assert_eq!(idle("[ui]\nterminal_idle_hours = 3\n").unwrap(), 10_800_000);
    assert_eq!(idle("[ui]\nterminal_idle_hours = 0\n").unwrap(), 0);
    let refused = "moa.toml: terminal_idle_hours in [ui] must be a number of hours, 0 or more";
    for bad in ["-1", "\"x\"", "-0.5", "nan", "inf", "true", "[1]"] {
        assert_eq!(
            err(&format!("[ui]\nterminal_idle_hours = {bad}\n")),
            refused,
            "{bad}"
        );
    }
    // The one reader both settings use.
    assert_eq!(hours_ms(&toml::Value::Float(0.5)), Some(1_800_000));
    assert_eq!(hours_ms(&toml::Value::Integer(0)), Some(0));
    assert_eq!(hours_ms(&toml::Value::Integer(-1)), None);
    assert_eq!(
        Config::parse("[brains.default]\nsleep_after_hours = 2\n", home())
            .unwrap()
            .brains[&brain("default")]
            .sleep_after,
        SleepAfter(7_200_000)
    );
}

/// A toast shows for `[ui] toast_seconds` (default 10), whole or fractional; `0` turns toasts
/// off, and anything but a number of seconds, 0 or more, is refused.
#[test]
fn toast_seconds_parses() {
    let toast = |text: &str| Config::parse(text, home()).map(|c| c.ui.toast_ms);
    assert_eq!(toast("").unwrap(), 10_000);
    assert_eq!(Config::default().ui.toast_ms, 10_000);
    assert_eq!(toast("[ui]\n").unwrap(), 10_000);
    assert_eq!(toast("[ui]\ntoast_seconds = 0\n").unwrap(), 0);
    assert_eq!(toast("[ui]\ntoast_seconds = 2.5\n").unwrap(), 2_500);
    assert_eq!(toast("[ui]\ntoast_seconds = 30\n").unwrap(), 30_000);
    let refused = "moa.toml: toast_seconds in [ui] must be a number of seconds, 0 or more";
    for bad in ["-1", "\"x\"", "-0.5", "nan", "inf", "true", "[1]"] {
        assert_eq!(
            err(&format!("[ui]\ntoast_seconds = {bad}\n")),
            refused,
            "{bad}"
        );
    }
}

/// V11: moa's terminal turns the mouse on unless `[ui] mouse = false`; anything but a boolean
/// is refused.
#[test]
fn ui_mouse_parses() {
    let mouse = |text: &str| Config::parse(text, home()).map(|c| c.ui.mouse);
    assert!(mouse("").unwrap(), "absent is on");
    assert!(Config::default().ui.mouse, "and so is the default config");
    assert!(mouse("[ui]\n").unwrap());
    assert!(mouse("[ui]\nmouse = true\n").unwrap());
    assert!(!mouse("[ui]\nmouse = false\n").unwrap());
    let refused = "moa.toml: mouse in [ui] must be true or false";
    for bad in ["\"no\"", "0", "1", "\"false\"", "[true]"] {
        assert_eq!(err(&format!("[ui]\nmouse = {bad}\n")), refused, "{bad}");
    }
}

/// S8: `Ctrl-a /` opens the picker as a popup unless `[ui] picker = "tab"`; anything else is
/// refused.
#[test]
fn ui_picker_parses() {
    let picker = |text: &str| Config::parse(text, home()).map(|c| c.ui.picker);
    assert_eq!(picker("").unwrap(), Form::Popup, "absent is the popup");
    assert_eq!(Config::default().ui.picker, Form::Popup);
    assert_eq!(picker("[ui]\n").unwrap(), Form::Popup);
    assert_eq!(picker("[ui]\npicker = \"popup\"\n").unwrap(), Form::Popup);
    assert_eq!(picker("[ui]\npicker = \"tab\"\n").unwrap(), Form::Tab);
    let refused = r#"moa.toml: picker in [ui] must be "popup" or "tab""#;
    for bad in ["\"drawer\"", "\"Popup\"", "\"\"", "true", "1", "[\"tab\"]"] {
        assert_eq!(err(&format!("[ui]\npicker = {bad}\n")), refused, "{bad}");
    }
}

/// A near miss is judged by the known name's length: for a short name, one edit that keeps
/// the first letter, so a short table of its own (`[api]`, `[tui]`, `[x]`) is skipped, not
/// taken for `[ui]`.
#[test]
fn a_short_table_is_not_taken_for_ui() {
    for other in ["api", "cli", "tui", "x", "ab", "iu"] {
        let text = format!("[{other}]\nx = 1\n");
        let config = Config::parse(&text, home()).unwrap_or_else(|e| panic!("{other}: {e}"));
        assert_eq!(config.skipped_tables, vec![other.to_string()]);
    }
    for near in ["uii", "ux", "u", "UI", "Ui"] {
        assert_eq!(
            err(&format!("[{near}]\nx = 1\n")),
            format!("moa.toml: [{near}] isn't a table moa knows; did you mean [ui]?"),
        );
    }
    // A swapped pair is one edit: `[mao]` is `[moa]` misspelt, and `[iu]` still isn't `[ui]`.
    assert_eq!(
        err("[mao]\nx = 1\n"),
        "moa.toml: [mao] isn't a table moa knows; did you mean [moa]?"
    );
    // The long names still take two edits.
    assert_eq!(
        err("[setp]\nx = 1\n"),
        "moa.toml: [setp] isn't a table moa knows; did you mean [setup]?"
    );
}

/// 6c: `[moa]` sets how moa's agent is woken and watched.
#[test]
fn moa_settings_default() {
    let want = |c: Config| {
        let m = c.moa;
        (
            m.wake_settle_ms,
            m.wake_gap_ms,
            m.wake_batch,
            m.watchdog_ms,
            m.watchdog_kill_ms,
            m.permission_wait_ms,
        )
    };
    let defaults = (45_000, 180_000, 8, 300_000, 30_000, 600_000);
    assert_eq!(want(Config::default()), defaults);
    assert_eq!(want(Config::parse("", home()).unwrap()), defaults);
    assert_eq!(want(Config::parse("[moa]\n", home()).unwrap()), defaults);
}

#[test]
fn moa_settings_parse() {
    let text = "[moa]\nwake_settle_seconds = 0\nwake_gap_seconds = 5\nwake_batch = 100\n\
                watchdog_seconds = 2\nwatchdog_kill_seconds = 1\npermission_wait_seconds = 90\n";
    let m = Config::parse(text, home()).unwrap().moa;
    assert_eq!(
        (
            m.wake_settle_ms,
            m.wake_gap_ms,
            m.wake_batch,
            m.watchdog_ms,
            m.watchdog_kill_ms,
            m.permission_wait_ms
        ),
        (0, 5_000, 100, 2_000, 1_000, 90_000)
    );
    let one = Config::parse("[moa]\nwake_batch = 1\n", home())
        .unwrap()
        .moa;
    assert_eq!((one.wake_batch, one.wake_gap_ms), (1, 180_000));
}

#[test]
fn bad_moa_settings_say_so() {
    let line = |key: &str, words: &str| format!("moa.toml: {key} in [moa] must be {words}");
    let batch = "a whole number from 1 to 100";
    assert_eq!(err("[moa]\nwake_batch = 0\n"), line("wake_batch", batch));
    assert_eq!(err("[moa]\nwake_batch = 101\n"), line("wake_batch", batch));
    assert_eq!(err("[moa]\nwake_batch = 1.5\n"), line("wake_batch", batch));
    assert_eq!(
        err("[moa]\nwatchdog_seconds = -1\n"),
        line("watchdog_seconds", "a whole number of seconds, 1 or more")
    );
    assert_eq!(
        err("[moa]\nwatchdog_kill_seconds = 0\n"),
        line(
            "watchdog_kill_seconds",
            "a whole number of seconds, 1 or more"
        )
    );
    assert_eq!(
        err("[moa]\npermission_wait_seconds = 0\n"),
        line(
            "permission_wait_seconds",
            "a whole number of seconds, 1 or more"
        )
    );
    assert_eq!(
        err("[moa]\npermission_wait_seconds = \"600\"\n"),
        line(
            "permission_wait_seconds",
            "a whole number of seconds, 1 or more"
        )
    );
    assert_eq!(
        err("[moa]\nwake_settle_seconds = \"45\"\n"),
        line(
            "wake_settle_seconds",
            "a whole number of seconds, 0 or more"
        )
    );
    assert_eq!(
        err("[moa]\nwake_gap_seconds = -3\n"),
        line("wake_gap_seconds", "a whole number of seconds, 0 or more")
    );
    // A misspelt key is toml's own line, as `folder = []` is.
    let typo = err("[moa]\nwake_setle_seconds = 45\n");
    assert!(typo.starts_with("moa.toml line "), "{typo}");
    assert!(typo.contains("wake_setle_seconds"), "{typo}");
}

#[test]
fn the_default_store_is_per_kind() {
    use moa_core::config::{agent_store, caller_store};
    use moa_core::model::AgentKind::{Claude, Codex};
    use std::ffi::OsStr;
    use std::path::Path;
    let home = Path::new("/h");
    assert_eq!(agent_store(Codex, None, home), Path::new("/h/.codex"));
    assert_eq!(
        agent_store(Codex, Some(OsStr::new("")), home),
        Path::new("/h/.codex")
    );
    assert_eq!(
        agent_store(Codex, Some(OsStr::new("/x")), home),
        Path::new("/x")
    );
    for dir in [None, Some(OsStr::new("")), Some(OsStr::new("/x"))] {
        assert_eq!(caller_store(dir, home), agent_store(Claude, dir, home));
    }
}
