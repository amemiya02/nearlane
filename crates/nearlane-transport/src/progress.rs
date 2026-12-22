//! Progress, cancellation and stall detection shared by both directions.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use nearlane_proto::cancel_reason;
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    WaitingForApproval,
    Transferring,
    /// All data has arrived and is being made durable.
    Finishing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TransferProgress {
    pub phase: Phase,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub entries_done: u64,
    pub entries_total: u64,
    /// Over the last few seconds, not the whole transfer.
    pub bytes_per_sec: u64,
}

pub(crate) struct Reporter<'a> {
    out: &'a watch::Sender<TransferProgress>,
    current: TransferProgress,
    meter: RateMeter,
}

impl<'a> Reporter<'a> {
    pub fn new(out: &'a watch::Sender<TransferProgress>, bytes_total: u64, entries_total: u64) -> Self {
        let current = TransferProgress { bytes_total, entries_total, ..Default::default() };
        out.send_replace(current);
        Self { out, current, meter: RateMeter::default() }
    }

    pub fn update(&mut self, phase: Phase, bytes_done: u64, entries_done: u64) {
        self.current.phase = phase;
        self.current.bytes_done = bytes_done.min(self.current.bytes_total);
        self.current.entries_done = entries_done.min(self.current.entries_total);
        self.current.bytes_per_sec = self.meter.rate(Instant::now(), bytes_done);
        self.out.send_replace(self.current);
    }
}

#[derive(Default)]
struct RateMeter {
    samples: VecDeque<(Instant, u64)>,
}

impl RateMeter {
    const WINDOW: Duration = Duration::from_secs(3);

    fn rate(&mut self, now: Instant, bytes: u64) -> u64 {
        self.samples.push_back((now, bytes));
        while self.samples.len() > 2 && now - self.samples[1].0 >= Self::WINDOW {
            self.samples.pop_front();
        }
        let (start, before) = self.samples[0];
        let elapsed = (now - start).as_secs_f64();
        // Shorter spans only measure how bursty the first units are.
        if elapsed < 0.1 { 0 } else { (bytes.saturating_sub(before) as f64 / elapsed) as u64 }
    }
}

/// A linked handle to stop a transfer and the signal that transfer watches.
pub fn cancellation() -> (CancelHandle, CancelSignal) {
    let (tx, rx) = watch::channel(None);
    (CancelHandle(Arc::new(tx)), CancelSignal(rx))
}

#[derive(Clone)]
pub struct CancelHandle(Arc<watch::Sender<Option<u16>>>);

impl CancelHandle {
    /// Stop the transfer, telling the peer why. The first reason counts, but the user has the last
    /// word.
    pub fn cancel(&self, reason: u16) {
        self.0.send_if_modified(|current| {
            let counts = current.is_none() || reason == cancel_reason::USER_CANCELLED;
            counts && current.replace(reason) != Some(reason)
        });
    }

    pub fn reason(&self) -> Option<u16> {
        *self.0.borrow()
    }
}

#[derive(Clone)]
pub struct CancelSignal(watch::Receiver<Option<u16>>);

impl CancelSignal {
    /// Resolves with the reason once cancelled; never resolves if every handle is dropped.
    pub async fn cancelled(&self) -> u16 {
        let mut signal = self.0.clone();
        let reason = signal.wait_for(Option::is_some).await.ok().and_then(|reason| *reason);
        match reason {
            Some(reason) => reason,
            None => std::future::pending().await,
        }
    }
}

/// When bytes last moved. Lets a slow transfer run for as long as it needs while a dead one fails.
#[derive(Clone)]
pub(crate) struct Activity {
    start: Instant,
    last_ms: Arc<AtomicU64>,
}

impl Activity {
    pub fn new() -> Self {
        Self { start: Instant::now(), last_ms: Arc::default() }
    }

    pub fn touch(&self) {
        self.last_ms.store(self.start.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    /// Resolves once nothing has moved for `limit`.
    pub async fn idle_for(&self, limit: Duration) {
        loop {
            let last = Duration::from_millis(self.last_ms.load(Ordering::Relaxed));
            let idle = self.start.elapsed().saturating_sub(last);
            if idle >= limit {
                return;
            }
            tokio::time::sleep(limit - idle).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_follows_recent_throughput_not_the_average() {
        let start = Instant::now();
        let mut meter = RateMeter::default();
        let mut bytes = 0;
        let mut rate = 0;
        for tick in 0..100 {
            // 10 seconds at 100 MB/s, then the link degrades to 1 MB/s.
            bytes += if tick < 50 { 20_000_000 } else { 200_000 };
            rate = meter.rate(start + Duration::from_millis(200 * tick), bytes);
        }
        assert!((900_000..1_100_000).contains(&rate), "{rate}");
    }

    #[tokio::test]
    async fn the_user_overrides_other_reasons_and_dropped_handles_never_cancel() {
        use cancel_reason::{PROCESS_EXIT, SUPERSEDED, USER_CANCELLED};
        let (handle, signal) = cancellation();
        for (reason, counts) in [
            (SUPERSEDED, SUPERSEDED),
            (PROCESS_EXIT, SUPERSEDED),
            (USER_CANCELLED, USER_CANCELLED),
            (SUPERSEDED, USER_CANCELLED),
        ] {
            handle.cancel(reason);
            assert_eq!(signal.cancelled().await, counts);
        }

        let (handle, signal) = cancellation();
        drop(handle);
        let waited = tokio::time::timeout(Duration::from_millis(20), signal.cancelled()).await;
        assert!(waited.is_err());
    }
}
