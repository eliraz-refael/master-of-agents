//! When a task counts as stalled (the coach's spec, section 3): shared by `task show` and the
//! look block.

use crate::Now;
use crate::model::{Task, TaskStatus, Who};
use crate::time::local_day;

/// How many local calendar days without movement make a task stalled.
pub const STALLED_DAYS: i64 = 7;

/// The local calendar days, in `now`'s zone, since `task` last moved (`moved_at`), when that
/// makes it stalled: open, not on someone else (`waiting`, `blocked`, or `who` other), and at
/// least [`STALLED_DAYS`]. `None` otherwise, and when its last move is unknown (`moved_at`
/// 0, an older daemon's row).
pub fn stalled_days(task: &Task, now: &Now) -> Option<i64> {
    let on_someone_else = matches!(task.status, TaskStatus::Waiting | TaskStatus::Blocked)
        || task.who == Some(Who::Other);
    if !task.status.is_open() || on_someone_else || task.moved_at.0 == 0 {
        return None;
    }
    let moved = local_day(task.moved_at, &now.tz);
    let days = i64::from(moved.until(now.local_day).ok()?.get_days());
    (days >= STALLED_DAYS).then_some(days)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TaskId;
    use crate::time::{UtcMs, spike_local_to_utc};
    use jiff::tz::TimeZone;
    use std::time::Duration;

    fn tz() -> TimeZone {
        TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap()
    }

    fn at(local: &str) -> UtcMs {
        spike_local_to_utc(local, &tz()).unwrap()
    }

    fn now(local: &str) -> Now {
        Now::at(at(local), Duration::ZERO, tz())
    }

    fn task(status: TaskStatus, moved: &str) -> Task {
        Task {
            id: TaskId(1),
            project_id: None,
            title: "t".into(),
            status,
            blocked_on: None,
            today: None,
            session_id: None,
            note: None,
            who: Some(Who::You),
            due: None,
            priority: None,
            created_at: at(moved),
            updated_at: at(moved),
            done_at: None,
            parent_id: None,
            moved_at: at(moved),
            look_at: None,
        }
    }

    #[test]
    fn days_are_local_calendar_days() {
        // 6 days and 8 hours, but 7 calendar days.
        let t = task(TaskStatus::Todo, "2026-11-08 23:50:00");
        assert_eq!(stalled_days(&t, &now("2026-11-15 08:00:00")), Some(7));
        assert_eq!(stalled_days(&t, &now("2026-11-14 23:59:00")), None);
        // Across the change from summer time: still calendar days.
        let t = task(TaskStatus::Active, "2026-10-25 00:10:00");
        assert_eq!(stalled_days(&t, &now("2026-11-01 23:00:00")), Some(7));
    }

    #[test]
    fn only_an_open_task_on_no_one_else_stalls() {
        let long_ago = "2026-10-01 12:00:00";
        let later = now("2026-11-15 12:00:00");
        for s in [TaskStatus::Idea, TaskStatus::Todo, TaskStatus::Active] {
            assert_eq!(stalled_days(&task(s, long_ago), &later), Some(45), "{s}");
        }
        for s in [
            TaskStatus::Waiting,
            TaskStatus::Blocked,
            TaskStatus::Done,
            TaskStatus::Dropped,
        ] {
            assert_eq!(stalled_days(&task(s, long_ago), &later), None, "{s}");
        }
        // On someone else by `who`, whatever its status.
        let mut t = task(TaskStatus::Todo, long_ago);
        t.who = Some(Who::Other);
        assert_eq!(stalled_days(&t, &later), None);
        for who in [None, Some(Who::You), Some(Who::Agent)] {
            t.who = who;
            assert_eq!(stalled_days(&t, &later), Some(45), "{who:?}");
        }
    }

    #[test]
    fn an_unknown_last_move_never_stalls() {
        // An older daemon's row has no `moved_at`: 0, not 1 Jan 1970.
        let mut t = task(TaskStatus::Todo, "2026-10-01 12:00:00");
        t.moved_at = UtcMs(0);
        assert_eq!(stalled_days(&t, &now("2026-11-15 12:00:00")), None);
    }
}
