//! Answers tmux cut short (its `FORMAT_TIME_LIMIT`), against a fake tmux that plays back the
//! answers a test gives it: the client asks again, and never hands on a line cut short.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use moa_tmux::Cmd;
use moa_tmux::client::{CmdError, ConnectError, ConnectOptions, ControlClient};
use moa_tmux::whole::{AGAIN, END, START, marked};

/// A control client that answers its n-th command with the file `n` in `$PLAN` (nothing
/// when there is none), and notes each command it reads in `$PLAN/asked`. Shell built-ins
/// only: a nix build sandbox has `/bin/sh` and nothing else, so its `PATH` here holds no tools.
const FAKE: &str = r#"#!/bin/sh
n=0
while IFS= read -r line; do
  n=$((n+1))
  printf '%s\n' "$line" >> "$PLAN/asked"
  printf '%%begin 1 %d 1\n' "$n"
  if [ -f "$PLAN/$n" ]; then
    while IFS= read -r a; do printf '%s\n' "$a"; done < "$PLAN/$n"
  fi
  printf '%%end 1 %d 1\n' "$n"
done
"#;

struct Fake {
    dir: tempfile::TempDir,
}

impl Fake {
    /// A fake whose n-th answer is `answers[n - 1]`, its lines as tmux prints them.
    fn new(answers: &[&[String]]) -> Fake {
        let dir = tempfile::Builder::new()
            .prefix("moa-cut")
            .tempdir_in("/tmp")
            .unwrap();
        let exe = dir.path().join("tmux");
        std::fs::write(&exe, FAKE).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        for (i, lines) in answers.iter().enumerate() {
            let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
            std::fs::write(dir.path().join((i + 1).to_string()), text).unwrap();
        }
        Fake { dir }
    }

    fn opts(&self) -> ConnectOptions {
        ConnectOptions {
            tmux: self.exe(),
            socket: vec!["-L".into(), "fake".into()],
            env: vec![
                ("PLAN".into(), self.dir.path().into()),
                ("PATH".into(), self.dir.path().into()),
            ],
            wait: Duration::from_secs(5),
        }
    }

    fn exe(&self) -> PathBuf {
        self.dir.path().join("tmux")
    }

    /// The command lines it was sent.
    fn asked(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.path("asked")).unwrap_or_default();
        text.lines().map(str::to_string).collect()
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
}

fn whole(s: &str) -> String {
    marked(s)
}

fn cut(s: &str) -> String {
    format!("{START}{s}")
}

fn info() -> String {
    whole("V 3.8 123 1700000000 client-7")
}

/// What the client sends for `display-message -p FORMAT`, `FORMAT` marked.
fn asked_display(format: &str) -> String {
    Cmd::new("display-message")
        .args(["-p", &marked(format)])
        .line()
}

fn exists(p: &Path) -> bool {
    p.exists()
}

/// The first answer, cut short, is asked for again: the link comes up, not "a protocol
/// error" for good.
#[tokio::test(flavor = "multi_thread")]
async fn a_first_answer_cut_short_is_asked_again() {
    let fake = Fake::new(&[&[cut("V 3.8 123 ")], &[info()]]);
    let (client, _events, info) = ControlClient::connect(&fake.opts())
        .await
        .unwrap_or_else(|e| panic!("connect failed: {e}"));
    assert_eq!(info.version, "3.8");
    assert_eq!(info.generation.pid, 123);
    assert_eq!(info.client.0, "client-7");
    let first = asked_display(moa_tmux::client::INFO_FORMAT);
    assert_eq!(fake.asked(), [first.clone(), first]);
    client.close().await;
}

/// A first answer that stays cut short is given up on, as a cut, which the link backs off
/// from and tries again.
#[tokio::test(flavor = "multi_thread")]
async fn a_first_answer_always_cut_short_is_a_cut() {
    let cuts: Vec<Vec<String>> = (0..=AGAIN.len()).map(|_| vec![cut("V 3.8")]).collect();
    let answers: Vec<&[String]> = cuts.iter().map(Vec::as_slice).collect();
    let fake = Fake::new(&answers);
    let r = ControlClient::connect(&fake.opts()).await;
    assert!(matches!(r, Err(ConnectError::Cut)), "{:?}", r.err());
    assert_eq!(fake.asked().len(), AGAIN.len() + 1);
}

/// A listing with a line cut short is read again, whole: no pane goes missing, and the
/// marks never reach the caller.
#[tokio::test(flavor = "multi_thread")]
async fn a_listing_cut_short_is_read_again() {
    let format = "P #{pane_id} #{window_id}";
    let fake = Fake::new(&[
        &[info()],
        &[whole("P %1 @1"), cut("P %2\t"), whole("P %3 @1")],
        &[whole("P %1 @1"), whole("P %2 @1"), whole("P %3 @1")],
    ]);
    let (client, _events, _) = ControlClient::connect(&fake.opts()).await.unwrap();
    let list = Cmd::new("list-panes").args(["-a", "-F", format]);
    let got = client.run(&list).await;
    assert_eq!(
        got,
        Ok(vec!["P %1 @1".into(), "P %2 @1".into(), "P %3 @1".into()])
    );
    let asked = fake.asked();
    let marked_list = list.with_arg(2, marked(format)).line();
    assert_eq!(asked[1..], [marked_list.clone(), marked_list]);
    client.close().await;
}

/// A batch with one answer cut short is asked again whole, so its listings still agree
/// with each other, and arrives once.
#[tokio::test(flavor = "multi_thread")]
async fn a_batch_with_one_answer_cut_short_is_asked_again_whole() {
    let fake = Fake::new(&[
        &[info()],
        &[whole("S $1 moa")],
        &[cut("P %1 ")],
        &[whole("S $1 moa")],
        &[whole("P %1 @1")],
    ]);
    let (client, mut events, _) = ControlClient::connect(&fake.opts()).await.unwrap();
    client.send(
        vec![
            Cmd::new("list-sessions").args(["-F", "S #{session_id} #{session_name}"]),
            Cmd::new("list-panes").args(["-a", "-F", "P #{pane_id} #{window_id}"]),
        ],
        Some(4),
    );
    let ev = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .expect("no answer within 5 s")
        .expect("the events ended");
    assert_eq!(
        ev,
        moa_tmux::client::Event::Replies {
            tag: 4,
            results: vec![Ok(vec!["S $1 moa".into()]), Ok(vec!["P %1 @1".into()])],
        }
    );
    assert_eq!(fake.asked().len(), 5);
    client.close().await;
}

/// A listing tmux keeps cutting short is given up on loudly, as a cut: never a short list.
#[tokio::test(flavor = "multi_thread")]
async fn a_listing_always_cut_short_is_an_error() {
    let mut answers = vec![vec![info()]];
    answers.extend((0..=AGAIN.len()).map(|_| vec![whole("P %1"), cut("P %2")]));
    let answers: Vec<&[String]> = answers.iter().map(Vec::as_slice).collect();
    let fake = Fake::new(&answers);
    let (client, _events, _) = ControlClient::connect(&fake.opts()).await.unwrap();
    let got = client
        .run(&Cmd::new("list-panes").args(["-a", "-F", "P #{pane_id}"]))
        .await;
    assert_eq!(got, Err(CmdError::Cut));
    assert_eq!(fake.asked().len(), 1 + AGAIN.len() + 1);
    client.close().await;
}

/// A new window's answer cut short can't be asked for again (that would open another): it
/// is an error at once, which the log hears, not a pane id that isn't one.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_windows_answer_cut_short_is_an_error_at_once() {
    let fake = Fake::new(&[&[info()], &[cut("")]]);
    let (client, _events, _) = ControlClient::connect(&fake.opts()).await.unwrap();
    let new_window = Cmd::new("new-window").args(["-d", "-P", "-F", "#{pane_id}", "-t", "=_moa:"]);
    assert_eq!(client.run(&new_window).await, Err(CmdError::Cut));
    assert_eq!(fake.asked().len(), 2);
    assert!(!exists(&fake.path("3")));
    client.close().await;
}

/// A value holding a newline prints over two lines: one record, not a cut.
#[tokio::test(flavor = "multi_thread")]
async fn a_value_with_a_newline_is_one_line_and_no_cut() {
    let fake = Fake::new(&[
        &[info()],
        &[format!("{START}T\t%1\t/tmp/a"), format!("b{END}")],
    ]);
    let (client, _events, _) = ControlClient::connect(&fake.opts()).await.unwrap();
    let got = client
        .run(&Cmd::new("list-panes").args(["-a", "-F", "T\t#{pane_id}\t#{pane_current_path}"]))
        .await;
    assert_eq!(got, Ok(vec!["T\t%1\t/tmp/a\nb".into()]));
    assert_eq!(fake.asked().len(), 2);
    client.close().await;
}

/// A ping's fixed text expands nothing, so it goes as it is and comes back as it is.
#[tokio::test(flavor = "multi_thread")]
async fn a_fixed_text_is_not_marked() {
    let fake = Fake::new(&[&[info()], &["moa:ping".to_string()]]);
    let (client, _events, _) = ControlClient::connect(&fake.opts()).await.unwrap();
    let ping = Cmd::new("display-message").args(["-p", "moa:ping"]);
    assert_eq!(client.run(&ping).await, Ok(vec!["moa:ping".into()]));
    assert_eq!(fake.asked()[1], ping.line());
    client.close().await;
}
