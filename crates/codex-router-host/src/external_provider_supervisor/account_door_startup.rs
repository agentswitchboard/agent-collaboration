//! Wire a profile launch to the door table and observe its process exit.
use super::{
    DispatchLease, Door, DoorBuilder, DoorTable, EndpointTopology, ManagedDoors, PoolError,
    ProfileLaunch,
};
use codex_router_antigravity_pool::DoorEpoch;
use std::sync::Arc;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

fn watch_door_exit(
    watchers: &TaskTracker,
    table: std::sync::Weak<DoorTable>,
    id: Uuid,
    epoch: DoorEpoch,
    retirement: CancellationToken,
) {
    let on_exit = move || {
        if let Some(table) = table.upgrade() {
            table.on_exit(id, epoch);
        }
    };
    // An already-exited child must be fenced before the starter can publish it.
    if retirement.is_cancelled() {
        on_exit();
    } else {
        watchers.spawn(async move {
            retirement.cancelled().await;
            on_exit();
        });
    }
}

impl ManagedDoors {
    pub(in super::super) fn install_boot(
        &self,
        door: Door,
        profile: &ProfileLaunch,
    ) -> Result<(), &'static str> {
        let EndpointTopology::MultiAccount {
            pool,
            table,
            exit_watchers,
            ..
        } = &self.topology
        else {
            return Err("external provider endpoint binding must be unique");
        };
        if !Arc::ptr_eq(&profile.pool, pool) {
            return Err("account does not belong to this provider endpoint");
        }
        let id = profile.id;
        let epoch = table
            .install_boot(id, profile.revision, door.clone())
            .map_err(|_| "invalid account slot")?;
        self.saves.register(&door);
        watch_door_exit(
            exit_watchers,
            Arc::downgrade(table),
            id,
            epoch,
            door.retirement.clone(),
        );
        Ok(())
    }

    pub(super) async fn account_door(
        &self,
        builder: DoorBuilder,
        id: Uuid,
        lease: &DispatchLease,
    ) -> Result<Door, PoolError> {
        let EndpointTopology::MultiAccount {
            pool,
            table,
            starter,
            exit_watchers,
            ..
        } = &self.topology
        else {
            return Err(PoolError::Unavailable);
        };
        let weak = Arc::downgrade(table);
        let watchers = exit_watchers.clone();
        let profile = ProfileLaunch {
            pool: pool.clone(),
            id,
            revision: lease.revision,
            starter: starter.clone(),
        };
        let identity = builder.identity.clone();
        let approvals = self.approvals.clone();
        let saves = self.saves.clone();
        table
            .ensure_door_for_revision(id, lease, move |epoch| async move {
                let started = profile.starter.start_account_door(id, epoch).await?;
                let mut binding = started(identity);
                watch_door_exit(&watchers, weak, id, epoch, binding.retirement.clone());
                binding.profile = Some(profile);
                let door = builder.build(binding.into_controller(approvals, None));
                saves.register(&door);
                Ok(door)
            })
            .await
    }
}
