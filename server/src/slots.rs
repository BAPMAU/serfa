//! Limits on the blocking work that takes much memory: how many run at
//! once, whoever asks (`docs/contract-v9.md`, "Work at once").

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Semaphore;

use crate::error::{ApiError, Code};

/// How many answers serfa reads, validates and stores at once.
pub const MAX_VALIDATIONS: usize = 4;

/// How many pages serfa analyzes and stores at once. Apart from the answers:
/// a page costs more, and only the account sends one, so the links must not
/// take its turn.
pub const MAX_ANALYSES: usize = 2;

/// How long a request waits for its turn before `server_busy`.
pub const MAX_WAIT: Duration = Duration::from_secs(10);

/// The turns of one kind of work.
#[derive(Clone)]
pub struct Slots {
    free: Arc<Semaphore>,
    wait: Duration,
}

impl Slots {
    /// `at_once` turns, each waited for at most `wait`.
    pub fn new(at_once: usize, wait: Duration) -> Self {
        Self {
            free: Arc::new(Semaphore::new(at_once)),
            wait,
        }
    }

    /// Runs `work` off the async runtime once a turn is free, in the order
    /// asked. The work holds the turn, not the request: when the client
    /// leaves, the work goes on, and still counts.
    pub async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, ApiError> {
        let turn = tokio::time::timeout(self.wait, self.free.clone().acquire_owned()).await;
        // The other error is a closed semaphore: nothing closes it.
        let Ok(Ok(turn)) = turn else {
            return Err(ApiError::new(
                Code::ServerBusy,
                "serfa is busy with other answers or pages: send yours again in a moment",
            ));
        };
        tokio::task::spawn_blocking(move || {
            let done = work();
            drop(turn);
            done
        })
        .await
        .unwrap_or_else(|e| Err(ApiError::internal(format!("use case failed: {e}"))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, Sender, channel};

    const SOON: Duration = Duration::from_secs(30);

    /// Work that says it started, then lasts until told to end.
    fn held() -> (
        impl FnOnce() -> Result<(), ApiError> + Send,
        Receiver<()>,
        Sender<()>,
    ) {
        let (started, has_started) = channel();
        let (end, ended) = channel();
        let work = move || {
            started.send(()).unwrap();
            ended.recv_timeout(SOON).unwrap();
            Ok(())
        };
        (work, has_started, end)
    }

    /// Whether a turn is free now.
    async fn is_free(slots: &Slots) -> bool {
        let now = Slots {
            wait: Duration::ZERO,
            ..slots.clone()
        };
        match now.run(|| Ok(())).await {
            Ok(()) => true,
            Err(e) => {
                assert_eq!(e.code, Code::ServerBusy);
                false
            }
        }
    }

    /// The work holds its turn to its end, even once its request is gone; the
    /// next one waits for it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_turn_lasts_as_long_as_the_work() {
        let slots = Slots::new(1, SOON);
        assert!(is_free(&slots).await);
        let (work, started, end) = held();
        let request = tokio::spawn({
            let slots = slots.clone();
            async move { slots.run(work).await }
        });
        started.recv_timeout(SOON).unwrap();
        request.abort();
        assert!(!is_free(&slots).await, "freed with the request");
        let next = tokio::spawn({
            let slots = slots.clone();
            async move { slots.run(|| Ok("done")).await }
        });
        end.send(()).unwrap();
        let next = tokio::time::timeout(SOON, next).await.unwrap().unwrap();
        assert_eq!(next.unwrap(), "done");
    }

    /// A panic is an internal error, and gives the turn back.
    #[tokio::test]
    async fn a_panic_gives_the_turn_back() {
        let slots = Slots::new(1, SOON);
        let failed = slots.run::<()>(|| panic!("boom")).await.unwrap_err();
        assert_eq!(failed.code, Code::Internal);
        assert!(is_free(&slots).await);
    }
}
