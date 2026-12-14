//! `Ctrl-a L`: every layout in a menu on the pressing client, the presets first, the current
//! one marked, each entry sending `moa:layout NAME SESSION CLIENT` back to moa; and `Ctrl-a 5`
//! to `9`, your own layouts by position. Both read `layouts.json` again first, and both apply
//! a layout as `moactl layout apply` does.

mod common;

use std::path::PathBuf;

use moa_core::config::{BrainName, Config};
use moa_core::effect::{Effect, Input, TmuxIn, TmuxToken, handle_checked};
use moa_core::op::{ConnId, Done, Op, ReqId};
use moa_core::state::{CallerInfo, Deps, State};
use moa_core::tmux::cmd::Cmd;
use moa_core::tmux::ids::{ClientName, Generation};
use moa_core::tmux::notify::Notification;
use moa_core::{Now, UtcMs};

use common::layouts::{layouts_hold, read_layouts};
use common::{at, queries, the_listing};

/// The user's terminal, attached to the cockpit's session `$0`.
const TTY: &str = "/dev/ttys1";
/// moa's control client.
const CTL: &str = "client-9";

/// Your own layout `mine`: the tree beside the console.
const MINE: &str = r#"{"layouts": {"mine": {"split": "h", "children": [
    {"panel": "tree"}, {"panel": "console"}]}}}"#;

const TITLE: &str = "#[align=centre fg=#88c0d0 bold] layouts ";

fn now() -> Now {
    at(UtcMs(1_000_000))
}

fn feed(st: &mut State, t: TmuxIn) -> Vec<Effect> {
    handle_checked(st, Input::Tmux(t), now())
}

/// A started core whose `layouts.json` holds `file`, its link down.
fn started(file: Option<&str>) -> State {
    layouts_hold(file);
    let deps = Deps {
        home: PathBuf::from("/tmp/moa-layouts-menu-test"),
        read_text: read_layouts,
        layouts_file: PathBuf::from("/tmp/moa-layouts-menu-test/layouts.json"),
        ..Deps::default()
    };
    let mut st = State::new(BrainName::default_brain(), Config::default()).with_deps(deps);
    handle_checked(&mut st, Input::Startup(Box::default()), now());
    st
}

/// [`started`], its link up. The link's own first listing shows no session `moa`, so it
/// builds nothing by itself.
fn up(file: Option<&str>) -> State {
    let mut st = started(file);
    feed(
        &mut st,
        TmuxIn::Connected {
            conn: 1,
            generation: Generation {
                pid: 10,
                start: 1000,
            },
            version: "3.5a".into(),
            ctl: ClientName(CTL.into()),
            socket: "moa".into(),
        },
    );
    let lists = vec![
        Ok(vec!["S $1 _moa".to_string()]),
        Ok(Vec::new()),
        Ok(vec![format!("C 1 $1 {CTL}")]),
        Ok(Vec::new()),
    ];
    feed(
        &mut st,
        TmuxIn::Replies {
            conn: 1,
            token: TmuxToken::Refresh,
            results: lists,
        },
    );
    st
}

fn message(st: &mut State, text: &str) -> Vec<Effect> {
    feed(st, TmuxIn::Notification(Notification::Message(text.into())))
}

/// `Ctrl-a` and the key whose mailbox word is `word`, pressed on [`TTY`] in tab `%3`.
fn key(st: &mut State, word: &str) -> Vec<Effect> {
    message(st, &format!("moa:key {word} %3 $0 {TTY}"))
}

/// The layouts menu's entry for `name` picked on [`TTY`].
fn picked(st: &mut State, name: &str) -> Vec<Effect> {
    message(st, &format!("moa:layout {name} $0 {TTY}"))
}

/// `moactl layout apply name`.
fn apply(st: &mut State, name: &str) -> Vec<Effect> {
    let op = Op::LayoutApply {
        name: Some(name.into()),
    };
    handle_checked(
        st,
        Input::Client {
            conn: ConnId(1),
            req: ReqId(1),
            caller: CallerInfo::default(),
            op,
        },
        now(),
    )
}

/// The one `display-menu` sent in `fx`, on the link, waiting for no answer; `fx` sends
/// nothing else to tmux.
fn the_menu(fx: &[Effect]) -> Cmd {
    let tmux: Vec<&Effect> = fx
        .iter()
        .filter(|e| matches!(e, Effect::Tmux { .. }))
        .collect();
    match &tmux[..] {
        [
            Effect::Tmux {
                conn: 1,
                cmds,
                token: None,
            },
        ] if cmds.len() == 1 && cmds[0].name() == "display-menu" => {
            assert_eq!(cmds[0].check(), Ok(()), "{}", cmds[0].line());
            cmds[0].clone()
        }
        other => panic!("not one menu: {other:?}"),
    }
}

/// A menu's entries after its flags: `(label, key, command)`, or `None` for a separator. The
/// menu is on [`TTY`], over the window of the session it pressed the key in (`$0`).
fn entries(menu: &Cmd) -> Vec<Option<(String, String, String)>> {
    let argv = menu.argv();
    assert_eq!(
        argv[..11],
        [
            "-c", TTY, "-t", "$0", "-T", TITLE, "-x", "C", "-y", "C", "--"
        ],
        "{argv:?}"
    );
    let mut rest = argv[11..].iter();
    let mut out = Vec::new();
    while let Some(label) = rest.next() {
        if label.is_empty() {
            out.push(None);
            continue;
        }
        let key = rest.next().expect("a key").clone();
        let command = rest.next().expect("a command").clone();
        out.push(Some((label.clone(), key, command)));
    }
    out
}

/// The entry for layout `name`: labelled `label` (`● ` for the current one, else two
/// spaces), shortcut `key`, sending `moa:layout name $0 TTY` back to moa.
fn entry(label: &str, key: &str, name: &str) -> Option<(String, String, String)> {
    let command = format!("display-message -c {CTL} -l 'moa:layout {name} $0 {TTY}'");
    Some((label.into(), key.into(), command))
}

/// The notices `fx` shows [`TTY`].
fn notices(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Tmux {
                cmds, token: None, ..
            } => Some(cmds),
            _ => None,
        })
        .flatten()
        .filter(|c| c.name() == "display-message" && c.argv().get(1) == Some(&TTY.into()))
        .map(|c| c.argv().last().unwrap().clone())
        .collect()
}

/// One pane in the cockpit's listing: `%N` in window `@W` of session `$S`, in the cockpit or
/// not, tagged with `view` (empty: none).
fn pane(id: u32, window: u32, session: u32, in_cockpit: bool, view: &str) -> String {
    format!(
        "P %{id} @{window} ${session} 1 1 0 {}  0 {view}",
        u8::from(in_cockpit)
    )
}

/// The cockpit's listing, answered: a shell in the cockpit, the tree, console, plan and
/// empty slot parked, and the user's terminal on the cockpit.
fn cockpit_lists() -> Vec<Result<Vec<String>, String>> {
    vec![
        Ok(vec!["S $0 moa".into(), "S $1 _moa".into()]),
        Ok(vec![
            pane(1, 1, 0, true, ""),
            pane(2, 102, 1, false, "tree"),
            pane(3, 103, 1, false, "console"),
            pane(4, 104, 1, false, "plan"),
            pane(5, 105, 1, false, "empty-slot"),
        ]),
        Ok(vec![format!("C 1 $1 {CTL}"), format!("C 0 $0 {TTY}")]),
        Ok(Vec::new()),
    ]
}

fn answer(st: &mut State, n: u64, results: Vec<Result<Vec<String>, String>>) -> Vec<Effect> {
    feed(
        st,
        TmuxIn::Replies {
            conn: 1,
            token: TmuxToken::Query(n),
            results,
        },
    )
}

/// A layout switch that `fx` started, run to its end: the chain it sent, and what its end
/// said.
fn switched(st: &mut State, fx: &[Effect]) -> (Vec<Cmd>, Vec<Effect>) {
    let n = the_listing(fx);
    let fx = answer(st, n, cockpit_lists());
    let [(n, chain)] = &queries(&fx)[..] else {
        panic!("not one chain: {fx:?}");
    };
    let done = answer(st, *n, vec![Ok(Vec::new())]);
    (chain.clone(), done)
}

fn reply(fx: &[Effect]) -> Result<Done, String> {
    match &fx
        .iter()
        .filter_map(|e| match e {
            Effect::Reply { result, .. } => Some(result.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()[..]
    {
        [result] => result.clone().map_err(|e| e.0),
        other => panic!("not one reply: {other:?}"),
    }
}

#[test]
fn ctrl_a_l_opens_a_menu_of_every_layout_on_the_pressing_client() {
    let mut st = up(Some(MINE));
    let menu = the_menu(&key(&mut st, "layouts"));
    assert_eq!(
        entries(&menu),
        [
            entry("● cockpit", "1", "cockpit"),
            entry("  focus", "2", "focus"),
            entry("  classic", "3", "classic"),
            entry("  triage", "4", "triage"),
            None,
            entry("  mine", "5", "mine"),
        ]
    );
    // As tmux reads it: each command one word, which the menu expands as a format (nothing
    // to expand here) and tmux's parser then reads as `display-message -c client-9 -l
    // 'moa:layout …'`. The session's id is quoted too: bare, `$0` could be read as an
    // environment variable.
    assert_eq!(
        menu.line(),
        "display-menu -c /dev/ttys1 -t '$0' \
         -T '#[align=centre fg=#88c0d0 bold] layouts ' -x C -y C -- \
         '● cockpit' 1 'display-message -c client-9 -l '\\''moa:layout cockpit $0 /dev/ttys1'\\''' \
         '  focus' 2 'display-message -c client-9 -l '\\''moa:layout focus $0 /dev/ttys1'\\''' \
         '  classic' 3 'display-message -c client-9 -l '\\''moa:layout classic $0 /dev/ttys1'\\''' \
         '  triage' 4 'display-message -c client-9 -l '\\''moa:layout triage $0 /dev/ttys1'\\''' \
         '' \
         '  mine' 5 'display-message -c client-9 -l '\\''moa:layout mine $0 /dev/ttys1'\\'''"
    );
}

/// The current layout is this brain's (`layout.current`): `mine` here.
#[test]
fn the_menu_marks_the_current_layout() {
    let mut st = up(Some(MINE));
    let fx = key(&mut st, "layout-5");
    let (_, done) = switched(&mut st, &fx);
    assert_eq!(notices(&done), ["moa: layout mine applied"]);
    let menu = the_menu(&key(&mut st, "layouts"));
    let labels: Vec<String> = entries(&menu)
        .into_iter()
        .map(|e| e.map(|(label, ..)| label).unwrap_or_default())
        .collect();
    assert_eq!(
        labels,
        [
            "  cockpit",
            "  focus",
            "  classic",
            "  triage",
            "",
            "● mine"
        ]
    );
}

/// A name may hold what means something to tmux. Each entry goes through four readings, and
/// is written for each, innermost first:
///
/// 4. `display-message -l` sends its text literally: no format expansion, so nothing to do.
/// 3. tmux's parser reads the picked entry's command: the text is one single-quoted word,
///    `'` written `'\''` (`quote`).
/// 2. The menu expands each entry's label and command as a format when it opens: every `#`
///    doubled, but a run of `#` before `[`, which the expansion leaves as it is. A label is
///    then drawn as styled text, where a run of `#` is half as many and `#[` starts a style:
///    so a label's `#` is doubled once more (`####`, or `##[` for `#[`).
/// 1. tmux's parser reads the `display-menu` moa sends: each label and command one quoted
///    word (`quote`, by `Cmd::line`), after `--`, so no label is read as a flag.
///
/// A real tmux (3.8) showed these names in the menu as they are, and sent them back byte for
/// byte.
#[test]
fn an_awkward_name_is_quoted_for_every_expansion() {
    let awkward = r#"w#'x;"{y}"#;
    let styled = "s#[fg=red]";
    let file =
        r#"{"layouts": {"w#'x;\"{y}": {"panel": "console"}, "s#[fg=red]": {"panel": "tree"}}}"#;
    let mut st = up(Some(file));
    let menu = the_menu(&key(&mut st, "layouts"));
    let label = r#"  w####'x;"{y}"#;
    let command = r#"display-message -c client-9 -l 'moa:layout w##'\''x;"{y} $0 /dev/ttys1'"#;
    assert_eq!(
        entries(&menu)[5],
        Some((label.into(), "5".into(), command.into()))
    );
    assert!(
        menu.line().contains(
            r#" '' '  w####'\''x;"{y}' 5 'display-message -c client-9 -l '\''moa:layout w##'\''\'\'''\''x;"{y} $0 /dev/ttys1'\''' "#
        ),
        "{}",
        menu.line()
    );
    assert_eq!(
        entries(&menu)[6],
        Some((
            "  s##[fg=red]".into(),
            "6".into(),
            "display-message -c client-9 -l 'moa:layout s#[fg=red] $0 /dev/ttys1'".into()
        ))
    );
    // What the menu sends back when it is picked applies that very layout.
    for name in [awkward, styled] {
        let fx = picked(&mut st, name);
        let (_, done) = switched(&mut st, &fx);
        assert_eq!(notices(&done), [format!("moa: layout {name} applied")]);
    }
}

#[test]
fn no_own_layouts_means_no_separator() {
    let mut st = up(None);
    let menu = the_menu(&key(&mut st, "layouts"));
    assert_eq!(
        entries(&menu),
        [
            entry("● cockpit", "1", "cockpit"),
            entry("  focus", "2", "focus"),
            entry("  classic", "3", "classic"),
            entry("  triage", "4", "triage"),
        ]
    );
}

/// A hand-written name `layout.set` wouldn't save (a space, a newline) can't come back in a
/// `moa:layout` line: the menu leaves it out and still opens, and its digit still applies it.
#[test]
fn a_name_that_is_not_one_word_is_left_out_of_the_menu() {
    let file = r#"{"layouts": {"two words": {"panel": "console"}, "a\nb": {"panel": "tree"},
        "mine": {"panel": "plan"}}}"#;
    let mut st = up(Some(file));
    let menu = the_menu(&key(&mut st, "layouts"));
    assert_eq!(entries(&menu)[4..], [None, entry("  mine", "7", "mine")]);
    let fx = key(&mut st, "layout-5");
    let (_, done) = switched(&mut st, &fx);
    assert_eq!(notices(&done), ["moa: layout two words applied"]);
}

/// Six own layouts are all listed; past the ninth key there is no shortcut (`''`).
#[test]
fn own_layouts_past_the_ninth_are_listed_without_a_shortcut() {
    let names: Vec<String> = (0..6).map(|i| format!("own{i}")).collect();
    let file = format!(
        r#"{{"layouts": {{{}}}}}"#,
        names
            .iter()
            .map(|n| format!(r#""{n}": {{"panel": "console"}}"#))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let mut st = up(Some(&file));
    let got = entries(&the_menu(&key(&mut st, "layouts")));
    assert_eq!(got.len(), 4 + 1 + 6);
    assert_eq!(got[9], entry("  own4", "9", "own4"));
    assert_eq!(got[10], entry("  own5", "", "own5"));
}

#[test]
fn the_menu_reads_the_file_again() {
    let mut st = up(Some(MINE));
    layouts_hold(Some(
        r#"{"layouts": {"mine": {"panel": "console"}, "late": {"panel": "tree"}}}"#,
    ));
    let got = entries(&the_menu(&key(&mut st, "layouts")));
    assert_eq!(
        got[5..],
        [entry("  mine", "5", "mine"), entry("  late", "6", "late")]
    );
}

#[test]
fn a_broken_file_keeps_the_last_good_list() {
    let mut st = up(Some(MINE));
    layouts_hold(Some("{ not json"));
    let got = entries(&the_menu(&key(&mut st, "layouts")));
    assert_eq!(got[4..], [None, entry("  mine", "5", "mine")]);
    // `Ctrl-a 5` still applies it, and says what `layout.apply` says of the file.
    let fx = key(&mut st, "layout-5");
    let (_, done) = switched(&mut st, &fx);
    assert_eq!(
        notices(&done),
        [
            "moa: layout mine applied\nlayouts.json has an error: key must be a string at line 1 \
          column 3"
        ]
    );
}

#[test]
fn ctrl_a_l_with_the_link_down_does_nothing() {
    let mut st = started(Some(MINE));
    let fx = key(&mut st, "layouts");
    assert!(fx.is_empty(), "{fx:?}");
}

/// `Ctrl-a 5` builds what `moactl layout apply mine` builds, and says so on the client.
#[test]
fn ctrl_a_5_applies_your_first_own_layout() {
    let mut st = up(Some(MINE));
    let fx = key(&mut st, "layout-5");
    let (by_key, done) = switched(&mut st, &fx);
    assert_eq!(notices(&done), ["moa: layout mine applied"]);

    let mut other = up(Some(MINE));
    let fx = apply(&mut other, "mine");
    let (by_apply, done) = switched(&mut other, &fx);
    assert_eq!(
        reply(&done).map(|d| d.text),
        Ok("layout mine applied".into())
    );
    assert_eq!(by_key, by_apply);
}

#[test]
fn ctrl_a_7_with_two_own_layouts_says_so() {
    let file = r#"{"layouts": {"mine": {"panel": "console"}, "b": {"panel": "tree"}}}"#;
    let mut st = up(Some(file));
    let fx = key(&mut st, "layout-7");
    assert!(queries(&fx).is_empty(), "{fx:?}");
    assert_eq!(
        notices(&fx),
        ["moa: no layout on 7: your own layouts take 5 to 9, in layouts.json's order"]
    );
}

#[test]
fn ctrl_a_5_reads_the_file_again() {
    let mut st = up(None);
    assert_eq!(
        notices(&key(&mut st, "layout-5")),
        ["moa: no layout on 5: your own layouts take 5 to 9, in layouts.json's order"]
    );
    layouts_hold(Some(MINE));
    let fx = key(&mut st, "layout-5");
    let (_, done) = switched(&mut st, &fx);
    assert_eq!(notices(&done), ["moa: layout mine applied"]);
}

/// A picked entry builds what `Ctrl-a 5` builds for the same layout. A name that has gone
/// since the menu opened gets `layout.apply`'s refusal.
#[test]
fn moa_layout_line_applies_that_layout() {
    let mut st = up(Some(MINE));
    let fx = picked(&mut st, "mine");
    let (by_line, done) = switched(&mut st, &fx);
    assert_eq!(notices(&done), ["moa: layout mine applied"]);

    let mut other = up(Some(MINE));
    let fx = key(&mut other, "layout-5");
    let (by_key, _) = switched(&mut other, &fx);
    assert_eq!(by_line, by_key);

    let fx = picked(&mut st, "nope");
    assert!(queries(&fx).is_empty(), "{fx:?}");
    assert_eq!(
        notices(&fx),
        ["moa: no layout 'nope' (have: cockpit, focus, classic, triage, mine)"]
    );
}
