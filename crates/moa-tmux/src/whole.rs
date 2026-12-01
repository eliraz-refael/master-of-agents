//! Replies read whole. tmux gives up expanding a format that takes over 100 ms of wall time
//! (its `FORMAT_TIME_LIMIT`, from 3.7), which a loaded machine can spend, and prints the line
//! as far as it got, with no error. So every format moa parses is [`marked`]: it starts with
//! [`START`] and ends with [`END`], and a line without its end was cut short. A value can
//! hold a newline (a folder, a label), so a record runs from a line that starts with
//! `START` to the line that ends with `END`; one that never ends, or a line outside every
//! record, means tmux cut one short, and the command is asked again ([`AGAIN`]).

use std::time::Duration;

/// What every format moa parses starts with. tmux copies it before it expands anything.
pub const START: &str = "[moa[";
/// What every format moa parses ends with. tmux copies it only once it has expanded the
/// whole format. Printable ASCII, so a client without `-u` prints it as it is.
pub const END: &str = "]moa]";

/// How long to wait before each new ask of a command whose answer was cut short. Then the
/// asker gives up and says so in the log.
pub const AGAIN: [Duration; 3] = [
    Duration::from_millis(10),
    Duration::from_millis(50),
    Duration::from_millis(250),
];

/// tmux cut an answer short (its `FORMAT_TIME_LIMIT`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, thiserror::Error)]
#[error("tmux cut its answer short")]
pub struct Cut;

/// `format` between the marks. Its last `#{…}` should be a plain variable: tmux checks its
/// time only as it starts each `#{…}`, so a nested one last could run out of time inside
/// and still print the end.
pub fn marked(format: &str) -> String {
    format!("{START}{format}{END}")
}

/// The records of a reply to a [`marked`] format, without their marks: one per line tmux
/// printed, joined again where a value held a newline. `Err` when tmux cut one short.
pub fn records<S: AsRef<str>>(lines: &[S]) -> Result<Vec<String>, Cut> {
    let mut whole = Vec::with_capacity(lines.len());
    let mut open: Option<String> = None;
    for line in lines.iter().map(AsRef::as_ref) {
        match (line.strip_prefix(START), open.as_mut()) {
            // A record starts while the one before it never ended.
            (Some(_), Some(_)) | (None, None) => return Err(Cut),
            (Some(rest), None) => open = Some(rest.to_string()),
            (None, Some(record)) => {
                record.push('\n');
                record.push_str(line);
            }
        }
        if let Some(record) = open.take_if(|r| r.ends_with(END)) {
            whole.push(record[..record.len() - END.len()].to_string());
        }
    }
    match open {
        Some(_) => Err(Cut),
        None => Ok(whole),
    }
}

/// The records of `args…` followed by `format`, [`marked`], run through `run` (a one-shot
/// tmux, which gives its stdout): asked again after each of the [`AGAIN`] waits while tmux
/// cuts a line short. The inner `Err` once it has cut every answer; `run`'s error as soon as
/// it fails. For a command that changes nothing: it may run more than once.
pub fn read<E>(
    mut run: impl FnMut(&[&str]) -> Result<String, E>,
    args: &[&str],
    format: &str,
) -> Result<Result<Vec<String>, Cut>, E> {
    let format = marked(format);
    let mut all = args.to_vec();
    all.push(&format);
    let mut waits = AGAIN.iter();
    loop {
        let out = run(&all)?;
        let lines: Vec<&str> = out.lines().collect();
        match (records(&lines), waits.next()) {
            (Ok(r), _) => return Ok(Ok(r)),
            (Err(Cut), Some(wait)) => std::thread::sleep(*wait),
            (Err(Cut), None) => {
                tracing::warn!(
                    "tmux cut its answer to {} short {} times; moa gave up asking",
                    args.first().unwrap_or(&"a command"),
                    AGAIN.len() + 1
                );
                return Ok(Err(Cut));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(s: &str) -> String {
        marked(s)
    }

    #[test]
    fn whole_records_lose_their_marks() {
        assert_eq!(
            records(&[m("a b"), m(""), m("c")]),
            Ok(vec!["a b".into(), String::new(), "c".into()])
        );
        assert_eq!(records::<String>(&[]), Ok(vec![]));
    }

    /// tmux stops at the `#{…}` it had reached: the end is missing, wherever the cut was.
    #[test]
    fn a_line_cut_short_is_cut() {
        for cut in [
            vec![format!("{START}P %2\t")],
            vec![format!("{START}P %2\t"), m("P %3")],
            vec![m("P %1"), format!("{START}P %2")],
            vec![String::new()],
            vec![m("P %1"), String::new()],
            vec![START.to_string()],
        ] {
            assert_eq!(records(&cut), Err(Cut), "{cut:?}");
        }
    }

    /// A value with a newline prints over two lines: one record again, not a cut.
    #[test]
    fn a_value_with_a_newline_is_one_record() {
        let lines = [format!("{START}T\t/tmp/a"), format!("b{END}"), m("T\t/c")];
        assert_eq!(
            records(&lines),
            Ok(vec!["T\t/tmp/a\nb".into(), "T\t/c".into()])
        );
    }

    #[test]
    fn read_asks_again_while_cut_then_gives_up() {
        let mut answers = vec![
            Ok::<_, ()>(format!("{START}x")),
            Ok(format!("{}\n", m("x y"))),
        ]
        .into_iter();
        let mut asked = Vec::new();
        let got = read(
            |all| {
                asked.push(all.iter().map(|a| a.to_string()).collect::<Vec<_>>());
                answers.next().unwrap()
            },
            &["list-clients", "-F"],
            "#{a} #{b}",
        );
        assert_eq!(got, Ok(Ok(vec!["x y".to_string()])));
        assert_eq!(asked.len(), 2);
        assert_eq!(asked[0], ["list-clients", "-F", &m("#{a} #{b}")]);

        let mut n = 0;
        let got = read(
            |_| {
                n += 1;
                Ok::<_, ()>(START.to_string())
            },
            &["list-clients", "-F"],
            "#{a}",
        );
        assert_eq!(got, Ok(Err(Cut)));
        assert_eq!(n, AGAIN.len() + 1);
        assert_eq!(
            read(|_| Err::<String, _>("no server"), &["x"], "#{a}"),
            Err("no server")
        );
    }
}
