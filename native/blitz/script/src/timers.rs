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
        self.timers.push(Timer {
            id,
            deadline: now + delay,
            kind,
            interval,
            callback,
            args,
        });
        id
    }

    pub fn remove(&mut self, id: u64) {
        self.timers.retain(|timer| timer.id != id);
        self.taken.retain(|taken| *taken != id);
    }

    /// Whether a timer that was taken may still run. Another one may have canceled it.
    pub fn may_run(&mut self, id: u64) -> bool {
        let place = self.taken.iter().position(|taken| *taken == id);
        place.map(|at| self.taken.swap_remove(at)).is_some()
    }

    pub fn set_hidden(&mut self, hidden: bool, now: Timestamp) {
        self.hidden = hidden.then_some(now);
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
        self.timers.iter().filter_map(|timer| self.due(timer)).min()
    }

    /// Remove and return all timers that are due at `now`, soonest first.
    /// Interval timers are rescheduled.
    pub fn take_due(&mut self, now: Timestamp) -> Vec<Timer> {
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

        due.sort_by_key(|timer| timer.deadline);
        due
    }
}
