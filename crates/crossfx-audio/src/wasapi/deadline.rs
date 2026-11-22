//! A call into Windows that may never come back, made on a thread of its own and waited for no
//! longer than a deadline (fix round 2, R1).
//!
//! Activating an endpoint's `IAudioClient` normally takes milliseconds, but nothing bounds it: a
//! driver that hangs in it holds the calling thread for as long as it likes. The lanes' own
//! streams are opened on their stream threads, which the control thread waits for no longer than
//! `stream`'s `OPEN_TIMEOUT`. The echo canceller's far end is opened after the microphone already
//! runs, and its loopback is probed by the control thread: neither may be held up by it. So both
//! hand the call to a [`Deadlined`] thread and go on.
//!
//! The worker is given the sending side of a channel of one, and sends its result itself, inside
//! whatever it joined (the COM apartment): when nobody waits any more — the deadline passed, the
//! stream ended — the send fails and the worker releases the result there, on its own thread, in
//! its own apartment. A worker that never comes back is a thread left behind, never a thread held
//! up; each caller has at most one under way (`stream`, `super::Windows::probe_far_end`).
//!
//! Real time: [`Deadlined::poll`] is a `try_recv` on a bounded channel — no allocation, no lock —
//! and is what a stream thread's loop may call; [`Deadlined::spawn`] and [`Deadlined::wait`]
//! allocate and block, before the loop or off it.

use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TryRecvError};

/// Where a [`Deadlined`] call stands.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Waited<T> {
    /// Still under way, and its deadline not yet passed.
    Pending,
    /// Done: what it sent.
    Done(T),
    /// Not done by its deadline. The worker may still finish; what it sends then is the caller's
    /// to take or to drop with the [`Deadlined`].
    Overdue,
    /// The worker ended without sending anything (it panicked).
    Lost,
}

/// A call under way on a thread of its own (module docs).
#[derive(Debug)]
pub(crate) struct Deadlined<T> {
    result: Receiver<T>,
    deadline: Instant,
}

impl<T: Send + 'static> Deadlined<T> {
    /// Run `work` on a new thread named `name`, to be waited for until `timeout` from now. `work`
    /// sends its result on the sender it is given (module docs). `Err` when no thread could be
    /// started.
    ///
    /// # Errors
    /// The thread could not be spawned.
    pub(crate) fn spawn(
        name: &str,
        timeout: Duration,
        work: impl FnOnce(&Sender<T>) + Send + 'static,
    ) -> std::io::Result<Self> {
        let (sender, result) = crossbeam_channel::bounded(1);
        let deadline = Instant::now() + timeout;
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || work(&sender))?;
        Ok(Self { result, deadline })
    }
}

impl<T> Deadlined<T> {
    /// Where it stands at `now`, without waiting. Real-time safe (module docs).
    pub(crate) fn poll(&self, now: Instant) -> Waited<T> {
        match self.result.try_recv() {
            Ok(done) => Waited::Done(done),
            Err(TryRecvError::Disconnected) => Waited::Lost,
            Err(TryRecvError::Empty) if now >= self.deadline => Waited::Overdue,
            Err(TryRecvError::Empty) => Waited::Pending,
        }
    }

    /// Wait for it until `until` at the latest, or its deadline if that comes first. Blocks.
    pub(crate) fn wait(&self, until: Instant) -> Waited<T> {
        let until = until.min(self.deadline);
        match self
            .result
            .recv_timeout(until.saturating_duration_since(Instant::now()))
        {
            Ok(done) => Waited::Done(done),
            Err(RecvTimeoutError::Disconnected) => Waited::Lost,
            Err(RecvTimeoutError::Timeout) => self.poll(Instant::now().max(until)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn a_call_that_comes_back_in_time_is_done() {
        let call = Deadlined::spawn("test-done", LONG, |sender| {
            let _ = sender.send(7_u32);
        })
        .expect("a thread");
        assert_eq!(call.wait(Instant::now() + LONG), Waited::Done(7));
    }

    #[test]
    fn a_call_that_never_comes_back_is_overdue_and_holds_nobody_up() {
        // The worker is held in its "call" until the test lets it go.
        let (release, held) = crossbeam_channel::bounded::<()>(1);
        let (told, back) = crossbeam_channel::bounded::<Option<u32>>(1);
        let timeout = Duration::from_millis(50);
        let started = Instant::now();
        let call = Deadlined::spawn("test-overdue", timeout, move |sender| {
            let _ = held.recv();
            // Sent after the caller gave up on it: the send fails, and the result comes back to
            // the worker, which releases it on its own thread.
            let _ = told.send(sender.send(9_u32).err().map(|failed| failed.into_inner()));
        })
        .expect("a thread");
        assert_eq!(call.poll(Instant::now()), Waited::Pending);
        // A wait ends at the deadline whatever it is asked for.
        assert_eq!(call.wait(Instant::now() + LONG), Waited::Overdue);
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(started.elapsed() >= timeout);
        assert_eq!(call.poll(Instant::now()), Waited::Overdue);
        drop(call);
        release.send(()).expect("the worker waits");
        assert_eq!(
            back.recv_timeout(LONG).expect("the worker ends"),
            Some(9),
            "nobody took the late result: the worker kept it, to release itself"
        );
    }

    #[test]
    fn a_late_result_is_still_taken_while_the_caller_holds_on() {
        let (release, held) = crossbeam_channel::bounded::<()>(1);
        let call = Deadlined::spawn("test-late", Duration::ZERO, move |sender| {
            let _ = held.recv();
            let _ = sender.send(3_u32);
        })
        .expect("a thread");
        assert_eq!(call.poll(Instant::now()), Waited::Overdue);
        release.send(()).expect("the worker waits");
        let deadline = Instant::now() + LONG;
        loop {
            match call.poll(Instant::now()) {
                Waited::Done(late) => {
                    assert_eq!(late, 3);
                    break;
                }
                Waited::Overdue => assert!(Instant::now() < deadline, "the worker never sent"),
                other => panic!("{other:?}"),
            }
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_worker_that_ends_without_a_result_is_lost() {
        let call =
            Deadlined::spawn("test-lost", LONG, |_sender: &Sender<u32>| {}).expect("a thread");
        assert_eq!(call.wait(Instant::now() + LONG), Waited::Lost);
        assert_eq!(call.poll(Instant::now()), Waited::Lost);
    }
}
