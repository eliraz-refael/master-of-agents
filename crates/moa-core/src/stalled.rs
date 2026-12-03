//! When a task counts as stalled (the coach's spec, section 3): shared by `task show` and the
//! look block.

use crate::Now;
use crate::model::{SessionId, Task, Who};
use crate::time::{UtcMs, local_day};

/// How many local calendar days without movement make a task stalled.
pub const STALLED_DAYS: i64 = 7;

/// When `task` last moved: the latest of its own `moved_at` and, when it's an agent's, its
/// session's last sighting; then the same for each of its `steps`. `seen` gives a session's
/// `last_seen_at`, which every hook event sets.
pub fn last_movement(
    task: &Task,
    steps: &[&Task],
    seen: impl Fn(SessionId) -> Option<UtcMs>,
) -> UtcMs {
    let own = |t: &Task| {
        let session = (t.who == Some(Who::Agent))
            .then_some(t.session_id)
            .flatten()
            .and_then(&seen);
        session.map_or(t.moved_at, |at| at.max(t.moved_at))
    };
    steps.iter().copied().map(&own).fold(own(task), UtcMs::max)
}

/// The local calendar days, in `now`'s zone, since `moved` (the task's [`last_movement`]),
/// when that makes `task` stalled: open, not on someone else (`waiting`, `blocked`, or `who`
/// other), and at least [`STALLED_DAYS`]. `None` otherwise, and when its own last move is
/// unknown (`moved_at` 0, an older daemon's row).
pub fn stalled_days(task: &Task, moved: UtcMs, now: &Now) -> Option<i64> {
    if !task.status.is_open() || task.on_someone_else() || task.moved_at.0 == 0 {
        return None;
    }
    let moved = local_day(moved, &now.tz);
    let days = i64::from(moved.until(now.local_day).ok()?.get_days());
    (days >= STALLED_DAYS).then_some(days)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{SessionId, TaskId, TaskStatus, Who};
    use crate::time::{UtcMs, spike_local_to_utc};
    use jiff::tz::TimeZone;
    use std::time::Duration;
    use uuid::Uuid;

    fn sid(n: u128) -> SessionId {
        SessionId(Uuid::from_u128(n))
    }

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
        assert_eq!(
            stalled_days(&t, t.moved_at, &now("2026-11-15 08:00:00")),
            Some(7)
        );
        assert_eq!(
            stalled_days(&t, t.moved_at, &now("2026-11-14 23:59:00")),
            None
        );
        // Across the change from summer time: still calendar days.
        let t = task(TaskStatus::Active, "2026-10-25 00:10:00");
        assert_eq!(
            stalled_days(&t, t.moved_at, &now("2026-11-01 23:00:00")),
            Some(7)
        );
    }

    #[test]
    fn only_an_open_task_on_no_one_else_stalls() {
        let long_ago = "2026-10-01 12:00:00";
        let later = now("2026-11-15 12:00:00");
        for s in [TaskStatus::Idea, TaskStatus::Todo, TaskStatus::Active] {
            let t = task(s, long_ago);
            assert_eq!(stalled_days(&t, t.moved_at, &later), Some(45), "{s}");
        }
        for s in [
            TaskStatus::Waiting,
            TaskStatus::Blocked,
            TaskStatus::Done,
            TaskStatus::Dropped,
        ] {
            let t = task(s, long_ago);
            assert_eq!(stalled_days(&t, t.moved_at, &later), None, "{s}");
        }
        // On someone else by `who`, whatever its status.
        let mut t = task(TaskStatus::Todo, long_ago);
        t.who = Some(Who::Other);
        assert_eq!(stalled_days(&t, t.moved_at, &later), None);
        for who in [None, Some(Who::You), Some(Who::Agent)] {
            t.who = who;
            assert_eq!(stalled_days(&t, t.moved_at, &later), Some(45), "{who:?}");
        }
    }

    #[test]
    fn an_unknown_last_move_never_stalls() {
        // An older daemon's row has no `moved_at`: 0, not 1 Jan 1970.
        let mut t = task(TaskStatus::Todo, "2026-10-01 12:00:00");
        t.moved_at = UtcMs(0);
        assert_eq!(
            stalled_days(&t, t.moved_at, &now("2026-11-15 12:00:00")),
            None
        );
    }

    #[test]
    fn an_agents_session_moves_its_task() {
        // Moved 20 days ago; its agent's session was seen yesterday.
        let mut t = task(TaskStatus::Active, "2026-10-26 12:00:00");
        t.who = Some(Who::Agent);
        t.session_id = Some(sid(9));
        let seen = |id: SessionId| (id == sid(9)).then(|| at("2026-11-14 12:00:00"));
        let moved = last_movement(&t, &[], seen);
        assert_eq!(moved, at("2026-11-14 12:00:00"));
        assert_eq!(stalled_days(&t, moved, &now("2026-11-15 12:00:00")), None);
    }

    #[test]
    fn a_session_doesnt_move_your_task() {
        let mut t = task(TaskStatus::Todo, "2026-10-26 12:00:00");
        t.who = Some(Who::You);
        t.session_id = Some(sid(9));
        let seen = |_| Some(at("2026-11-14 12:00:00"));
        assert_eq!(last_movement(&t, &[], seen), at("2026-10-26 12:00:00"));
    }

    #[test]
    fn a_step_moves_its_parent() {
        let parent = task(TaskStatus::Todo, "2026-10-26 12:00:00");
        let mut step = task(TaskStatus::Todo, "2026-11-13 09:00:00");
        step.parent_id = Some(parent.id);
        let moved = last_movement(&parent, &[&step], |_| None);
        assert_eq!(moved, at("2026-11-13 09:00:00"));
        assert_eq!(
            stalled_days(&parent, moved, &now("2026-11-15 12:00:00")),
            None
        );
    }

    #[test]
    fn an_unknown_move_never_stalls() {
        let mut t = task(TaskStatus::Todo, "2026-10-01 12:00:00");
        t.moved_at = UtcMs(0);
        let moved = last_movement(&t, &[], |_| Some(at("2026-10-01 12:00:00")));
        assert_eq!(stalled_days(&t, moved, &now("2026-11-15 12:00:00")), None);
    }
}
