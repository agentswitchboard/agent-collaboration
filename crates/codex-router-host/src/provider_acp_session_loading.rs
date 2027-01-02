//! Load a recorded provider session only after checking live peer ownership.
use crate::external_provider_supervisor::SessionQueuePlan;
use crate::{
    ExternalProviderSupervisor, LiveSessionOwnership, LiveSessionOwnershipCheck,
    ProviderSessionActivity,
};
use acp_client_runtime::acp_transport::TransportRun;
use collaboration_contracts::LoadPolicy;
use collaboration_protocol::SessionRef;
use std::sync::Arc;
pub(crate) use switchboard_harness_controller::external_provider_supervisor::load_session::ProviderSessionLoadability;
use switchboard_harness_controller::external_provider_supervisor::load_session::{
    load_for_delivery, restore_operation_id, unavailable,
};
pub(crate) use switchboard_harness_controller::external_provider_supervisor::restore_outcome::{
    ProviderSessionLoadOutcome, ProviderSessionLoadRejection, closed_restore_reason,
};
#[cfg(test)]
pub(crate) use switchboard_harness_controller::external_provider_supervisor::restore_outcome::{
    coded_load_outcome, load_failure,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SavedSessionStateReadFailed;

/// Reads a session's saved desired state through the active registrar when installed, falling
/// back to the local provider store. Shared by scheduled runs and sleeping-parent approval
/// wakes so both observe the same saved-state rule.
pub(crate) async fn saved_session_desired_state(
    supervisor: &ExternalProviderSupervisor,
    store: &Arc<Mutex<ProviderOperationStore>>,
    session_id: &str,
) -> Result<
    Option<switchboard_session_store_contracts::SessionDesiredState>,
    SavedSessionStateReadFailed,
> {
    let id = session_id
        .parse()
        .map_err(|_| SavedSessionStateReadFailed)?;
    if let Some(registrar) = supervisor.registration_slot().get() {
        return registrar
            .session_desired_state_by_id(&id)
            .await
            .map_err(|_| SavedSessionStateReadFailed);
    }
    store
        .lock()
        .await
        .session_desired_state_by_id(&id)
        .await
        .map_err(|_| SavedSessionStateReadFailed)
}

pub(crate) async fn ensure_provider_session_loaded(
    supervisor: &ExternalProviderSupervisor,
    store: &Arc<Mutex<ProviderOperationStore>>,
    ownership: &dyn LiveSessionOwnershipCheck,
    target: &SessionRef,
    load_policy: LoadPolicy,
) -> ProviderSessionLoadOutcome {
    if ProviderOperationStore::wait_for_account(store, target)
        .await
        .is_err()
    {
        return unavailable("session account state unavailable");
    }
    ensure_authorized_session_loaded(supervisor, store, ownership, target, load_policy).await
}

pub(crate) async fn ensure_authorized_session_loaded(
    supervisor: &ExternalProviderSupervisor,
    store: &Arc<Mutex<ProviderOperationStore>>,
    ownership: &dyn LiveSessionOwnershipCheck,
    target: &SessionRef,
    load_policy: LoadPolicy,
) -> ProviderSessionLoadOutcome {
    load_for_delivery(
        supervisor,
        checked_loadability(supervisor, store, ownership, target, load_policy),
        target,
        load_policy,
    )
    .await
}

async fn checked_loadability(
    supervisor: &ExternalProviderSupervisor,
    store: &Arc<Mutex<ProviderOperationStore>>,
    ownership: &dyn LiveSessionOwnershipCheck,
    target: &SessionRef,
    policy: LoadPolicy,
) -> ProviderSessionLoadability {
    let clock = supervisor.clock();
    router_clock::timeout(
        clock.as_ref(),
        std::time::Duration::from_secs(30),
        check_load_inputs(supervisor, store, ownership, target, policy),
    )
    .await
    .unwrap_or_else(|_| ProviderSessionLoadability::Unavailable {
        reason: "the Router could not read the session setup in time".to_owned(),
    })
}

pub(crate) async fn session_queue_plan(
    supervisor: &ExternalProviderSupervisor,
    store: &Arc<Mutex<ProviderOperationStore>>,
    ownership: &dyn LiveSessionOwnershipCheck,
    target: &SessionRef,
    policy: LoadPolicy,
) -> Result<SessionQueuePlan, ProviderSessionLoadOutcome> {
    use provider_session_machines::session_lifecycle_machine::{LoadAttempt, SessionLifecycle};
    if let Some(snapshot) = supervisor.owner_session_snapshot(target)
        && let Some(run) = queue_run(&snapshot, policy)
    {
        return Ok(SessionQueuePlan::OnRun(run));
    }
    if policy == LoadPolicy::LoadedOnly {
        return Err(ProviderSessionLoadOutcome::NotLoaded);
    }
    if !supervisor.has_binding(&target.endpoint) {
        return Err(unavailable("provider runtime is unavailable"));
    }
    match checked_loadability(supervisor, store, ownership, target, LoadPolicy::LoadedOnly).await {
        ProviderSessionLoadability::Loadable | ProviderSessionLoadability::AlreadyLoaded => {}
        ProviderSessionLoadability::UnsupportedLoad => {
            return Err(ProviderSessionLoadOutcome::UnsupportedLoad);
        }
        ProviderSessionLoadability::MissingRecord => {
            return Err(ProviderSessionLoadOutcome::MissingRecord);
        }
        ProviderSessionLoadability::LiveElsewhere => {
            return Err(ProviderSessionLoadOutcome::LiveElsewhere);
        }
        ProviderSessionLoadability::Unavailable { reason } => return Err(unavailable(reason)),
    }
    let owner = supervisor
        .session_owner_for(target)
        .map_err(|error| unavailable(error.to_string()))?;
    let before = owner.snapshots().borrow().clone();
    if let Some(run) = queue_run(&before, policy) {
        return Ok(SessionQueuePlan::OnRun(run));
    }
    let SessionLifecycle::NotLoaded { last } = before.lifecycle else {
        return Err(ProviderSessionLoadOutcome::NotLoaded);
    };
    let generation = last
        .number()
        .checked_add(1)
        .map(provider_session_machines::SessionGeneration::from_number)
        .ok_or_else(|| unavailable("the session has no remaining generation"))?;
    Ok(SessionQueuePlan::Restore {
        run: TransportRun {
            incarnation: before.owner.incarnation,
            generation,
        },
        attempt: LoadAttempt(restore_operation_id(supervisor)),
    })
}

fn queue_run(
    snapshot: &provider_session_machines::session_owner::SessionSnapshot,
    policy: LoadPolicy,
) -> Option<TransportRun> {
    use provider_session_machines::session_lifecycle_machine::SessionLifecycle;
    let generation = match snapshot.lifecycle {
        SessionLifecycle::Live { generation } => generation,
        SessionLifecycle::Loading { generation, .. } if policy == LoadPolicy::MayLoad => generation,
        _ => return None,
    };
    Some(TransportRun {
        incarnation: snapshot.owner.incarnation,
        generation,
    })
}

pub(crate) async fn inspect_provider_session_loadability(
    supervisor: &ExternalProviderSupervisor,
    store: &Arc<Mutex<ProviderOperationStore>>,
    ownership: &dyn LiveSessionOwnershipCheck,
    target: &SessionRef,
) -> ProviderSessionLoadability {
    check_load_inputs(supervisor, store, ownership, target, LoadPolicy::LoadedOnly).await
}

async fn check_load_inputs(
    supervisor: &ExternalProviderSupervisor,
    store: &Arc<Mutex<ProviderOperationStore>>,
    ownership: &dyn LiveSessionOwnershipCheck,
    target: &SessionRef,
    policy: LoadPolicy,
) -> ProviderSessionLoadability {
    match supervisor.owner_session_activity(target) {
        ProviderSessionActivity::Idle | ProviderSessionActivity::Running => {
            return ProviderSessionLoadability::AlreadyLoaded;
        }
        ProviderSessionActivity::NotLoaded => {}
    }
    match supervisor.session_capabilities(target).await {
        Some(capabilities) if !capabilities.load => {
            return ProviderSessionLoadability::UnsupportedLoad;
        }
        None if policy != LoadPolicy::MayLoad => {
            return unavailable_loadability("provider runtime is unavailable".to_owned());
        }
        _ => {}
    }
    match ownership.check(target).await {
        Ok(LiveSessionOwnership::NotLive) => {}
        Ok(LiveSessionOwnership::LiveWritable | LiveSessionOwnership::LiveUnsupported) => {
            return ProviderSessionLoadability::LiveElsewhere;
        }
        Err(_) => {
            return unavailable_loadability(
                "The Router could not check whether this session is open in a terminal. Try again."
                    .to_owned(),
            );
        }
    }
    match store.lock().await.session_record(target).await {
        Ok(Some(_)) => ProviderSessionLoadability::Loadable,
        Ok(None) => ProviderSessionLoadability::MissingRecord,
        Err(error) => unavailable_loadability(error.to_string()),
    }
}

fn unavailable_loadability(reason: impl Into<String>) -> ProviderSessionLoadability {
    ProviderSessionLoadability::Unavailable {
        reason: reason.into(),
    }
}

#[cfg(test)]
#[path = "provider_acp_session_loading_test.rs"]
mod tests;
