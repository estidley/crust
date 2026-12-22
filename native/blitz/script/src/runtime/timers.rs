//! Timer bindings and delivery of due callbacks.

use blitz_traits::time::Timestamp;
use std::sync::atomic::{AtomicU64, Ordering};
use boa_engine::object::JsObject;
use boa_engine::{Context, JsResult, JsValue};
use web_time::Duration;

use super::{ScriptRuntime, Slice, events::report_js_error};
use crate::dom::dom_ctx;
use crate::timers::TimerKind;

/// The time between frames in nanoseconds. Displays usually show 60 frames a second.
static FRAME_INTERVAL: AtomicU64 = AtomicU64::new(1_000_000_000 / 60);

/// The interval between frames, as far as scripts can tell: how often callbacks of
/// `requestAnimationFrame` run, and how often an animating document wants a frame.
pub(crate) fn frame_interval() -> Duration {
    Duration::from_nanos(FRAME_INTERVAL.load(Ordering::Relaxed))
}

/// Tells all documents how often the display shows a new frame.
pub fn set_frame_interval(interval: Duration) {
    let nanos = interval.clamp(Duration::from_millis(1), Duration::from_secs(1));
    FRAME_INTERVAL.store(nanos.as_nanos() as u64, Ordering::Relaxed);
}

impl ScriptRuntime {
    /// The deadline of the soonest pending timer (if any)
    pub fn next_timer_deadline(&self) -> Option<Timestamp> {
        let state = self.ctx.state.borrow();
        if !self.late.is_empty() {
            return Some(state.clock.now());
        }
        state.timers.next_deadline()
    }

    pub fn set_hidden(&mut self, hidden: bool) {
        let mut state = self.ctx.state.borrow_mut();
        let now = state.clock.now();
        state.timers.set_hidden(hidden, now);
    }

    /// Run the timers that are currently due, or as many as fit into the slice of time given to
    /// scripts. Returns `true` if any JavaScript was run.
    pub fn run_due_timers(&mut self) -> bool {
        if self.slice.as_ref().is_some_and(|slice| slice.is_paused) {
            return false;
        }
        if self.late.is_empty() {
            let mut state = self.ctx.state.borrow_mut();
            let now = state.clock.now();
            self.late = state.timers.take_due(now).into();
        }
        let mut ran = false;
        while let Some(timer) = self.late.pop_front() {
            if !self.ctx.state.borrow_mut().timers.may_run(timer.id) {
                continue;
            }
            ran = true;
            if let Err(error) =
                timer
                    .callback
                    .call(&JsValue::undefined(), &timer.args, &mut self.context)
            {
                report_js_error(&self.ctx, &mut self.context, "timer callback", &error);
            }
            self.run_jobs("timer microtasks");
            // What belongs to one frame runs together.
            let next = self.late.front();
            let same_frame = timer.kind == TimerKind::Frame
                && next.is_some_and(|next| next.kind == TimerKind::Frame);
            if !same_frame && self.slice.as_ref().is_some_and(Slice::is_over) {
                break;
            }
        }
        ran
    }
}

fn kind_for(delay: Duration) -> TimerKind {
    if delay.is_zero() {
        TimerKind::Task
    } else {
        TimerKind::Delay
    }
}

fn timer_args(
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<Option<(JsObject, Duration, Vec<JsValue>)>> {
    let Some(callback) = args
        .first()
        .and_then(|value| value.as_object())
        .filter(|obj| obj.is_callable())
    else {
        return Ok(None);
    };
    let delay_ms = match args.get(1) {
        Some(value) => value.to_number(context)?,
        None => 0.0,
    };
    let delay_ms = if delay_ms.is_finite() && delay_ms > 0.0 {
        delay_ms
    } else {
        0.0
    };
    let rest: Vec<JsValue> = args.iter().skip(2).cloned().collect();
    Ok(Some((
        callback,
        Duration::from_secs_f64(delay_ms / 1000.0),
        rest,
    )))
}

pub(super) fn set_timeout(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let Some((callback, delay, rest)) = timer_args(args, context)? else {
        return Ok(JsValue::from(0));
    };
    let mut state = ctx.state.borrow_mut();
    let now = state.clock.now();
    let id = state.timers.add(now, kind_for(delay), delay, None, callback, rest);
    Ok(JsValue::from(id as f64))
}

pub(super) fn set_interval(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let Some((callback, delay, rest)) = timer_args(args, context)? else {
        return Ok(JsValue::from(0));
    };
    let mut state = ctx.state.borrow_mut();
    let now = state.clock.now();
    let id = state.timers.add(now, TimerKind::Delay, delay, Some(delay), callback, rest);
    Ok(JsValue::from(id as f64))
}

pub(super) fn request_animation_frame(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let Some(callback) = args
        .first()
        .and_then(|value| value.as_object())
        .filter(|obj| obj.is_callable())
    else {
        return Ok(JsValue::from(0));
    };
    let mut state = ctx.state.borrow_mut();
    let now = state.clock.now();
    // Frames start at whole multiples of the interval, so that everything that asks for the
    // next one gets the same one.
    let interval = frame_interval().as_nanos();
    let next = (now.since_origin().as_nanos() / interval + 1) * interval;
    let next = Duration::from_nanos(next as u64);
    let timestamp = JsValue::from(next.as_secs_f64() * 1000.0);
    let delay = next - now.since_origin();
    let id = state
        .timers
        .add(now, TimerKind::Frame, delay, None, callback, vec![timestamp]);
    Ok(JsValue::from(id as f64))
}

pub(super) fn clear_timer(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let id = match args.first() {
        Some(value) => value.to_number(context)?,
        None => return Ok(JsValue::undefined()),
    };
    if id.is_finite() && id >= 0.0 {
        ctx.state.borrow_mut().timers.remove(id as u64);
    }
    Ok(JsValue::undefined())
}
