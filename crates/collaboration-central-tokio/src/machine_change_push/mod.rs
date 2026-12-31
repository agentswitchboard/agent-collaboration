//! Each socket owns its own deadline. Slow replies never serialize fan-out.
use super::workspace_approval_delivery::ApprovalDeadlineTasks;
use crate::machine_push_registry::MachinePushRegistry;
use collaboration_central_core::CommittedMachineChangeNotice;
use router_clock::RuntimeClock;
use std::sync::Arc;

impl ApprovalDeadlineTasks {
    pub(super) fn machine_change_observer(
        &self,
        registry: MachinePushRegistry,
        clock: Arc<dyn RuntimeClock>,
    ) -> Arc<dyn Fn(CommittedMachineChangeNotice) + Send + Sync> {
        let tasks = self.clone();
        Arc::new(move |notice| {
            for pending in
                registry.queue_machine_change_notice(notice.target, notice.topic, clock.as_ref())
            {
                let clock = clock.clone();
                tasks.schedule(Box::pin(async move {
                    let _ = pending.wait(clock.as_ref()).await;
                }));
            }
        })
    }
}
