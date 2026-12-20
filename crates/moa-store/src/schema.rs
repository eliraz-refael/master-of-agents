//! The schema, as an ordered list of migrations.

use rusqlite_migration::{M, Migrations};

/// The schema version this build writes (the number of migrations).
pub const SCHEMA_VERSION: usize = 5;

/// Every migration, oldest first. Under P6, `0001_v1.sql` was edited in place until the
/// switch-over; since then, changes are new, additive files, and 0001 is never edited.
pub fn migrations() -> Migrations<'static> {
    Migrations::new(vec![
        M::up(include_str!("sql/0001_v1.sql")),
        // The task coach: steps, last movement, look dates, hints, history, blocks.
        M::up(include_str!("sql/0002_coach.sql")),
        // Cards with choices: a suggestion's task, its choices and the label chosen.
        M::up(include_str!("sql/0003_choices.sql")),
        // A record for every worktree moa creates.
        M::up(include_str!("sql/0004_workspaces.sql")),
        // The day's plan: moa's draft, and what the user accepted.
        M::up(include_str!("sql/0005_day_plans.sql")),
    ])
}
