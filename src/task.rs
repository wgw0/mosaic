//! Work done away from the window, so it never freezes.

use eframe::egui::Context;
use std::sync::mpsc;
use std::task::Poll;
use std::thread::JoinHandle;

pub struct Task<T> {
    result: mpsc::Receiver<T>,
    worker: JoinHandle<()>,
}

/// Wakes the window when dropped, even if the work panicked.
struct Wake(Context);

impl Drop for Wake {
    fn drop(&mut self) {
        self.0.request_repaint();
    }
}

impl<T: Send + 'static> Task<T> {
    pub fn start(ctx: &Context, work: impl FnOnce() -> T + Send + 'static) -> Task<T> {
        let (send, result) = mpsc::channel();
        let wake = Wake(ctx.clone());
        let worker = std::thread::spawn(move || {
            // Dropped in reverse order: the result is in place before the wake-up.
            let _wake = wake;
            let send = send;
            let _ = send.send(work());
        });
        Task { result, worker }
    }

    /// Ready once, with None if the work crashed.
    pub fn poll(&self) -> Poll<Option<T>> {
        match self.result.try_recv() {
            Ok(result) => Poll::Ready(Some(result)),
            Err(mpsc::TryRecvError::Disconnected) => Poll::Ready(None),
            Err(mpsc::TryRecvError::Empty) => Poll::Pending,
        }
    }

    /// Waits for the work to end and throws its result away.
    pub fn abandon(self) {
        let _ = self.worker.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crash_is_reported_not_waited_for() {
        let task: Task<()> = Task::start(&Context::default(), || panic!("on purpose"));
        loop {
            match task.poll() {
                Poll::Pending => std::thread::yield_now(),
                Poll::Ready(result) => return assert!(result.is_none()),
            }
        }
    }
}
