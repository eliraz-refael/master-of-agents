use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use moa_core::model::PlanStatus;
use moa_store::{SCHEMA_VERSION, Store, StoreError, migrations};
use rusqlite::{Connection, ErrorCode, OpenFlags};
use sha2::{Digest, Sha256};

fn user_version(store: &Store) -> i64 {
    store
        .conn()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn migrations_are_valid() {
    migrations().validate().unwrap();
}

#[test]
fn new_db_is_at_the_current_version_with_every_table() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(
        &dir.path().join("brain/moa.db"),
        &dir.path().join("backups"),
    )
    .unwrap();
    assert_eq!(user_version(&store), SCHEMA_VERSION as i64);
    assert_eq!(store.ahead_of_build, None);

    let mut stmt = store
        .conn()
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .unwrap();
    let tables: Vec<String> = stmt
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        tables,
        [
            "activity",
            "asks",
            "conversations",
            "day_plans",
            "events",
            "feed",
            "groups",
            "meta",
            "moa_threads",
            "nags",
            "notes",
            "pane_bindings",
            "projects",
            "reports",
            "sessions",
            "spike_panes",
            "suggestions",
            "task_blocks",
            "task_history",
            "tasks",
            "terminals",
            "workspaces"
        ]
    );

    let mode: String = store
        .conn()
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    let fk: i64 = store
        .conn()
        .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
        .unwrap();
    assert_eq!(fk, 1);
}

#[test]
fn created_dirs_are_private() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("brain/moa.db");
    Store::open(&db, &dir.path().join("backups")).unwrap();
    let mode = std::fs::metadata(db.parent().unwrap())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn project_names_are_unique_ignoring_case() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("moa.db"), &dir.path().join("backups")).unwrap();
    let insert = |name: &str| {
        store.conn().execute(
            "INSERT INTO projects (name, created_at, updated_at) VALUES (?1, 0, 0)",
            [name],
        )
    };
    insert("Lantern").unwrap();
    let err = insert("lantern").unwrap_err();
    assert_eq!(
        err.sqlite_error_code(),
        Some(ErrorCode::ConstraintViolation)
    );
    assert!(err.to_string().contains("UNIQUE"), "{err}");
}

#[test]
fn a_db_from_a_newer_build_opens_without_migrating() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("moa.db");
    let backups = dir.path().join("backups");
    let store = Store::open(&db, &backups).unwrap();
    store
        .conn()
        .pragma_update(None, "user_version", 99)
        .unwrap();
    drop(store);

    let store = Store::open(&db, &backups).unwrap();
    assert_eq!(store.ahead_of_build, Some(99));
    assert_eq!(user_version(&store), 99);
}

#[test]
fn read_only_open_never_creates() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("nope/moa.db");
    let err = Store::open_read_only(&db).err().expect("must fail");
    assert!(
        matches!(err, StoreError::Missing(ref p) if p == &db),
        "{err}"
    );
    // The text names the file, not the folder it was looked for in.
    assert_eq!(err.to_string(), "there is no database at moa.db");
    assert!(!db.exists());
    assert!(!db.parent().unwrap().exists());
}

fn sha(path: &Path) -> String {
    format!("{:x}", Sha256::digest(std::fs::read(path).unwrap()))
}

fn journal_mode_read_only(db: &Path) -> String {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap()
}

/// A rollback-journal database with one table and the given `user_version`.
fn another_apps_db(path: &Path, user_version: i64) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(&format!(
        "CREATE TABLE x(a); PRAGMA user_version = {user_version};"
    ))
    .unwrap();
}

#[test]
fn a_foreign_database_is_refused_before_anything_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("other.db");
    another_apps_db(&db, 0);
    let before = sha(&db);

    let err = Store::open(&db, &dir.path().join("backups"))
        .err()
        .expect("must fail");
    assert!(matches!(err, StoreError::NotABrain), "{err}");
    assert_eq!(sha(&db), before);
    for sidecar in moa_store::sidecars(&db) {
        assert!(!sidecar.exists(), "{}", sidecar.display());
    }
    assert_eq!(journal_mode_read_only(&db), "delete");
}

#[test]
fn another_apps_versioned_database_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("other.db");
    another_apps_db(&db, 7);
    let before = sha(&db);

    let err = Store::open(&db, &dir.path().join("backups"))
        .err()
        .expect("must fail");
    assert!(matches!(err, StoreError::NotABrain), "{err}");
    assert_eq!(sha(&db), before);

    let err = Store::open_read_only(&db).err().expect("must fail");
    assert!(matches!(err, StoreError::NotABrain), "{err}");
    assert_eq!(sha(&db), before);
}

#[test]
fn a_file_that_isnt_sqlite_is_refused_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("notes.txt");
    std::fs::write(&db, b"hello\n").unwrap();

    let err = Store::open(&db, &dir.path().join("backups"))
        .err()
        .expect("must fail");
    assert!(matches!(err, StoreError::NotABrain), "{err}");
    assert_eq!(std::fs::read(&db).unwrap(), b"hello\n");
    for sidecar in moa_store::sidecars(&db) {
        assert!(!sidecar.exists(), "{}", sidecar.display());
    }
}

#[test]
fn an_empty_file_becomes_a_brain() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("moa.db");
    std::fs::write(&db, b"").unwrap();

    let store = Store::open(&db, &dir.path().join("backups")).unwrap();
    assert_eq!(user_version(&store), SCHEMA_VERSION as i64);
}

/// A brain made by `0001_v1.sql` alone, at version 1, as the switch-over left it.
fn a_v1_db(path: &Path) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(include_str!("../src/sql/0001_v1.sql"))
        .unwrap();
    conn.pragma_update(None, "user_version", 1).unwrap();
}

#[test]
fn a_v1_db_with_tasks_migrates_and_backfills_moved_at() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("moa.db");
    let backups = dir.path().join("backups");
    a_v1_db(&db);
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "INSERT INTO projects (id, name, created_at, updated_at) VALUES (1, 'Lantern', 5, 6);
             INSERT INTO tasks (id, project_id, title, created_at, updated_at)
               VALUES (1, 1, 'Trim the wick', 10, 1700);
             INSERT INTO tasks (id, project_id, title, created_at, updated_at)
               VALUES (2, 1, 'Fill the oil', 20, 2900);",
        )
        .unwrap();
    }

    let store = Store::open(&db, &backups).unwrap();
    assert_eq!(user_version(&store), SCHEMA_VERSION as i64);

    let mut stmt = store
        .conn()
        .prepare("SELECT id, moved_at, updated_at, parent_id, look_at FROM tasks ORDER BY id")
        .unwrap();
    type Row = (i64, i64, i64, Option<i64>, Option<String>);
    let tasks: Vec<Row> = stmt
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        tasks,
        [(1, 1700, 1700, None, None), (2, 2900, 2900, None, None)]
    );
    let (look_at, hint): (Option<String>, Option<String>) = store
        .conn()
        .query_row("SELECT look_at, hint FROM projects WHERE id = 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((look_at, hint), (None, None));

    let backup = backups.join(format!("pre-v{SCHEMA_VERSION}.db"));
    assert!(backup.exists(), "{}", backup.display());
    let version: i64 = Connection::open_with_flags(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 1);
}

/// A brain at version 2, as the task coach's first PR left it.
fn a_v2_db(path: &Path) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(include_str!("../src/sql/0001_v1.sql"))
        .unwrap();
    conn.execute_batch(include_str!("../src/sql/0002_coach.sql"))
        .unwrap();
    conn.pragma_update(None, "user_version", 2).unwrap();
}

#[test]
fn a_v2_database_opens_as_v5_with_plain_suggestions() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("moa.db");
    let backups = dir.path().join("backups");
    a_v2_db(&db);
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "INSERT INTO suggestions (id, text, status, actions, result, created_at, resolved_at)
               VALUES (1, 'tidy up', 'accepted', '[{\"verb\":\"note\",\"args\":[\"x\"]}]', 'done', 10, 11);
             INSERT INTO suggestions (id, text, created_at) VALUES (2, 'rest', 20);",
        )
        .unwrap();
    }

    let store = Store::open(&db, &backups).unwrap();
    assert_eq!(SCHEMA_VERSION, 5);
    assert_eq!(user_version(&store), 5);
    let snap = store.load_snapshot().unwrap();
    assert!(snap.unknown.is_empty(), "{:?}", snap.unknown);
    assert_eq!(snap.suggestions.len(), 2);
    for s in &snap.suggestions {
        assert_eq!(s.task_id, None, "#{}", s.id.0);
        assert!(s.choices.is_empty(), "#{}", s.id.0);
        assert_eq!(s.chosen, None, "#{}", s.id.0);
    }
    assert_eq!(snap.suggestions[0].actions.len(), 1);
    assert_eq!(
        snap.suggestions[0].chosen_actions(),
        &snap.suggestions[0].actions[..]
    );

    let backup = backups.join("pre-v5.db");
    let version: i64 = Connection::open_with_flags(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 2);
}

/// A brain at version 3, as cards with choices left it.
fn a_v3_db(path: &Path) {
    a_v2_db(path);
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(include_str!("../src/sql/0003_choices.sql"))
        .unwrap();
    conn.pragma_update(None, "user_version", 3).unwrap();
}

#[test]
fn a_version_3_db_gains_workspaces_and_opens_as_v5() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("moa.db");
    let backups = dir.path().join("backups");
    a_v3_db(&db);
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "INSERT INTO projects (id, name, created_at, updated_at) VALUES (1, 'Lantern', 5, 6);",
        )
        .unwrap();
    }

    let store = Store::open(&db, &backups).unwrap();
    assert_eq!(SCHEMA_VERSION, 5);
    assert_eq!(user_version(&store), 5);
    let snap = store.load_snapshot().unwrap();
    assert!(snap.unknown.is_empty(), "{:?}", snap.unknown);
    assert_eq!(snap.projects.len(), 1);
    assert!(snap.workspaces.is_empty());
    assert_eq!(snap.next_ids.workspace, 1);

    // A workspace outlives its project: the link clears, the row stays.
    let count = |sql: &str| -> i64 { store.conn().query_row(sql, [], |r| r.get(0)).unwrap() };
    store
        .conn()
        .execute_batch(
            "INSERT INTO workspaces (id, path, repo, branch, base_ref, base_commit, created_by,
               project_id, created_at)
               VALUES (1, '/tmp/w', '/tmp/r', 'b', 'main', 'abc', 'you', 1, 7);
             DELETE FROM projects WHERE id = 1;",
        )
        .unwrap();
    assert_eq!(
        count("SELECT count(*) FROM workspaces WHERE project_id IS NULL"),
        1
    );

    let backup = backups.join("pre-v5.db");
    let version: i64 = Connection::open_with_flags(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 3);
}

/// A brain at version 4, as worktree records left it.
fn a_v4_db(path: &Path) {
    a_v3_db(path);
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(include_str!("../src/sql/0004_workspaces.sql"))
        .unwrap();
    conn.pragma_update(None, "user_version", 4).unwrap();
}

#[test]
fn a_version_4_db_gains_day_plans() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("moa.db");
    let backups = dir.path().join("backups");
    a_v4_db(&db);

    let store = Store::open(&db, &backups).unwrap();
    assert_eq!(SCHEMA_VERSION, 5);
    assert_eq!(user_version(&store), 5);
    let snap = store.load_snapshot().unwrap();
    assert!(snap.unknown.is_empty(), "{:?}", snap.unknown);
    assert!(snap.day_plans.is_empty());

    store
        .conn()
        .execute_batch(
            "INSERT INTO day_plans (day, status, created_at, updated_at)
               VALUES ('2026-12-18', 'none_today', 7, 8);",
        )
        .unwrap();
    let snap = store.load_snapshot().unwrap();
    assert_eq!(snap.day_plans.len(), 1);
    assert_eq!(snap.day_plans[0].status, PlanStatus::NoneToday);

    let backup = backups.join("pre-v5.db");
    let version: i64 = Connection::open_with_flags(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 4);
}

#[test]
fn task_history_refuses_a_kind_it_does_not_know() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("moa.db"), &dir.path().join("backups")).unwrap();
    store
        .conn()
        .execute_batch(
            "INSERT INTO tasks (id, title, created_at, updated_at) VALUES (1, 't', 0, 0);
             INSERT INTO task_history (task_id, at, kind) VALUES (1, 1, 'broke_down');",
        )
        .unwrap();
    let err = store
        .conn()
        .execute(
            "INSERT INTO task_history (task_id, at, kind) VALUES (1, 2, 'nagged')",
            [],
        )
        .unwrap_err();
    assert_eq!(
        err.sqlite_error_code(),
        Some(ErrorCode::ConstraintViolation)
    );
    assert!(err.to_string().contains("CHECK"), "{err}");
}

#[test]
fn deleting_a_task_takes_its_steps_history_and_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("moa.db"), &dir.path().join("backups")).unwrap();
    store
        .conn()
        .execute_batch(
            "INSERT INTO tasks (id, title, created_at, updated_at) VALUES (1, 'parent', 0, 0);
             INSERT INTO tasks (id, title, parent_id, created_at, updated_at)
               VALUES (2, 'step', 1, 0, 0);
             INSERT INTO tasks (id, title, created_at, updated_at) VALUES (3, 'other', 0, 0);
             INSERT INTO task_history (task_id, at, kind) VALUES (1, 1, 'shown');
             INSERT INTO task_blocks (task_id, blocks_id) VALUES (1, 3);
             INSERT INTO task_blocks (task_id, blocks_id) VALUES (3, 1);
             DELETE FROM tasks WHERE id = 1;",
        )
        .unwrap();
    let count = |sql: &str| -> i64 { store.conn().query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(count("SELECT count(*) FROM tasks"), 1);
    assert_eq!(count("SELECT count(*) FROM task_history"), 0);
    assert_eq!(count("SELECT count(*) FROM task_blocks"), 0);
}
