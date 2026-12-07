//! The index's bottom layer: a transcript's folder and title from bounded reads of its start
//! and end, and a scanner that lists every store's transcripts and rereads only changed files.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use moa_agents::claude::index::{HEAD_BYTES, Scanner, TAIL_BYTES, TITLE_CHARS, read_head};
use moa_core::UtcMs;
use moa_testkit::{ai_title, custom_title, user_line, write_transcript};
use serde_json::{Value, json};

fn title_of(lines: &[Value]) -> String {
    let t = tempfile::tempdir().unwrap();
    let file = write_transcript(t.path(), "-w", "c1", lines);
    read_head(&file).expect("a head").title
}

/// User lines of about 1 KiB each, with no `cwd`, adding up to at least `bytes`.
fn filler(bytes: usize) -> Vec<Value> {
    let line = json!({
        "type": "user",
        "isMeta": false,
        "message": {"role": "user", "content": "f".repeat(1024)},
    });
    vec![line; bytes / 1024 + 1]
}

fn mtime_ms(path: &Path) -> UtcMs {
    let at = fs::metadata(path).unwrap().modified().unwrap();
    UtcMs(at.duration_since(UNIX_EPOCH).unwrap().as_millis() as i64)
}

#[test]
fn the_title_prefers_the_custom_title() {
    let title = title_of(&[
        user_line("/w", "fix it"),
        ai_title("Fix login"),
        custom_title("Scraper login"),
    ]);
    assert_eq!(title, "Scraper login");
}

#[test]
fn without_a_custom_title_the_last_ai_title_wins() {
    let title = title_of(&[user_line("/w", "fix it"), ai_title("A"), ai_title("B")]);
    assert_eq!(title, "B");
}

#[test]
fn without_titles_the_first_real_prompt_is_the_title() {
    let mut meta = user_line("/w", "Caveat: the messages below were generated");
    meta["isMeta"] = json!(true);
    let title = title_of(&[
        user_line("/w", "<command-name>/clear</command-name>"),
        meta.clone(),
        user_line("/w", "make the scraper\nlog in"),
        user_line("/w", "and then more"),
    ]);
    assert_eq!(title, "make the scraper log in");

    let mut blocks = user_line("/w", "");
    blocks["message"]["content"] = json!([{"type": "text", "text": "  fix\tthe   login  "}]);
    let title = title_of(&[meta, blocks]);
    assert_eq!(title, "fix the login");
}

#[test]
fn a_long_title_is_cut_to_80_chars() {
    let title = title_of(&[user_line("/w", &"é".repeat(200))]);
    assert_eq!(TITLE_CHARS, 80);
    assert!(title.chars().count() <= TITLE_CHARS, "{title:?}");
    assert!(title.ends_with('…'), "{title:?}");
    assert!(title.starts_with("éé"), "{title:?}");
}

#[test]
fn a_title_loses_control_chars() {
    let title = title_of(&[
        user_line("/w", "hi"),
        custom_title("red\u{1b}[31m\r\nline\u{7}"),
    ]);
    assert_eq!(title, "red[31m line");
}

#[test]
fn the_folder_comes_from_cwd_not_the_slot() {
    let t = tempfile::tempdir().unwrap();
    let file = write_transcript(t.path(), "-a-b", "c1", &[user_line("/a/b-c", "hi")]);
    assert_eq!(read_head(&file).unwrap().folder, PathBuf::from("/a/b-c"));
}

#[test]
fn a_half_written_last_line_is_skipped() {
    let t = tempfile::tempdir().unwrap();
    let file = write_transcript(
        t.path(),
        "-w",
        "c1",
        &[user_line("/w", "fix it"), custom_title("Good one")],
    );
    OpenOptions::new()
        .append(true)
        .open(&file)
        .unwrap()
        .write_all(br#"{"type":"custom-ti"#)
        .unwrap();
    let head = read_head(&file).unwrap();
    assert_eq!(head.title, "Good one");
    assert_eq!(head.folder, PathBuf::from("/w"));
}

#[test]
fn a_malformed_line_is_skipped() {
    let t = tempfile::tempdir().unwrap();
    let file = write_transcript(t.path(), "-w", "c1", &[user_line("/w", "fix it")]);
    let mut f = OpenOptions::new().append(true).open(&file).unwrap();
    f.write_all(b"not json\n\xff\xfe\n{\"type\":\"custom-title\",\"customTitle\":7}\n")
        .unwrap();
    f.write_all(format!("{}\n", ai_title("Still here")).as_bytes())
        .unwrap();
    assert_eq!(read_head(&file).unwrap().title, "Still here");
}

#[test]
fn a_title_only_in_the_middle_is_not_read() {
    let t = tempfile::tempdir().unwrap();
    let mut lines = vec![user_line("/w", "first prompt")];
    lines.extend(filler(300 * 1024));
    lines.push(custom_title("Middle"));
    lines.extend(filler(300 * 1024));
    let file = write_transcript(t.path(), "-w", "c1", &lines);
    let len = fs::metadata(&file).unwrap().len();
    assert!(len > HEAD_BYTES + TAIL_BYTES + 300 * 1024, "{len}");
    let head = read_head(&file).unwrap();
    assert_eq!(head.title, "first prompt");
    assert_eq!(head.folder, PathBuf::from("/w"));
}

#[test]
fn a_title_in_the_tail_beats_the_head() {
    let t = tempfile::tempdir().unwrap();
    let mut lines = vec![user_line("/w", "first prompt"), custom_title("Early")];
    lines.extend(filler(400 * 1024));
    lines.push(custom_title("Late"));
    let file = write_transcript(t.path(), "-w", "c1", &lines);
    assert_eq!(read_head(&file).unwrap().title, "Late");
}

#[test]
fn a_huge_first_line_falls_back_to_the_tail_cwd() {
    let t = tempfile::tempdir().unwrap();
    let mut lines = vec![user_line("/a/first", &"p".repeat(100 * 1024))];
    lines.extend(filler(300 * 1024));
    lines.push(user_line("/a/old", "later"));
    lines.push(user_line("/a/b", "latest"));
    let file = write_transcript(t.path(), "-w", "c1", &lines);
    assert_eq!(read_head(&file).unwrap().folder, PathBuf::from("/a/b"));
}

#[test]
fn a_sidechain_transcript_is_not_a_conversation() {
    let t = tempfile::tempdir().unwrap();
    let side = |cwd: &str, text: &str, on: bool| {
        let mut line = user_line(cwd, text);
        line["isSidechain"] = json!(on);
        line
    };
    let file = write_transcript(
        t.path(),
        "-w",
        "c1",
        &[ai_title("Sub"), side("/w", "do the subtask", true)],
    );
    assert!(read_head(&file).is_none());

    // Only the first line that says decides.
    let file = write_transcript(
        t.path(),
        "-w",
        "c2",
        &[side("/w", "main", false), side("/w", "later", true)],
    );
    assert_eq!(read_head(&file).unwrap().title, "main");

    // An old-style subagent file is skipped by name, whatever its lines say.
    let store = t.path().join("s");
    write_transcript(&store, "-w", "agent-a1b2", &[user_line("/w", "sub")]);
    write_transcript(&store, "-w", "c3", &[user_line("/w", "main")]);
    let found = Scanner::default().scan(&[store]);
    let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, ["c3"]);
}

#[test]
fn a_relative_cwd_is_ignored() {
    let t = tempfile::tempdir().unwrap();
    let file = write_transcript(
        t.path(),
        "-w",
        "c1",
        &[user_line("w/rel", "hi"), user_line("/abs/w", "again")],
    );
    assert_eq!(read_head(&file).unwrap().folder, PathBuf::from("/abs/w"));

    let file = write_transcript(t.path(), "-w", "c2", &[user_line("rel", "hi")]);
    assert!(read_head(&file).is_none());
}

#[test]
fn no_cwd_means_no_head() {
    let t = tempfile::tempdir().unwrap();
    let mut no_cwd = user_line("/w", "hi");
    no_cwd.as_object_mut().unwrap().remove("cwd");
    let file = write_transcript(t.path(), "-w", "c1", &[no_cwd, custom_title("Named")]);
    assert!(read_head(&file).is_none());
    assert!(read_head(&t.path().join("missing.jsonl")).is_none());
    assert!(read_head(t.path()).is_none());
}

#[test]
fn scan_lists_every_store_and_rereads_only_changed_files() {
    let t = tempfile::tempdir().unwrap();
    let (a, b) = (t.path().join("a"), t.path().join("b"));
    let fa = write_transcript(&a, "-x", "conv-a", &[user_line("/x", "one")]);
    let fb = write_transcript(&b, "-y", "conv-b", &[user_line("/y", "two")]);

    let mut scanner = Scanner::default();
    let mut found = scanner.scan(&[a.clone(), b.clone()]);
    found.sort_by(|p, q| p.id.cmp(&q.id));
    assert_eq!(found.len(), 2);
    assert_eq!(
        (&found[0].store, found[0].id.as_str(), &found[0].transcript),
        (&a, "conv-a", &fa)
    );
    assert_eq!(found[0].folder, PathBuf::from("/x"));
    assert_eq!(found[0].title, "one");
    assert_eq!(found[0].last_used, mtime_ms(&fa));
    assert_eq!(
        (&found[1].store, found[1].id.as_str(), &found[1].transcript),
        (&b, "conv-b", &fb)
    );
    assert_eq!(found[1].last_used, mtime_ms(&fb));
    assert_eq!(scanner.reads(), 2);

    // Same size, same mtime: the old head stands, and the file isn't read.
    let mtime = fs::metadata(&fa).unwrap().modified().unwrap();
    let same_size = format!("{}\n", user_line("/x", "eno"));
    assert_eq!(same_size.len() as u64, fs::metadata(&fa).unwrap().len());
    fs::write(&fa, same_size).unwrap();
    File::options()
        .write(true)
        .open(&fa)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    let found = scanner.scan(&[a.clone(), b.clone()]);
    assert_eq!(scanner.reads(), 2);
    let conv_a = found.iter().find(|f| f.id == "conv-a").unwrap();
    assert_eq!(conv_a.title, "one");

    // A new size: reread.
    write_transcript(&a, "-x", "conv-a", &[user_line("/x", "one, longer")]);
    let found = scanner.scan(&[a.clone(), b.clone()]);
    assert_eq!(scanner.reads(), 3);
    let conv_a = found.iter().find(|f| f.id == "conv-a").unwrap();
    assert_eq!(conv_a.title, "one, longer");

    // Gone from disk: gone from the scan.
    fs::remove_file(&fb).unwrap();
    let found = scanner.scan(&[a, b]);
    assert_eq!(found.len(), 1);
    assert_eq!(scanner.reads(), 3);
}

#[test]
fn non_jsonl_and_unsafe_ids_are_ignored() {
    let t = tempfile::tempdir().unwrap();
    let store = t.path().join("s");
    let good = write_transcript(&store, "-x", "good-1", &[user_line("/x", "hi")]);
    let dir = good.parent().unwrap();
    let body = fs::read(&good).unwrap();
    for name in [
        "notes.txt",
        "-flag.jsonl",
        "a.b.jsonl",
        "sp ace.jsonl",
        ".jsonl",
    ] {
        fs::write(dir.join(name), &body).unwrap();
    }
    fs::create_dir_all(dir.join("dir-1.jsonl")).unwrap();
    fs::write(store.join("projects/stray.jsonl"), &body).unwrap();

    let found = Scanner::default().scan(&[store, t.path().join("no-such-store")]);
    let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, ["good-1"]);
}
