//! The verb grammar: one clap grammar shared by the `moactl` CLI, suggestion actions and the
//! console's `/commands`.
//!
//! Pure: parsing and mapping to an [`Op`], no IO. A verb the daemon can't run yet maps to
//! [`VerbError::NotYet`].

use std::fmt;
use std::path::{Component, Path, PathBuf};

use clap::builder::PossibleValuesParser;
use clap::{ArgMatches, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use moa_core::caffeinate::Hand;
use moa_core::console;
use moa_core::layout::{LEAVES, Leaf};
use moa_core::model::{ACTION_VERBS, SuggestionAction, TaskId};
use moa_core::op::{
    ADOPT_USAGE, Answer, ChoiceSpec, NoParams, OfferSpec, Op, PlanLineSpec, SLEEP_USAGE, TaskAdd,
    TaskSet,
};
use moa_core::terminals::parse_after;
use moa_core::tmux::ids::PaneId;

/// What `moactl` parses: a global `--json` and one verb.
#[derive(Parser, Debug)]
#[command(name = "moactl", infer_long_args = true)]
pub struct Moactl {
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub verb: Verb,
}

impl Moactl {
    /// clap's parse, then each `--do` paired with the `--choice` before it by its place on
    /// the line ([`ArgMatches::indices_of`]), then [`Moactl::settled`]. Every parse of a
    /// `Moactl` goes through it: clap keeps each flag's values apart, so only here is their
    /// order known.
    pub fn from_argv<I, T>(argv: I) -> Result<Moactl, clap::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        let mut cmd = Moactl::command();
        let mut matches = cmd.try_get_matches_from_mut(argv)?;
        let order = match matches.subcommand() {
            Some(("suggest", sub)) => suggest_order(sub),
            _ => Vec::new(),
        };
        let mut parsed =
            Moactl::from_arg_matches_mut(&mut matches).map_err(|e| e.format(&mut cmd))?;
        if let Verb::Suggest { order: o, .. } = &mut parsed.verb {
            *o = order;
        }
        Ok(parsed.settled())
    }

    /// The parse with a `--json` that `term`'s trailing words took in (`term ls --json`,
    /// `term FOLDER --json`) given back to the global flag. A name's or a note's words are
    /// kept as they are: they may hold anything.
    pub fn settled(mut self) -> Moactl {
        if let Verb::Term { args, .. } = &mut self.verb {
            let free_text = matches!(args.first().map(String::as_str), Some("name" | "note"));
            if !free_text && args.iter().any(|a| a == "--json") {
                args.retain(|a| a != "--json");
                self.json = true;
            }
        }
        self
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum GroupOp {
    Add,
    Rename,
    Rm,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum TaskOp {
    Add,
    Set,
    Ls,
    Skip,
    Show,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum PlanOp {
    Draft,
    Show,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum SuggestionOp {
    Yes,
    No,
    Later,
    Ls,
    Answer,
}

/// One `--choice` or `--do` of `suggest`, in the order they were typed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Part {
    Choice(String),
    Do(String),
}

/// `suggest`'s `--choice` and `--do` values in argv order. The ids are the fields' names.
fn suggest_order(sub: &ArgMatches) -> Vec<Part> {
    let flag = |id: &str, part: fn(String) -> Part| -> Vec<(usize, Part)> {
        match (sub.indices_of(id), sub.get_many::<String>(id)) {
            (Some(at), Some(values)) => at.zip(values.cloned().map(part)).collect(),
            _ => Vec::new(),
        }
    };
    let mut parts = flag("choices", Part::Choice);
    parts.extend(flag("actions", Part::Do));
    parts.sort_by_key(|(at, _)| *at);
    parts.into_iter().map(|(_, p)| p).collect()
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum LayoutOp {
    List,
    Show,
    Apply,
    Set,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum WorktreeOp {
    New,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum SetupOp {
    List,
    Install,
    Only,
    Remove,
    Skip,
}

fn who() -> PossibleValuesParser {
    PossibleValuesParser::new(["you", "agent", "other"])
}

fn priority() -> PossibleValuesParser {
    PossibleValuesParser::new(["p0", "p1", "p2", ""])
}

/// Every verb of `moactl`.
#[derive(Subcommand, Debug)]
pub enum Verb {
    /// List sessions.
    Ls {
        #[arg(long)]
        all: bool,
    },
    /// Find a session.
    Find { q: String },
    /// Set a session's title or group.
    Set {
        id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        group: Option<String>,
    },
    /// Set the console's button bar: `/command` lines; none clears moa's list.
    Bar { commands: Vec<String> },
    /// Archive sessions.
    Archive {
        #[arg(required = true)]
        ids: Vec<String>,
    },
    /// Add, rename or remove a group.
    Group {
        op: GroupOp,
        #[arg(required = true)]
        args: Vec<String>,
    },
    /// Remember a note.
    Note {
        text: String,
        #[arg(long)]
        project: Option<String>,
        #[arg(long, default_value = "fact")]
        kind: String,
    },
    /// Show a project; with --add PATH, make that folder a new project; `set` and `rename`
    /// change one.
    #[command(override_usage = PROJECT_USAGE)]
    Project {
        /// NAME, `set NAME` or `rename OLD NEW`.
        #[arg(required = true, value_name = "NAME")]
        args: Vec<String>,
        #[arg(long, value_name = "PATH")]
        add: Option<String>,
        #[arg(long)]
        summary: Option<String>,
        // `project set`: `paused`, `active` or `done`.
        #[arg(long)]
        status: Option<String>,
        // `project set`: the day moa looks at it again, in the due-date grammar.
        #[arg(long, value_name = "DATE")]
        look: Option<String>,
        // `project set`: moa's note for the project's row; `""` clears it.
        #[arg(long, value_name = "TEXT")]
        hint: Option<String>,
        // `project rename`: the project's new folder.
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
    },
    /// Add, change, list, skip or show tasks.
    #[command(override_usage = TASK_USAGE)]
    Task {
        op: TaskOp,
        args: Vec<String>,
        #[arg(long)]
        today: bool,
        #[arg(long)]
        not_today: bool,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        blocked_on: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, value_parser = who())]
        who: Option<String>,
        #[arg(long)]
        due: Option<String>,
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        all: bool,
        #[arg(long, value_parser = priority())]
        priority: Option<String>,
        // `task add`: the parent task's id, for a step.
        #[arg(long, value_name = "ID")]
        under: Option<String>,
        // `task set`: the day moa looks at it again, in the due-date grammar.
        #[arg(long, value_name = "DATE")]
        look: Option<String>,
        // `task set`: the tasks it blocks.
        #[arg(long, value_name = "ID,ID")]
        blocks: Option<String>,
    },
    /// Propose something. Each --do is an action of yes, or of the --choice before it;
    /// "not now" is added.
    Suggest {
        text: String,
        #[arg(long = "do", value_name = "MOACTL-ARGS")]
        actions: Vec<String>,
        /// The task the card coaches; it needs --choice.
        #[arg(long, value_name = "ID")]
        task: Option<i64>,
        /// A button of the card, in order; the --do after it are its actions.
        #[arg(long = "choice", value_name = "LABEL")]
        choices: Vec<String>,
        /// The --choice and --do in argv order, filled by [`Moactl::from_argv`].
        #[arg(skip)]
        order: Vec<Part>,
    },
    /// moa's agent drafts today's plan, or anyone shows where the day stands.
    #[command(override_usage = PLAN_USAGE)]
    Plan {
        op: PlanOp,
        /// `ID:REASON`, up to 3 lines of the day.
        #[arg(long = "line", value_name = "ID:REASON")]
        lines: Vec<String>,
        /// `ID:REASON`, up to 3 to swap in.
        #[arg(long = "spare", value_name = "ID:REASON")]
        spares: Vec<String>,
        /// `ID:STEP`, one parked offer.
        #[arg(long = "offer", value_name = "ID:STEP")]
        offers: Vec<String>,
    },
    /// Answer a suggestion: yes, later or no, or answer ID CHOICE on a card with choices.
    #[command(override_usage = SUGGESTION_USAGE)]
    Suggestion {
        op: SuggestionOp,
        id: Option<i64>,
        /// The choice to answer with: its label or its number, or n for not now.
        choice: Option<String>,
    },
    /// The morning brief.
    Brief,
    /// What needs attention.
    Attention,
    /// Open a folder in a new agent session.
    Open {
        path: String,
        #[arg(long)]
        account: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        group: Option<String>,
        #[arg(long)]
        prompt: Option<String>,
        #[arg(long)]
        bg: bool,
    },
    /// Resume a session.
    Resume {
        id: String,
        #[arg(long)]
        bg: bool,
        /// The Codex account that holds the conversation, when moa has never seen it and
        /// the id is a full one.
        #[arg(long)]
        account: Option<String>,
    },
    /// Focus a session.
    Focus { q: String },
    /// Close a session's agent.
    Close { id: String },
    /// Put agents to sleep to free memory.
    Sleep {
        ids: Vec<String>,
        #[arg(long)]
        dry_run: bool,
        // A negative number reaches `to_op`, which says what is wrong with it.
        #[arg(long, value_name = "HOURS", allow_negative_numbers = true)]
        idle: Option<f64>,
    },
    /// A plain shell in a new tab.
    #[command(override_usage = TERM_USAGE)]
    Term {
        /// `[FOLDER]`, or `ls`, `name`, `note`, `close` or `timeout` and what it takes.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        pane: Option<String>,
    },
    /// Adopt an agent running in a tab.
    Adopt {
        pane: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        group: Option<String>,
        #[arg(long)]
        id: Option<String>,
    },
    /// Restart an adopted agent in a tab moa tracks.
    Restart { id: String },
    /// Go to a panel.
    Goto { panel: String },
    /// List, show, apply or set layouts.
    Layout { op: LayoutOp, args: Vec<String> },
    /// The agents you can ask.
    Peers,
    /// Ask another agent and wait for the reply.
    Ask {
        to: String,
        text: String,
        #[arg(long, default_value_t = moa_core::asks::ASK_WAIT_DEFAULT_MS / 1_000)]
        timeout: i64,
    },
    /// Wait again for the reply to an ask.
    Reply {
        id: i64,
        #[arg(long, default_value_t = moa_core::asks::ASK_WAIT_DEFAULT_MS / 1_000)]
        timeout: i64,
    },
    /// Recent asks between agents.
    Asks,
    /// Past conversations whose title or folder holds every word.
    Conversations { words: Vec<String> },
    /// Hand work to an agent session without waiting (`new` opens one for the task).
    Send {
        session: String,
        text: String,
        #[arg(long, value_name = "ID")]
        task: Option<String>,
    },
    /// Keep the machine awake while agents work: on, off, or no (not now); none flips it.
    Caffeinate { to: Option<String> },
    /// A new git worktree on a new branch, and a session in it: `new PROJECT NAME`, where a
    /// PROJECT starting with `/`, `~` or `.` is a folder.
    #[command(override_usage = WORKTREE_USAGE)]
    Worktree {
        op: WorktreeOp,
        args: Vec<String>,
        /// Open the session under this account, not the one moa would pick.
        #[arg(long)]
        account: Option<String>,
        /// Leave the new tab in the background.
        #[arg(long)]
        bg: bool,
    },
    /// Install moa's tracking hook in your accounts.
    Setup {
        op: Option<SetupOp>,
        name: Option<String>,
        folders: Vec<String>,
        #[arg(long)]
        brain: Option<String>,
        #[arg(long = "except", num_args = 1.., value_name = "FOLDER")]
        exceptions: Vec<String>,
    },
    /// Import herdr's state.
    ImportHerdr,
}

/// Every verb name, for `moa <verb>` dispatch.
pub const VERB_NAMES: &[&str] = &[
    "ls",
    "find",
    "set",
    "archive",
    "bar",
    "group",
    "note",
    "project",
    "task",
    "suggest",
    "suggestion",
    "plan",
    "brief",
    "attention",
    "open",
    "resume",
    "focus",
    "close",
    "sleep",
    "term",
    "adopt",
    "restart",
    "goto",
    "layout",
    "peers",
    "ask",
    "reply",
    "asks",
    "conversations",
    "send",
    "caffeinate",
    "worktree",
    "setup",
    "import-herdr",
];

/// What turning a verb into an op needs to know about where it was typed.
pub struct VerbCtx {
    /// The directory a relative path is relative to; `None` in a suggestion action, and for a
    /// console command with no folder to give.
    pub cwd: Option<PathBuf>,
    pub home: PathBuf,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum VerbError {
    NotYet(&'static str),
    Usage(String),
    /// A relative path, with no folder to join it to.
    NotFull,
}

impl fmt::Display for VerbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VerbError::NotYet(v) => write!(f, "moactl {v} isn't in this build yet"),
            VerbError::Usage(u) => f.write_str(u),
            VerbError::NotFull => f.write_str("use a full path"),
        }
    }
}

impl std::error::Error for VerbError {}

const GROUP_USAGE: &str = "moactl group add PATH | group rename OLD NEW | group rm PATH";
const TASK_ADD_USAGE: &str = "moactl task add PROJECT TITLE… [--who you|agent|other] [--due DATE] [--session ID] [--status S] [--under ID]";
const TASK_LS_USAGE: &str = "moactl task ls [PROJECT] [--all]";
const TASK_SKIP_USAGE: &str = "moactl task skip ID";
const TASK_SHOW_USAGE: &str = "moactl task show ID";
const TASK_SET_USAGE: &str = "moactl task set ID [--status S] [--title T] [--who W] [--due D] [--priority P] [--session ID] [--note N] [--look D] [--blocks ID,ID]";
/// Every form of `task`, for `moactl task --help`.
const TASK_USAGE: &str = "moactl task add PROJECT TITLE… [--who you|agent|other] [--due DATE] [--session ID] [--status S] [--under ID] | task set ID [--status S] [--title T] [--who W] [--due D] [--priority P] [--session ID] [--note N] [--look D] [--blocks ID,ID] | task ls [PROJECT] [--all] | task skip ID | task show ID";

const PROJECT_USAGE: &str = "moactl project NAME [--add PATH] [--summary TEXT] | project set NAME [--status paused|active|done] [--look DATE] [--hint TEXT] | project rename OLD NEW [--path PATH]";
const PROJECT_SET_USAGE: &str =
    "moactl project set NAME [--status paused|active|done] [--look DATE] [--hint TEXT]";
const PROJECT_RENAME_USAGE: &str = "moactl project rename OLD NEW [--path PATH]";

const PLAN_USAGE: &str =
    "moactl plan draft [--line ID:REASON]… [--spare ID:REASON]… [--offer ID:STEP] | plan show";
const SUGGESTION_USAGE: &str =
    "moactl suggestion yes|later|no [ID] | suggestion answer ID CHOICE | suggestion ls";
const SUGGESTION_ANSWER_USAGE: &str = "moactl suggestion answer ID CHOICE";
const DO_BEFORE_CHOICE: &str = "a --do before the first --choice belongs to no choice";

const SEND_USAGE: &str = "moactl send SESSION TEXT [--task ID]";

const WORKTREE_USAGE: &str = "moactl worktree new PROJECT|FOLDER NAME [--account NAME] [--bg]";

const TERM_USAGE: &str = "moactl term [FOLDER] [--title T] | term ls | term name N NAME… | term note N NOTE… | term close N… | term timeout N DURATION";

fn usage<T>(s: &str) -> Result<T, VerbError> {
    Err(VerbError::Usage(s.to_string()))
}

/// The words of `term FOLDER` with its `--title` and `--pane` taken out, and the title (the
/// parsed one, unless the words name another). `--pane` is ignored, as it always was.
fn term_flags<'a>(args: &'a [String], parsed: &Option<String>) -> (Vec<&'a str>, Option<String>) {
    let mut title = parsed.clone();
    let mut words = Vec::new();
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--title" => title = args.next().map(str::to_string).or(title),
            "--pane" => {
                args.next();
            }
            _ => match arg.strip_prefix("--title=") {
                Some(t) => title = Some(t.to_string()),
                None if arg.starts_with("--pane=") => {}
                None => words.push(arg),
            },
        }
    }
    (words, title)
}

/// `term [FOLDER]`: a shell in `folder`, else where it was typed.
fn term_open(folder: Option<&str>, title: &Option<String>, ctx: &VerbCtx) -> Result<Op, VerbError> {
    Ok(Op::TermOpen {
        path: resolve_path(folder.unwrap_or("."), ctx)?,
        title: title.clone(),
    })
}

/// `~` and `~/x` expand with home; a relative path joins cwd; `.` and `..` are resolved
/// lexically.
fn resolve_path(raw: &str, ctx: &VerbCtx) -> Result<PathBuf, VerbError> {
    let full = if raw == "~" {
        ctx.home.clone()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        ctx.home.join(rest)
    } else if Path::new(raw).is_absolute() {
        PathBuf::from(raw)
    } else {
        match &ctx.cwd {
            Some(cwd) => cwd.join(raw),
            None => return Err(VerbError::NotFull),
        }
    };
    let mut out = PathBuf::new();
    for c in full.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    Ok(out)
}

impl Verb {
    /// The verb as typed.
    pub fn name(&self) -> &'static str {
        match self {
            Verb::Ls { .. } => "ls",
            Verb::Find { .. } => "find",
            Verb::Set { .. } => "set",
            Verb::Bar { .. } => "bar",
            Verb::Archive { .. } => "archive",
            Verb::Group { .. } => "group",
            Verb::Note { .. } => "note",
            Verb::Project { .. } => "project",
            Verb::Task { .. } => "task",
            Verb::Suggest { .. } => "suggest",
            Verb::Suggestion { .. } => "suggestion",
            Verb::Plan { .. } => "plan",
            Verb::Brief => "brief",
            Verb::Attention => "attention",
            Verb::Open { .. } => "open",
            Verb::Resume { .. } => "resume",
            Verb::Focus { .. } => "focus",
            Verb::Close { .. } => "close",
            Verb::Sleep { .. } => "sleep",
            Verb::Term { .. } => "term",
            Verb::Adopt { .. } => "adopt",
            Verb::Restart { .. } => "restart",
            Verb::Goto { .. } => "goto",
            Verb::Layout { .. } => "layout",
            Verb::Peers => "peers",
            Verb::Ask { .. } => "ask",
            Verb::Reply { .. } => "reply",
            Verb::Asks => "asks",
            Verb::Conversations { .. } => "conversations",
            Verb::Send { .. } => "send",
            Verb::Caffeinate { .. } => "caffeinate",
            Verb::Worktree { .. } => "worktree",
            Verb::Setup { .. } => "setup",
            Verb::ImportHerdr => "import-herdr",
        }
    }

    /// The op this verb asks the core to run.
    pub fn to_op(&self, ctx: &VerbCtx) -> Result<Op, VerbError> {
        Ok(match self {
            Verb::Ls { all } => Op::SessionLs { all: *all },
            Verb::Find { q } => Op::SessionFind { q: q.clone() },
            Verb::Set { id, title, group } => Op::SessionSet {
                q: id.clone(),
                title: title.clone(),
                group: group.clone(),
            },
            Verb::Archive { ids } => Op::SessionArchive { qs: ids.clone() },
            Verb::Bar { commands } => Op::BarSet {
                commands: commands.clone(),
                user: false,
            },
            Verb::Group { op, args } => match (op, args.as_slice()) {
                (GroupOp::Add, [p]) => Op::GroupAdd { path: p.clone() },
                (GroupOp::Rename, [old, new]) => Op::GroupRename {
                    old: old.clone(),
                    new: new.clone(),
                },
                (GroupOp::Rm, [p]) => Op::GroupRm { path: p.clone() },
                _ => return usage(GROUP_USAGE),
            },
            Verb::Note {
                text,
                project,
                kind,
            } => Op::NoteAdd {
                text: text.clone(),
                project: project.clone(),
                kind: Some(kind.clone()),
            },
            Verb::Project {
                args,
                add,
                summary,
                status,
                look,
                hint,
                path,
            } => {
                // Each form refuses the flags it doesn't use.
                let setting = status.is_some() || look.is_some() || hint.is_some();
                let adding = add.is_some() || summary.is_some();
                let words: Vec<&str> = args.iter().map(String::as_str).collect();
                match words.as_slice() {
                    // `project set` and `project rename` alone show a project of that name,
                    // as they always did. `--summary` without `--add` is ignored, as before.
                    [name] if !setting && path.is_none() => match add {
                        Some(p) => Op::ProjectAdd {
                            name: (*name).to_string(),
                            path: resolve_path(p, ctx)?,
                            summary: summary.clone(),
                        },
                        None => Op::ProjectShow {
                            name: (*name).to_string(),
                        },
                    },
                    ["set", name] if setting && !adding && path.is_none() => Op::ProjectSet {
                        name: (*name).to_string(),
                        status: status.clone(),
                        look: look.clone(),
                        hint: hint.clone(),
                    },
                    ["set", ..] => return usage(PROJECT_SET_USAGE),
                    ["rename", old, new] if !setting && !adding => Op::ProjectRename {
                        name: (*old).to_string(),
                        new: (*new).to_string(),
                        path: path.as_deref().map(|p| resolve_path(p, ctx)).transpose()?,
                    },
                    ["rename", ..] => return usage(PROJECT_RENAME_USAGE),
                    _ => return usage(PROJECT_USAGE),
                }
            }
            Verb::Task {
                op,
                args,
                today,
                not_today,
                status,
                blocked_on,
                title,
                who,
                due,
                session,
                note,
                all,
                priority,
                under,
                look,
                blocks,
            } => match op {
                // `--under` is only `task add`'s; `--look` and `--blocks` only `task set`'s.
                TaskOp::Ls if under.is_some() || look.is_some() || blocks.is_some() => {
                    return usage(TASK_LS_USAGE);
                }
                TaskOp::Set if under.is_some() => return usage(TASK_SET_USAGE),
                TaskOp::Add if look.is_some() || blocks.is_some() => {
                    return usage(TASK_ADD_USAGE);
                }
                TaskOp::Skip | TaskOp::Show => {
                    // They take an id and nothing else: any flag is a mistake, not a no-op.
                    let only_id = !*today
                        && !*not_today
                        && !*all
                        && [
                            status, blocked_on, title, who, due, session, note, priority, under,
                            look, blocks,
                        ]
                        .iter()
                        .all(|f| f.is_none());
                    let id = match args.as_slice() {
                        [id] if only_id => id.parse::<i64>().ok(),
                        _ => None,
                    };
                    match (op, id) {
                        (TaskOp::Skip, Some(id)) => Op::TaskSkip { id },
                        (TaskOp::Skip, None) => return usage(TASK_SKIP_USAGE),
                        (_, Some(id)) => Op::TaskShow { id },
                        (_, None) => return usage(TASK_SHOW_USAGE),
                    }
                }
                TaskOp::Ls => Op::TaskLs {
                    project: args.first().cloned(),
                    all: *all,
                },
                TaskOp::Add => {
                    if args.len() < 2 {
                        return usage(TASK_ADD_USAGE);
                    }
                    let under = match under {
                        Some(u) => match u.parse::<i64>() {
                            Ok(id) => Some(TaskId(id)),
                            Err(_) => return usage(TASK_ADD_USAGE),
                        },
                        None => None,
                    };
                    Op::TaskAdd(TaskAdd {
                        project: args[0].clone(),
                        title: args[1..].join(" "),
                        today: *today,
                        status: status.clone(),
                        blocked_on: blocked_on.clone(),
                        who: who.clone(),
                        due: due.clone(),
                        session: session.clone(),
                        note: note.clone(),
                        priority: priority.clone(),
                        under,
                    })
                }
                TaskOp::Set => {
                    let Some(id) = args.first().and_then(|a| a.parse::<i64>().ok()) else {
                        return usage(TASK_SET_USAGE);
                    };
                    Op::TaskSet(TaskSet {
                        id,
                        status: status.clone(),
                        title: title.clone(),
                        who: who.clone(),
                        due: due.clone(),
                        priority: priority.clone(),
                        session: session.clone(),
                        note: note.clone(),
                        blocked_on: blocked_on.clone(),
                        today: *today,
                        not_today: *not_today,
                        look: look.clone(),
                        blocks: blocks.clone(),
                    })
                }
            },
            Verb::Brief => Op::Brief(NoParams),
            Verb::Attention => Op::Attention(NoParams),
            Verb::Suggest {
                text,
                actions,
                task,
                choices,
                order,
            } => {
                // With no --choice, every --do is an action of yes, as it always was.
                let (actions, choices) = if choices.is_empty() {
                    (actions.clone(), Vec::new())
                } else {
                    (Vec::new(), paired(choices, actions, order)?)
                };
                Op::Suggest {
                    text: text.clone(),
                    actions,
                    task: *task,
                    choices,
                }
            }
            Verb::Suggestion { op, id, choice } => match (op, choice) {
                (SuggestionOp::Answer, _) => match (id, choice) {
                    (Some(id), Some(choice)) => Op::SuggestionChoose {
                        id: *id,
                        choice: choice.clone(),
                    },
                    _ => return usage(SUGGESTION_ANSWER_USAGE),
                },
                // A choice is only `answer`'s.
                (_, Some(_)) => return usage(SUGGESTION_USAGE),
                (SuggestionOp::Yes, None) => Op::SuggestionAnswer {
                    id: *id,
                    answer: Answer::Yes,
                },
                (SuggestionOp::No, None) => Op::SuggestionAnswer {
                    id: *id,
                    answer: Answer::No,
                },
                (SuggestionOp::Later, None) => Op::SuggestionAnswer {
                    id: *id,
                    answer: Answer::Later,
                },
                (SuggestionOp::Ls, None) => Op::SuggestionLs(NoParams),
            },
            Verb::Plan {
                op,
                lines,
                spares,
                offers,
            } => match op {
                PlanOp::Show if lines.is_empty() && spares.is_empty() && offers.is_empty() => {
                    Op::PlanShow(NoParams)
                }
                PlanOp::Show => return usage(PLAN_USAGE),
                PlanOp::Draft => {
                    let specs = |raw: &[String]| -> Result<Vec<(i64, String)>, VerbError> {
                        raw.iter().map(|r| id_text(r)).collect()
                    };
                    let line = |(task, reason)| PlanLineSpec { task, reason };
                    let mut offers = specs(offers)?;
                    if offers.len() > 1 {
                        return usage("a plan has at most one parked offer");
                    }
                    Op::PlanDraft {
                        lines: specs(lines)?.into_iter().map(line).collect(),
                        spares: specs(spares)?.into_iter().map(line).collect(),
                        offer: offers.pop().map(|(task, step)| OfferSpec { task, step }),
                    }
                }
            },
            Verb::Open {
                path,
                account,
                title,
                group,
                prompt,
                bg,
            } => Op::SessionOpen {
                path: resolve_path(path, ctx)?,
                account: account.clone(),
                title: title.clone(),
                group: group.clone(),
                prompt: prompt.clone(),
                bg: *bg,
            },
            Verb::Focus { q } => Op::SessionFocus { q: q.clone() },
            Verb::Resume { id, bg, account } => Op::SessionResume {
                q: id.clone(),
                bg: *bg,
                account: account.clone(),
            },
            Verb::Close { id } => Op::SessionClose { q: id.clone() },
            Verb::Sleep { ids, dry_run, idle } => {
                let idle_ms = match idle {
                    Some(h) if !h.is_finite() || *h < 0.0 => {
                        return usage("--idle needs a number of hours, 0 or more");
                    }
                    // `as` saturates: an absurd number of hours matches nothing.
                    Some(h) => Some((h * 3_600_000.0).round() as i64),
                    None => None,
                };
                if ids.is_empty() && idle_ms.is_none() {
                    return usage(SLEEP_USAGE);
                }
                Op::SessionSleep {
                    qs: ids.clone(),
                    idle_ms,
                    dry_run: *dry_run,
                }
            }
            // `--pane` is for slice 5's "here"; until then a terminal opens where it was
            // typed.
            Verb::Term { args, title, .. } => match args.split_first() {
                None => term_open(None, title, ctx)?,
                // `--title` names a new terminal; a sub-command has no use for it.
                Some((word, _))
                    if title.is_some()
                        && matches!(
                            word.as_str(),
                            "ls" | "name" | "note" | "close" | "timeout"
                        ) =>
                {
                    return usage(TERM_USAGE);
                }
                Some((word, rest)) => match word.as_str() {
                    "ls" if rest.is_empty() => Op::TermLs(NoParams),
                    "name" | "note" => match rest.split_first() {
                        Some((target, words)) if word == "note" => Op::TermNote {
                            target: target.clone(),
                            note: words.join(" "),
                        },
                        Some((target, words)) if !words.is_empty() => Op::TermName {
                            target: target.clone(),
                            name: words.join(" "),
                        },
                        _ => return usage(TERM_USAGE),
                    },
                    "close" if !rest.is_empty() => Op::TermClose {
                        target: rest.join(" "),
                    },
                    // The last word is how long; the words before it, the terminal.
                    "timeout" => match rest.split_last() {
                        Some((after, target)) if !target.is_empty() => Op::TermTimeout {
                            target: target.join(" "),
                            after_ms: parse_after(after).map_err(VerbError::Usage)?,
                        },
                        _ => return usage(TERM_USAGE),
                    },
                    "ls" | "close" => return usage(TERM_USAGE),
                    // The words after a folder may carry its flags: the trailing arguments
                    // took them in, so a note can hold anything.
                    _ => {
                        let (words, title) = term_flags(args, title);
                        match words[..] {
                            [folder] => term_open(Some(folder), &title, ctx)?,
                            _ => return usage(TERM_USAGE),
                        }
                    }
                },
            },
            Verb::Adopt {
                pane,
                title,
                group,
                id,
            } => {
                if pane.parse::<PaneId>().is_err() {
                    return usage(ADOPT_USAGE);
                }
                Op::SessionAdopt {
                    pane: pane.clone(),
                    title: title.clone(),
                    group: group.clone(),
                    id: id.clone(),
                }
            }
            Verb::Restart { id } => Op::SessionRestart { q: id.clone() },
            // `set` joins the words after the name with spaces, as the spike did.
            Verb::Layout { op, args } => match (op, args.as_slice()) {
                (LayoutOp::List, []) => Op::LayoutList(NoParams),
                (LayoutOp::Show, [name]) => Op::LayoutShow { name: name.clone() },
                (LayoutOp::Set, [name, json @ ..]) if !json.is_empty() => Op::LayoutSet {
                    name: name.clone(),
                    layout: serde_json::from_str(&json.join(" "))
                        .map_err(|e| VerbError::Usage(format!("layout: {e}")))?,
                },
                (LayoutOp::Apply, []) => Op::LayoutApply { name: None },
                (LayoutOp::Apply, [name]) => Op::LayoutApply {
                    name: Some(name.clone()),
                },
                (LayoutOp::List, _) => return usage("usage: moa layout list"),
                (LayoutOp::Show, _) => return usage("usage: moa layout show NAME"),
                (LayoutOp::Set, _) => return usage("usage: moa layout set NAME JSON"),
                (LayoutOp::Apply, _) => return usage("usage: moa layout apply [NAME]"),
            },
            Verb::Goto { panel } => Op::Goto {
                panel: panel.parse::<Leaf>().map_err(|_| {
                    VerbError::Usage(format!(
                        "usage: moa goto PANEL (panels: {})",
                        LEAVES.join(", ")
                    ))
                })?,
            },
            Verb::Peers => Op::Peers(NoParams),
            Verb::Ask { to, text, timeout } => Op::Ask {
                to: to.clone(),
                text: text.clone(),
                timeout_s: *timeout,
            },
            Verb::Reply { id, timeout } => Op::Reply {
                id: *id,
                timeout_s: *timeout,
            },
            Verb::Asks => Op::Asks(NoParams),
            Verb::Conversations { words } => Op::Conversations {
                words: words.clone(),
            },
            Verb::Send {
                session,
                text,
                task,
            } => Op::Send {
                session: session.clone(),
                text: text.clone(),
                task: match task {
                    Some(id) => match id.parse::<i64>() {
                        Ok(id) => Some(id),
                        Err(_) => return usage(SEND_USAGE),
                    },
                    None => None,
                },
            },
            Verb::Caffeinate { to } => match Hand::from_word(to.as_deref()) {
                Ok(_) => Op::Caffeinate { to: to.clone() },
                Err(why) => return usage(why),
            },
            // A first word that starts like a path is a folder; any other, a project's name.
            Verb::Worktree {
                op: WorktreeOp::New,
                args,
                account,
                bg,
            } => match args.as_slice() {
                [target, name] => {
                    let (project, folder) = if target.starts_with(['/', '~', '.']) {
                        (None, Some(resolve_path(target, ctx)?))
                    } else {
                        (Some(target.clone()), None)
                    };
                    Op::WorktreeNew {
                        project,
                        folder,
                        name: name.clone(),
                        bg: *bg,
                        account: account.clone(),
                    }
                }
                _ => return usage(WORKTREE_USAGE),
            },
            // Listed one by one, so a new verb can't become "not yet" by default.
            Verb::Setup { .. } | Verb::ImportHerdr => return Err(VerbError::NotYet(self.name())),
        })
    }
}

/// `ID:TEXT`, split at the first `:`; the id may start with `#`.
fn id_text(raw: &str) -> Result<(i64, String), VerbError> {
    let Some((id, text)) = raw.split_once(':') else {
        return usage(PLAN_USAGE);
    };
    match id.trim().trim_start_matches('#').parse() {
        Ok(id) => Ok((id, text.to_string())),
        Err(_) => usage(PLAN_USAGE),
    }
}

/// `suggest`'s choices, each with the `--do` that follow it. `order` is filled by
/// [`Moactl::from_argv`]; without it, which choice a `--do` is of isn't known, and that is
/// said rather than the actions dropped.
fn paired(
    choices: &[String],
    actions: &[String],
    order: &[Part],
) -> Result<Vec<ChoiceSpec>, VerbError> {
    let is_choice = |p: &&Part| matches!(p, Part::Choice(_));
    if order.iter().filter(is_choice).count() != choices.len()
        || order.len() != choices.len() + actions.len()
    {
        return usage("internal error: --choice parsed without Moactl::from_argv");
    }
    let mut out: Vec<ChoiceSpec> = Vec::new();
    for part in order {
        match part {
            Part::Choice(label) => out.push(ChoiceSpec {
                label: label.clone(),
                actions: Vec::new(),
            }),
            Part::Do(action) => match out.last_mut() {
                Some(choice) => choice.actions.push(action.clone()),
                None => return usage(DO_BEFORE_CHOICE),
            },
        }
    }
    Ok(out)
}

/// Where a verb line comes from, and so which verbs it may run and how it is told no. Every
/// source parses with the same `moactl` grammar.
struct Source {
    /// The verbs it may run.
    verbs: &'static [&'static str],
    /// What any other verb is told, given that verb.
    other_verb: fn(&str) -> String,
    /// What `--help` is told: help is a page, not a reason.
    no_help: &'static str,
    /// What a relative path is told when there is no folder to join it to.
    not_full: &'static str,
}

/// A suggestion's action.
const SUGGESTION: Source = Source {
    verbs: ACTION_VERBS,
    other_verb: |_| {
        // Of `term`, a suggestion runs only `term close`.
        let mut verbs: Vec<&str> = ACTION_VERBS
            .iter()
            .map(|v| if *v == "term" { "term close" } else { v })
            .collect();
        verbs.sort_unstable();
        format!("a suggestion can run moactl {}", verbs.join(", "))
    },
    no_help: "a suggestion action can't ask for help",
    not_full: "use a full path in a suggestion",
};

/// A console `/command` that runs a verb.
const CONSOLE: Source = Source {
    verbs: console::VERBS,
    other_verb: console::unknown,
    no_help: "a console command can't ask for help; /help lists them",
    not_full: "use a full path",
};

/// Parses one verb and its words with the `moactl` grammar, as `from` may: the op, or why
/// not in one line (clap's first line, for a line clap refuses).
fn parse_verb(a: &SuggestionAction, ctx: &VerbCtx, from: &Source) -> Result<Op, String> {
    if !from.verbs.contains(&a.verb.as_str()) {
        return Err((from.other_verb)(&a.verb));
    }
    let argv = ["moactl", a.verb.as_str()]
        .into_iter()
        .chain(a.args.iter().map(String::as_str));
    let parsed = Moactl::from_argv(argv).map_err(|e| {
        // `--help` is an `Err` whose text is the help page; its first line isn't a reason.
        if matches!(
            e.kind(),
            clap::error::ErrorKind::DisplayHelp
                | clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
                | clap::error::ErrorKind::DisplayVersion
        ) {
            return from.no_help.to_string();
        }
        let text = e.render().to_string();
        let mut lines = text.lines();
        let first = lines.next().unwrap_or("");
        let first = first.strip_prefix("error: ").unwrap_or(first);
        // A first line that ends in a colon names nothing: what it is about follows, one
        // per line, until a blank one (the missing `<ID>`).
        if first.ends_with(':') {
            let what: Vec<&str> = lines.map(str::trim).take_while(|l| !l.is_empty()).collect();
            if !what.is_empty() {
                return format!("{first} {}", what.join(" "));
            }
        }
        first.to_string()
    })?;
    parsed.verb.to_op(ctx).map_err(|e| match e {
        VerbError::NotFull => from.not_full.to_string(),
        e => e.to_string(),
    })
}

/// Parse a suggestion's action with the `moactl` grammar. No cwd: paths must be full.
/// `term` runs only as `term close`: a yes never opens a terminal or changes one.
pub fn parse_action(a: &SuggestionAction, home: &Path) -> Result<Op, String> {
    let ctx = VerbCtx {
        cwd: None,
        home: home.to_path_buf(),
    };
    let op = parse_verb(a, &ctx, &SUGGESTION)?;
    if a.verb == "term" && !matches!(op, Op::TermClose { .. }) {
        return Err(TERM_ONLY_CLOSE.into());
    }
    Ok(op)
}

/// What a suggestion's `term` action that isn't `term close` is told.
const TERM_ONLY_CLOSE: &str = "a suggestion can run term only as term close";

/// Parse a console command's verb with the `moactl` grammar; a relative path is relative to
/// `cwd`, and refused without one.
pub fn parse_command(a: &SuggestionAction, cwd: Option<&Path>, home: &Path) -> Result<Op, String> {
    let ctx = VerbCtx {
        cwd: cwd.map(Path::to_path_buf),
        home: home.to_path_buf(),
    };
    parse_verb(a, &ctx, &CONSOLE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `parse_verb`, the way every verb line is parsed, pairs a `--do` with its `--choice`:
    /// no source runs `suggest` today, so a source that may run it stands in.
    #[test]
    fn parse_verb_pairs_choices() {
        const ANY: Source = Source {
            verbs: &["suggest"],
            other_verb: |v| v.to_string(),
            no_help: "no help",
            not_full: "not full",
        };
        let a = SuggestionAction {
            verb: "suggest".into(),
            args: ["x", "--choice", "a", "--do", "note y", "--choice", "b"]
                .map(String::from)
                .to_vec(),
        };
        let ctx = VerbCtx {
            cwd: None,
            home: PathBuf::from("/h"),
        };
        assert_eq!(
            parse_verb(&a, &ctx, &ANY),
            Ok(Op::Suggest {
                text: "x".into(),
                actions: vec![],
                task: None,
                choices: vec![
                    ChoiceSpec {
                        label: "a".into(),
                        actions: vec!["note y".into()],
                    },
                    ChoiceSpec {
                        label: "b".into(),
                        actions: vec![],
                    },
                ],
            })
        );
    }
}
