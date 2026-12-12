//! Durable SQLite admission, live counters and archive handoff.
mod queries;
mod recovery;
mod retries;
mod sessions;
#[cfg(test)]
mod tests;
mod writer;

use crate::{model::Event, telemetry::Details};
pub use queries::{accepted_sequence, batch, open, realtime, reclaim};
pub(crate) use queries::{below_limit, has_pending_capacity, pending_count};
pub(crate) use recovery::initialize;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;
pub(crate) use writer::start_writer;

#[derive(Debug)]
pub enum Outcome {
    Stored,
    Duplicate,
    Conflict,
    Unavailable,
}

pub struct Submission {
    pub event: Event,
    pub telemetry: Details,
    pub daily_visitor: Option<Uuid>,
    pub reply: oneshot::Sender<Outcome>,
}

pub struct Ingest {
    sender: Mutex<Option<mpsc::Sender<Submission>>>,
    writable: Arc<AtomicBool>,
    writer: thread::Thread,
}

impl Ingest {
    #[cfg(test)]
    pub(crate) fn test_channel(capacity: usize) -> (Self, mpsc::Receiver<Submission>) {
        let (sender, receiver) = mpsc::channel(capacity);
        (
            Self {
                sender: Mutex::new(Some(sender)),
                writable: Arc::new(AtomicBool::new(true)),
                writer: thread::current(),
            },
            receiver,
        )
    }

    pub fn is_open(&self) -> bool {
        self.sender
            .lock()
            .is_ok_and(|sender| sender.as_ref().is_some_and(|sender| !sender.is_closed()))
    }

    pub fn is_writable(&self) -> bool {
        self.writable.load(Ordering::Acquire) && self.is_open()
    }

    /// Closes admission and releases the sender even after a poisoned lock, allowing the writer to drain.
    pub fn close(&self) {
        self.sender
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        self.writer.unpark();
    }

    pub fn queued(&self) -> usize {
        self.sender
            .lock()
            .ok()
            .and_then(|sender| {
                sender
                    .as_ref()
                    .map(|sender| sender.max_capacity() - sender.capacity())
            })
            .unwrap_or(0)
    }

    pub fn try_send(&self, submission: Submission) -> bool {
        if !self.writable.load(Ordering::Acquire) {
            crate::metrics::ingest("unavailable");
            return false;
        }
        let Ok(sender) = self.sender.lock() else {
            crate::metrics::ingest("unavailable");
            return false;
        };
        let Some(sender) = sender.as_ref() else {
            crate::metrics::ingest("unavailable");
            return false;
        };
        match sender.try_send(submission) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(_)) => {
                crate::metrics::ingest("queue_full");
                false
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                crate::metrics::ingest("unavailable");
                false
            }
        }
    }
}

fn encode(value: &impl serde::Serialize) -> rusqlite::Result<String> {
    serde_json::to_string(value)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
}
