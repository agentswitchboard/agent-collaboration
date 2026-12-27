//! Where a test can end the setup, or refuse it a write, between any two of its steps.

/// One step on the disk or in the record comes next.
#[cfg(not(test))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "a test refuses the step here, as a full disk would"
)]
pub const fn step() -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
pub use stopping::{Stop, step, stopped_at};

#[cfg(test)]
mod stopping {
    use std::{
        cell::Cell,
        io,
        panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    };

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Stop {
        /// The program ends there.
        Killed,
        /// The step is refused once, and the program goes on.
        Refused,
    }

    thread_local! {
        static NEXT: Cell<Option<(usize, Stop)>> = const { Cell::new(None) };
    }

    struct Killed;

    pub fn step() -> io::Result<()> {
        match NEXT.get() {
            None => Ok(()),
            Some((0, stop)) => {
                NEXT.set(None);
                match stop {
                    Stop::Killed => resume_unwind(Box::new(Killed)),
                    Stop::Refused => Err(io::Error::other("refused")),
                }
            }
            Some((left, stop)) => {
                NEXT.set(Some((left - 1, stop)));
                Ok(())
            }
        }
    }

    /// Runs `work` with a stop after `steps` steps. `None` when it was killed, and whether the
    /// stop was reached at all.
    pub fn stopped_at<T>(steps: usize, stop: Stop, work: impl FnOnce() -> T) -> (Option<T>, bool) {
        NEXT.set(Some((steps, stop)));
        let done = catch_unwind(AssertUnwindSafe(work));
        let was_reached = NEXT.take().is_none();
        match done {
            Ok(done) => (Some(done), was_reached),
            Err(cause) if cause.is::<Killed>() => (None, was_reached),
            Err(cause) => resume_unwind(cause),
        }
    }
}
