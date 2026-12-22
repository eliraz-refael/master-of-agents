//! Whether Codex has a conversation's rollout file in a store: a look at file names, never
//! at a file's content.

use std::path::Path;

use moa_core::model::safe_id;

/// The folders of a store that hold rollouts: the live ones and the archived ones.
const ROOTS: [&str; 2] = ["sessions", "archived_sessions"];

/// How many folders deep under a root a rollout is looked for.
const DEPTH: usize = 5;

/// Whether a file named `rollout-*-<id>.jsonl` or `rollout-*-<id>_*.jsonl` is anywhere under
/// `<store>/sessions` or `<store>/archived_sessions`, at most five folders deep. Only
/// directory listings are read: no file is opened. `false` for an id that isn't
/// [`safe_id`], a store that is missing, or a listing that fails.
pub fn has_rollout(store: &Path, conversation_id: &str) -> bool {
    safe_id(conversation_id)
        && ROOTS
            .iter()
            .any(|root| found_in(&store.join(root), conversation_id, 0))
}

fn found_in(dir: &Path, id: &str, depth: usize) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if depth < DEPTH && found_in(&entry.path(), id, depth + 1) {
                return true;
            }
        } else if named_for(&entry.file_name().to_string_lossy(), id) {
            return true;
        }
    }
    false
}

/// Whether file name `name` is the rollout of conversation `id`.
fn named_for(name: &str, id: &str) -> bool {
    let Some(rest) = name
        .strip_prefix("rollout-")
        .and_then(|n| n.strip_suffix(".jsonl"))
    else {
        return false;
    };
    rest.ends_with(&format!("-{id}")) || rest.contains(&format!("-{id}_"))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    const ID: &str = "01b00000-0000-7000-8000-000000000001";

    fn touch(store: &Path, dir: &str, name: &str) -> std::path::PathBuf {
        let d = store.join(dir);
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join(name);
        std::fs::write(&f, "").unwrap();
        f
    }

    #[test]
    fn a_name_under_sessions_is_found() {
        let t = tempfile::tempdir().unwrap();
        touch(
            t.path(),
            "sessions/2026/12/21",
            &format!("rollout-2026-12-21T10-00-00-{ID}.jsonl"),
        );
        assert!(has_rollout(t.path(), ID));
    }

    #[test]
    fn a_name_under_archived_sessions_is_found() {
        let t = tempfile::tempdir().unwrap();
        touch(
            t.path(),
            "archived_sessions",
            &format!("rollout-2026-12-21T10-00-00-{ID}.jsonl"),
        );
        assert!(has_rollout(t.path(), ID));
    }

    #[test]
    fn a_suffixed_name_is_found() {
        let t = tempfile::tempdir().unwrap();
        touch(
            t.path(),
            "sessions/2026/12/21",
            &format!("rollout-2026-12-21T10-00-00-{ID}_2.jsonl"),
        );
        assert!(has_rollout(t.path(), ID));
    }

    #[test]
    fn an_id_that_starts_another_is_not_a_match() {
        let t = tempfile::tempdir().unwrap();
        touch(
            t.path(),
            "sessions",
            &format!("rollout-2026-12-21T10-00-00-{ID}9.jsonl"),
        );
        assert!(!has_rollout(t.path(), ID));
        // Nor a name of another kind.
        touch(t.path(), "sessions", &format!("notes-x-{ID}.jsonl"));
        touch(t.path(), "sessions", &format!("rollout-x-{ID}.txt"));
        assert!(!has_rollout(t.path(), ID));
    }

    #[test]
    fn five_folders_deep_is_found_and_six_is_not() {
        let five = tempfile::tempdir().unwrap();
        touch(
            five.path(),
            "sessions/a/b/c/d/e",
            &format!("rollout-x-{ID}.jsonl"),
        );
        assert!(has_rollout(five.path(), ID));
        let six = tempfile::tempdir().unwrap();
        touch(
            six.path(),
            "sessions/a/b/c/d/e/f",
            &format!("rollout-x-{ID}.jsonl"),
        );
        assert!(!has_rollout(six.path(), ID));
    }

    #[test]
    fn a_missing_store_or_an_unsafe_id_is_false() {
        let t = tempfile::tempdir().unwrap();
        assert!(!has_rollout(&t.path().join("nowhere"), ID));
        touch(t.path(), "sessions", "rollout-x-..%2f.jsonl");
        assert!(!has_rollout(t.path(), "..%2f"));
        assert!(!has_rollout(t.path(), ""));
    }

    #[test]
    fn no_file_is_read() {
        let t = tempfile::tempdir().unwrap();
        let f = touch(t.path(), "sessions", &format!("rollout-x-{ID}.jsonl"));
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o000)).unwrap();
        assert!(has_rollout(t.path(), ID));
    }
}
