//! Timer support (`setTimeout` / `setInterval` / `requestAnimationFrame`)

use blitz_traits::time::Timestamp;
use boa_engine::JsValue;
use boa_engine::object::JsObject;
use web_time::Duration;

pub(crate) struct Timer {
    pub id: u64,
    pub deadline: Timestamp,
    pub kind: TimerKind,
    /// `Some` for `setInterval` timers, which reschedule themselves.
    pub interval: Option<Duration>,
    pub callback: JsObject,
    pub args: Vec<JsValue>,
}

/// How a timer behaves while nobody can see the page.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimerKind {
    /// For the next frame. There are none while the page is hidden.
    Frame,
    /// For something that takes some time. Those take at least a second while the page is hidden.
    Delay,
    /// For as soon as possible. Loading depends on these.
    Task,
}

/// How often timers run while the page is hidden.
const HIDDEN_PACE: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(crate) struct TimerQueue {
    next_id: u64,
    timers: Vec<Timer>,
    /// Earliest runnable deadline, accounting for hidden frames and throttling.
    next: Option<Timestamp>,
    /// While the page is hidden, when delayed timers may run next.
    hidden: Option<Timestamp>,
    /// The timers that were taken last and may still be canceled.
    taken: Vec<u64>,
}

impl TimerQueue {
    pub fn add(
        &mut self,
        now: Timestamp,
        kind: TimerKind,
        delay: Duration,
        interval: Option<Duration>,
        callback: JsObject,
        args: Vec<JsValue>,
    ) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        let timer = Timer {
            id,
            deadline: now + delay,
            kind,
            interval,
            callback,
            args,
        };
        if let Some(due) = self.due(&timer) {
            self.next = Some(self.next.map_or(due, |next| next.min(due)));
        }
        self.timers.push(timer);
        id
    }

    pub fn remove(&mut self, id: u64) {
        if let Some(index) = self.timers.iter().position(|timer| timer.id == id) {
            let removed = self.timers.remove(index);
            if self.next.is_some() && self.due(&removed) == self.next {
                self.refresh_deadline();
            }
        }
        self.taken.retain(|taken| *taken != id);
    }

    /// Whether a timer that was taken may still run. Another one may have canceled it.
    pub fn may_run(&mut self, id: u64) -> bool {
        let place = self.taken.iter().position(|taken| *taken == id);
        place.map(|at| self.taken.swap_remove(at)).is_some()
    }

    pub fn set_hidden(&mut self, hidden: bool, now: Timestamp) {
        self.hidden = hidden.then_some(now);
        self.refresh_deadline();
    }

    /// When a timer runs, if the page stays as it is.
    fn due(&self, timer: &Timer) -> Option<Timestamp> {
        match (self.hidden, timer.kind) {
            (None, _) | (_, TimerKind::Task) => Some(timer.deadline),
            (Some(_), TimerKind::Frame) => None,
            (Some(next), TimerKind::Delay) => Some(timer.deadline.max(next)),
        }
    }

    /// The deadline of the timer which is due soonest (if any)
    pub fn next_deadline(&self) -> Option<Timestamp> {
        self.next
    }

    fn refresh_deadline(&mut self) {
        self.next = self.timers.iter().filter_map(|timer| self.due(timer)).min();
    }

    /// Remove and return all timers that are due at `now`, soonest first.
    /// Interval timers are rescheduled.
    pub fn take_due(&mut self, now: Timestamp) -> Vec<Timer> {
        if self.next.is_none_or(|deadline| now < deadline) {
            return Vec::new();
        }
        let mut due: Vec<Timer> = Vec::new();
        let mut idx = 0;
        while idx < self.timers.len() {
            if self.due(&self.timers[idx]).is_some_and(|due| due <= now) {
                due.push(self.timers.swap_remove(idx));
            } else {
                idx += 1;
            }
        }

        if self.hidden.is_some() && due.iter().any(|timer| timer.kind == TimerKind::Delay) {
            self.hidden = Some(now + HIDDEN_PACE);
        }
        self.taken = due.iter().map(|timer| timer.id).collect();

        // Reschedule interval timers
        for timer in &due {
            if let Some(interval) = timer.interval {
                self.timers.push(Timer {
                    id: timer.id,
                    deadline: now + interval.max(Duration::from_millis(1)),
                    kind: timer.kind,
                    interval: timer.interval,
                    callback: timer.callback.clone(),
                    args: timer.args.clone(),
                });
            }
        }

        self.refresh_deadline();
        due.sort_by_key(|timer| timer.deadline);
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(queue: &mut TimerQueue, kind: TimerKind, ms: u64, repeat: bool) -> u64 {
        let delay = Duration::from_millis(ms);
        queue.add(
            Timestamp::ZERO,
            kind,
            delay,
            repeat.then_some(delay),
            JsObject::with_null_proto(),
            Vec::new(),
        )
    }

    #[test]
    fn earliest_timer_can_change_before_it_fires() {
        let mut queue = TimerQueue::default();
        let start = Timestamp::ZERO;
        let later = add(&mut queue, TimerKind::Delay, 20, false);
        let first = add(&mut queue, TimerKind::Delay, 5, false);
        assert_eq!(
            queue.next_deadline(),
            Some(start + Duration::from_millis(5))
        );
        assert!(queue.take_due(start).is_empty());
        queue.remove(first);
        let deadline = start + Duration::from_millis(20);
        assert_eq!(queue.next_deadline(), Some(deadline));
        assert_eq!(queue.take_due(deadline)[0].id, later);
        assert_eq!(queue.next_deadline(), None);
    }

    #[test]
    fn hidden_interval_yields_to_tasks_and_frames_resume_when_shown() {
        let mut queue = TimerQueue::default();
        let start = Timestamp::ZERO;
        let frame = add(&mut queue, TimerKind::Frame, 1, false);
        queue.set_hidden(true, start);
        assert_eq!(queue.next_deadline(), None);
        let interval = add(&mut queue, TimerKind::Delay, 5, true);
        let now = start + Duration::from_millis(5);
        assert_eq!(queue.take_due(now)[0].id, interval);
        assert_eq!(queue.next_deadline(), Some(now + HIDDEN_PACE));
        let task = add(&mut queue, TimerKind::Task, 6, false);
        assert_eq!(queue.take_due(start + Duration::from_millis(6))[0].id, task);
        assert_eq!(queue.next_deadline(), Some(now + HIDDEN_PACE));
        queue.remove(interval);
        assert_eq!(queue.next_deadline(), None);
        queue.set_hidden(false, now + HIDDEN_PACE);
        assert_eq!(
            queue.next_deadline(),
            Some(start + Duration::from_millis(1))
        );
        assert_eq!(queue.take_due(now + HIDDEN_PACE)[0].id, frame);
        assert_eq!(queue.next_deadline(), None);
    }
}
