//! What a start does before any reader is served: close what an earlier run left open, and say
//! which rows it had to leave.

use switchboard_session_log::{
    SessionLogKey, SessionLogReader, SessionLogRepairReport, SessionLogStoreError,
};
use tokio::sync::watch;

use super::SessionLogWriter;

/// Opens once startup repair has closed every open turn, item and wait; until then every
/// reader is refused and every save waits (R40).
#[derive(Clone)]
pub struct RecoveryReadinessGate {
    ready: watch::Receiver<bool>,
}

impl RecoveryReadinessGate {
    #[must_use]
    pub fn is_ready(&self) -> bool {
        *self.ready.borrow()
    }

    pub async fn wait_ready(&mut self) {
        let _closed = self.ready.wait_for(|ready| *ready).await;
    }
}

impl SessionLogWriter {
    #[must_use]
    pub fn readiness(&self) -> RecoveryReadinessGate {
        RecoveryReadinessGate {
            ready: self.ready.subscribe(),
        }
    }

    /// Closes every turn, item and approval wait left open by an earlier run, once, then opens
    /// the readiness gate. Run before any session owner attaches or any reader opens.
    ///
    /// A row that cannot be read stays as it is and is logged by its id, never by its content. A
    /// session whose waiting prompts could not be paused starts no turn while this Router runs.
    pub async fn run_startup_recovery(
        &self,
    ) -> Result<SessionLogRepairReport, SessionLogStoreError> {
        let mut store = self.store.lock().await;
        let report = store.repair_open_work(self.now_ms()).await?;
        self.reader
            .get_or_try_init(|| SessionLogReader::open(&store))
            .await?;
        for left in &report.unreadable {
            tracing::warn!(
                session = left.session.as_ref().map(SessionLogKey::as_str),
                table = left.table,
                row_id = left.row_id,
                reason = left.reason,
                "left an unreadable session log row as it is"
            );
        }
        self.health_state()
            .hold_until_restart(&report.unpaused_sessions);
        self.ready.send_replace(true);
        self.may_be_current.send_replace(());
        Ok(report)
    }
}
