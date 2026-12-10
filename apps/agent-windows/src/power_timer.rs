//! Local power scheduler. Pure state transitions; no OS calls.
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Shutdown,
    Restart,
    Hibernate,
}
impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::Shutdown => "Выключение",
            Self::Restart => "Перезагрузка",
            Self::Hibernate => "Гибернация",
        }
    }
}
pub const PRESETS: [u64; 7] = [5, 15, 30, 60, 120, 240, 480];
#[derive(Clone, Copy)]
struct Pending {
    action: Action,
    deadline: Instant,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Tick {
    Idle,
    Waiting,
    Due(Action),
    Expired,
}
#[derive(Default)]
pub struct Scheduler {
    pending: Option<Pending>,
}
impl Scheduler {
    pub fn schedule(&mut self, now: Instant, action: Action, minutes: u64) -> bool {
        if self.pending.is_some() || !PRESETS.contains(&minutes) {
            return false;
        }
        let Some(deadline) = now.checked_add(Duration::from_secs(minutes * 60)) else {
            return false;
        };
        self.pending = Some(Pending { action, deadline });
        true
    }
    pub fn remaining(&self, now: Instant) -> Option<(Action, Duration)> {
        self.pending
            .map(|p| (p.action, p.deadline.saturating_duration_since(now)))
    }
    pub fn cancel(&mut self) -> bool {
        self.pending.take().is_some()
    }
    pub fn tick(&mut self, now: Instant) -> Tick {
        let Some(p) = self.pending else {
            return Tick::Idle;
        };
        if now < p.deadline {
            return Tick::Waiting;
        }
        self.pending = None;
        // Never execute a stale action after an extended stall or resume.
        if now.duration_since(p.deadline) > Duration::from_secs(5) {
            Tick::Expired
        } else {
            Tick::Due(p.action)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_pending_action_and_explicit_cancellation() {
        let now = Instant::now();
        let mut s = Scheduler::default();
        assert!(!s.schedule(now, Action::Shutdown, 0));
        assert!(s.schedule(now, Action::Hibernate, 15));
        assert!(!s.schedule(now, Action::Restart, 5));
        assert_eq!(
            s.remaining(now),
            Some((Action::Hibernate, Duration::from_secs(900)))
        );
        assert!(s.cancel());
        assert_eq!(s.tick(now + Duration::from_secs(900)), Tick::Idle);
    }
    #[test]
    fn due_is_single_use_and_stale_action_is_discarded() {
        let now = Instant::now();
        let mut s = Scheduler::default();
        assert!(s.schedule(now, Action::Restart, 5));
        assert_eq!(s.tick(now + Duration::from_secs(299)), Tick::Waiting);
        assert_eq!(
            s.tick(now + Duration::from_secs(300)),
            Tick::Due(Action::Restart)
        );
        assert_eq!(s.tick(now + Duration::from_secs(301)), Tick::Idle);
        assert!(s.schedule(now, Action::Shutdown, 5));
        assert_eq!(s.tick(now + Duration::from_secs(306)), Tick::Expired);
        assert_eq!(s.tick(now + Duration::from_secs(307)), Tick::Idle);
    }
}
