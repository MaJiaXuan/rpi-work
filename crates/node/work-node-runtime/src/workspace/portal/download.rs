use super::{Duration, LocalError, NativeReceipt, WorkspaceError, conflict, invalid};
use std::{collections::HashMap, sync::Mutex};
use tokio::sync::{MutexGuard, Semaphore, watch};
use tokio::time::{Instant, sleep, timeout_at};
use work_node_api::api::{PortalDownloadCancel, PortalDownloadProgress as Phase};

struct Job {
    owner: String,
    phase: watch::Sender<Phase>,
}

pub(crate) struct Downloads {
    active: Mutex<HashMap<String, Job>>,
    pub(super) slots: Semaphore,
}

impl Default for Downloads {
    fn default() -> Self {
        Self {
            active: Mutex::default(),
            slots: Semaphore::new(4),
        }
    }
}

pub(super) struct Lease<'a> {
    downloads: &'a Downloads,
    id: &'a str,
    phase: watch::Sender<Phase>,
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.downloads.active.lock() {
            active.remove(self.id);
        }
    }
}

impl Lease<'_> {
    // Cancellation and the handoff to native management use the same watch lock.
    // A late transfer update must never undo cancellation or reopen an install.
    pub(super) fn report(&self, next: Phase) {
        self.phase.send_if_modified(|phase| {
            if matches!(phase, Phase::Cancelled | Phase::Installing) || *phase == next {
                return false;
            }
            *phase = next;
            true
        });
    }

    pub(super) fn is_cancelled(&self) -> bool {
        *self.phase.borrow() == Phase::Cancelled
    }

    pub(super) fn wait_for_scope(&self) {
        self.phase.send_if_modified(|phase| {
            if *phase != Phase::Installing {
                return false;
            }
            *phase = Phase::WaitingForScope;
            true
        });
    }

    pub(super) fn begin_install(&self) -> bool {
        self.phase.send_if_modified(|phase| {
            if matches!(phase, Phase::Cancelled | Phase::Installing) {
                return false;
            }
            *phase = Phase::Installing;
            true
        })
    }
}

impl Downloads {
    pub(super) fn register<'a>(
        &'a self,
        id: &'a str,
        owner: &str,
    ) -> Result<Lease<'a>, WorkspaceError> {
        if id.len() != 64 || !id.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(invalid("invalid portal download identifier"));
        }
        let mut active = self.active.lock().map_err(|_| LocalError::Poisoned)?;
        if active.len() >= 16 || active.contains_key(id) {
            return Err(conflict(
                "too many active downloads or a duplicate download identifier",
            ));
        }
        let (phase, _) = watch::channel(Phase::Queued);
        active.insert(
            id.to_owned(),
            Job {
                owner: owner.to_owned(),
                phase: phase.clone(),
            },
        );
        Ok(Lease {
            downloads: self,
            id,
            phase,
        })
    }

    pub(super) fn progress(&self, id: &str, owner: &str) -> Result<Option<Phase>, WorkspaceError> {
        let active = self.active.lock().map_err(|_| LocalError::Poisoned)?;
        Ok(active
            .get(id)
            .filter(|job| job.owner == owner)
            .map(|job| *job.phase.borrow()))
    }

    pub(super) fn cancel(
        &self,
        id: &str,
        owner: &str,
    ) -> Result<PortalDownloadCancel, WorkspaceError> {
        let active = self.active.lock().map_err(|_| LocalError::Poisoned)?;
        let Some(job) = active.get(id).filter(|job| job.owner == owner) else {
            return Ok(PortalDownloadCancel::Missing);
        };
        let mut outcome = PortalDownloadCancel::Cancelled;
        job.phase.send_if_modified(|phase| match phase {
            Phase::Cancelled => false,
            Phase::Installing => {
                outcome = PortalDownloadCancel::Installing;
                false
            }
            _ => {
                *phase = Phase::Cancelled;
                true
            }
        });
        Ok(outcome)
    }
}

pub(super) async fn cancelled(download: Option<&Lease<'_>>) {
    if let Some(download) = download {
        let _ = download
            .phase
            .subscribe()
            .wait_for(|phase| *phase == Phase::Cancelled)
            .await;
    } else {
        std::future::pending::<()>().await;
    }
}

async fn retry_lock(
    serial: &tokio::sync::Mutex<()>,
    delay: Duration,
    deadline: Instant,
) -> Option<MutexGuard<'_, ()>> {
    timeout_at(deadline, async {
        sleep(delay).await;
        serial.lock().await
    })
    .await
    .ok()
    // A ready lock can win the timeout on the same poll.
    .filter(|_| Instant::now() < deadline)
}

// Only the explicit pre-write lease conflict can be retried. A missing receipt,
// an interrupted write or an unknown native outcome must never be replayed.
pub(super) async fn install_when_ready<Fut>(
    serial: &tokio::sync::Mutex<()>,
    download: Option<&Lease<'_>>,
    mut run: impl FnMut() -> Fut,
) -> Result<Option<NativeReceipt>, WorkspaceError>
where
    Fut: Future<Output = Result<NativeReceipt, WorkspaceError>>,
{
    const MAX_WAIT: Duration = Duration::from_secs(120);
    let mut delay = Duration::from_secs(2);
    let mut deadline = None;
    let mut released = Vec::new();
    let mut guard = tokio::select! {
        biased;
        () = cancelled(download) => return Ok(None),
        guard = serial.lock() => guard,
    };
    if download.is_some_and(|job| !job.begin_install()) {
        return Ok(None);
    }
    let mut native = loop {
        let result = run().await;
        drop(guard);
        let native = match result {
            Ok(native) => native,
            Err(error) if released.is_empty() => return Err(error),
            Err(_) => {
                break NativeReceipt {
                    success: false,
                    observation: serde_json::json!({"data":{"outcome":"unconfirmed"}}),
                    diagnostics: String::new(),
                };
            }
        };
        if let Some(ids) = native.observation["releasedSessions"].as_array() {
            released.extend(ids.iter().cloned());
        }
        let Some(job) = download else { break native };
        if native.success || native.observation["data"]["outcome"] != "inUse" {
            break native;
        }
        let until = *deadline.get_or_insert_with(|| Instant::now() + MAX_WAIT);
        if Instant::now() >= until {
            break native;
        }
        // Release the serializer during backoff. Never time out a native write.
        job.wait_for_scope();
        tokio::select! {
            biased;
            () = cancelled(download) => {},
            lock = retry_lock(serial, delay, until) => {
                let Some(lock) = lock else { break native };
                if job.begin_install() {
                    guard = lock;
                    delay = (delay * 2).min(Duration::from_secs(10));
                    continue;
                }
            },
        }
        // A bare cancellation would hide the sessions the client must rebind.
        if released.is_empty() {
            return Ok(None);
        }
        break NativeReceipt {
            success: false,
            observation: serde_json::json!({"data":{"outcome":"cancelled"}}),
            diagnostics: "Portal download cancelled".into(),
        };
    };
    if !released.is_empty() {
        native.observation["releasedSessions"] = released.into();
    }
    Ok(Some(native))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancellation_is_scoped_and_cannot_interrupt_an_install() {
        let downloads = Downloads::default();
        let first_id = "0".repeat(64);
        let second_id = "1".repeat(64);
        let first = downloads.register(&first_id, "desktop-a").unwrap();
        let second = downloads.register(&second_id, "desktop-b").unwrap();
        first.report(Phase::Downloading);
        assert_eq!(downloads.progress(&first_id, "desktop-b").unwrap(), None);
        assert_eq!(
            downloads.progress(&first_id, "desktop-a").unwrap(),
            Some(Phase::Downloading)
        );
        assert_eq!(
            downloads.cancel(&first_id, "desktop-b").unwrap(),
            PortalDownloadCancel::Missing
        );
        assert_eq!(
            downloads.cancel(&first_id, "desktop-a").unwrap(),
            PortalDownloadCancel::Cancelled
        );
        first.report(Phase::Verifying);
        assert_eq!(
            downloads.progress(&first_id, "desktop-a").unwrap(),
            Some(Phase::Cancelled)
        );
        cancelled(Some(&first)).await;
        assert!(!first.begin_install());
        assert!(second.begin_install());
        assert_eq!(
            downloads.cancel(&second_id, "desktop-b").unwrap(),
            PortalDownloadCancel::Installing
        );
        drop(first);
        assert_eq!(downloads.progress(&first_id, "desktop-a").unwrap(), None);
        assert_eq!(
            downloads.cancel(&first_id, "desktop-a").unwrap(),
            PortalDownloadCancel::Missing
        );
    }

    fn receipt(outcome: &str) -> NativeReceipt {
        NativeReceipt {
            success: outcome == "installed",
            observation: serde_json::json!({"data":{"outcome":outcome}}),
            diagnostics: String::new(),
        }
    }

    #[tokio::test]
    async fn scope_wait_does_not_block_other_installs_and_is_cancellable() {
        let downloads = Downloads::default();
        let id = "a".repeat(64);
        let job = downloads.register(&id, "a").unwrap();
        let gate = tokio::sync::Mutex::new(());
        let mut calls = 0;
        let install = install_when_ready(&gate, Some(&job), || {
            calls += 1;
            std::future::ready(Ok(receipt("inUse")))
        });
        let cancel = async {
            assert_eq!(
                downloads.progress(&id, "a").unwrap(),
                Some(Phase::WaitingForScope)
            );
            assert!(gate.try_lock().is_ok());
            assert_eq!(
                downloads.cancel(&id, "a").unwrap(),
                PortalDownloadCancel::Cancelled
            );
        };
        let (result, ()) = tokio::join!(biased; install, cancel);
        assert!(result.unwrap().is_none());
        assert_eq!(calls, 1);
    }

    #[tokio::test]
    async fn cancelling_scope_wait_preserves_released_sessions() {
        let downloads = Downloads::default();
        let id = "a".repeat(64);
        let job = downloads.register(&id, "a").unwrap();
        let gate = tokio::sync::Mutex::new(());
        let mut busy = receipt("inUse");
        busy.observation["releasedSessions"] = serde_json::json!(["old"]);
        let mut once = Some(busy);
        let install = install_when_ready(&gate, Some(&job), || {
            std::future::ready(Ok(once.take().expect("cancelled retry")))
        });
        let cancel = async { downloads.cancel(&id, "a").unwrap() };
        let (result, outcome) = tokio::join!(biased; install, cancel);
        assert_eq!(outcome, PortalDownloadCancel::Cancelled);
        let result = result.unwrap().unwrap();
        assert!(!result.success);
        assert_eq!(result.observation["data"]["outcome"], "cancelled");
        assert_eq!(result.observation["releasedSessions"][0], "old");
    }

    #[tokio::test]
    async fn retry_deadline_includes_backoff_and_waiting_for_the_serializer() {
        let gate = tokio::sync::Mutex::new(());
        let guard = gate.lock().await;
        let deadline = Instant::now() + Duration::from_millis(20);
        let lock = tokio::time::timeout(
            Duration::from_secs(1),
            retry_lock(&gate, Duration::ZERO, deadline),
        )
        .await
        .expect("retry must stop while the serializer is locked");
        assert!(lock.is_none());
        assert!(Instant::now() >= deadline);
        drop(guard);
        assert!(retry_lock(&gate, Duration::ZERO, deadline).await.is_none());
        assert!(
            retry_lock(
                &gate,
                Duration::from_millis(50),
                Instant::now() + Duration::from_millis(10)
            )
            .await
            .is_none()
        );
    }

    #[tokio::test]
    async fn retry_error_preserves_released_sessions_without_replay() {
        let downloads = Downloads::default();
        let id = "a".repeat(64);
        let job = downloads.register(&id, "a").unwrap();
        let gate = tokio::sync::Mutex::new(());
        let mut busy = receipt("inUse");
        busy.observation["releasedSessions"] = serde_json::json!(["old"]);
        let mut results = [Ok(busy), Err(conflict("retry failed"))].into_iter();
        let result = install_when_ready(&gate, Some(&job), || {
            std::future::ready(results.next().expect("unsafe replay"))
        })
        .await
        .unwrap()
        .unwrap();
        assert!(!result.success);
        assert_eq!(result.observation["data"]["outcome"], "unconfirmed");
        assert_eq!(result.observation["releasedSessions"][0], "old");
    }

    #[tokio::test]
    async fn retry_only_on_explicit_busy_and_preserve_released_sessions() {
        let downloads = Downloads::default();
        let id = "a".repeat(64);
        let job = downloads.register(&id, "a").unwrap();
        let gate = tokio::sync::Mutex::new(());
        let mut busy = receipt("inUse");
        busy.observation["releasedSessions"] = serde_json::json!(["old"]);
        let mut results = [busy, receipt("installed")].into_iter();
        let result = install_when_ready(&gate, Some(&job), || {
            std::future::ready(Ok(results.next().unwrap()))
        })
        .await
        .unwrap()
        .unwrap();
        assert!(result.success);
        assert_eq!(result.observation["releasedSessions"][0], "old");
        for outcome in ["unconfirmed", "failed"] {
            let id = "b".repeat(64);
            let job = downloads.register(&id, "a").unwrap();
            let mut once = Some(receipt(outcome));
            let result = install_when_ready(&gate, Some(&job), || {
                std::future::ready(Ok(once.take().expect("unsafe replay")))
            })
            .await
            .unwrap()
            .unwrap();
            assert_eq!(result.observation["data"]["outcome"], outcome);
        }
    }
}
