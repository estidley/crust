//! The thread that writes machine code while the scripts go on.

use cranelift_codegen::{
    Context,
    control::ControlPlane,
    isa::{OwnedTargetIsa, TargetIsa},
};
use std::{
    sync::{
        LazyLock,
        mpsc::{Sender, channel},
    },
    thread,
};

struct Job {
    number: u64,
    context: Context,
    isa: OwnedTargetIsa,
    reply: Sender<Written>,
}

/// What came of a job.
pub(super) struct Written {
    pub(super) number: u64,
    /// `None` if there can't be any code.
    pub(super) context: Option<Context>,
}

/// All contexts share one thread, which sleeps most of the time.
static JOBS: LazyLock<Option<Sender<Job>>> = LazyLock::new(|| {
    let (sender, receiver) = channel::<Job>();
    let work = move || {
        for mut job in receiver {
            let is_written = write(&mut job.context, &*job.isa);
            // Nobody listens anymore if the page was closed.
            let _ = job.reply.send(Written {
                number: job.number,
                context: is_written.then_some(job.context),
            });
        }
    };
    let thread = thread::Builder::new().name("compile scripts".into()).stack_size(8 << 20);
    thread.spawn(work).ok().map(|_| sender)
});

/// Has code written by the other thread. Gives the description back if there is no such thread.
pub(super) fn start(
    number: u64,
    context: Context,
    isa: OwnedTargetIsa,
    reply: Sender<Written>,
) -> Result<(), Context> {
    let Some(jobs) = &*JOBS else {
        return Err(context);
    };
    let job = Job { number, context, isa, reply };
    jobs.send(job).map_err(|error| error.0.context)
}

/// Writes the code that was described. Says whether that worked.
pub(super) fn write(context: &mut Context, isa: &dyn TargetIsa) -> bool {
    context.compile(isa, &mut ControlPlane::default()).is_ok()
}
