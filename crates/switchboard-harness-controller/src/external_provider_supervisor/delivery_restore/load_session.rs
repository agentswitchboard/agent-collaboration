//! Keep concurrent restores on the same owner and hold the account lease through activation.
use super::{
    ExternalProviderSupervisor,
    restore_outcome::{
        ProviderSessionLoadOutcome, load_failure, load_result, owner_restore_outcome,
    },
};
use collaboration_contracts::LoadPolicy;
use collaboration_protocol::SessionRef;
use provider_session_machines::session_owner::RestorePhase;
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderSessionLoadability {
    AlreadyLoaded,
    /// The owner can load the record and rebuild its setup when requested.
    Loadable,
    UnsupportedLoad,
    MissingRecord,
    LiveElsewhere,
    Unavailable {
        reason: String,
    },
}

pub async fn load_for_delivery(
    supervisor: &ExternalProviderSupervisor,
    check: impl Future<Output = ProviderSessionLoadability>,
    target: &SessionRef,
    load_policy: LoadPolicy,
) -> ProviderSessionLoadOutcome {
    if !supervisor.has_binding(&target.endpoint) {
        return unavailable(
            "The provider runtime is not available right now. Wait a moment and try again.",
        );
    }
    use provider_session_machines::session_lifecycle_machine::SessionLifecycle;
    let is_live = supervisor
        .owner_session_snapshot(target)
        .is_some_and(|session| matches!(session.lifecycle, SessionLifecycle::Live { .. }));
    if load_policy != LoadPolicy::MayLoad || is_live {
        return load_on_its_turn(supervisor, check, target, load_policy).await;
    }
    let turn = supervisor.session_load_turn(target).await;
    let outcome = load_on_its_turn(supervisor, check, target, load_policy).await;
    // For an explicit load that came meanwhile.
    turn.end(Some(load_result(outcome.clone())));
    outcome
}

async fn load_on_its_turn(
    supervisor: &ExternalProviderSupervisor,
    check: impl Future<Output = ProviderSessionLoadability>,
    target: &SessionRef,
    load_policy: LoadPolicy,
) -> ProviderSessionLoadOutcome {
    use provider_session_machines::{
        session_lifecycle_machine::SessionLifecycle,
        session_owner::{RunAttempt, SessionOwnerReply},
    };
    if let Some(snapshot) = supervisor.owner_session_snapshot(target) {
        match snapshot.lifecycle {
            SessionLifecycle::Live { .. } => {
                return if load_policy == LoadPolicy::LoadedOnly {
                    ProviderSessionLoadOutcome::AlreadyLoaded
                } else {
                    ProviderSessionLoadOutcome::Ready
                };
            }
            SessionLifecycle::Loading {
                generation,
                attempt,
                ..
            } => {
                if load_policy == LoadPolicy::LoadedOnly {
                    return ProviderSessionLoadOutcome::NotLoaded;
                }
                let Ok(owner) = supervisor.session_owner_for(target) else {
                    return unavailable(
                        "The Router could not reach this session's owner. Retry this session.",
                    );
                };
                return match owner
                    .join_restore(
                        restore_operation_id(supervisor),
                        RunAttempt {
                            generation,
                            attempt,
                        },
                    )
                    .await
                {
                    Ok(result) => owner_restore_outcome(result),
                    Err(error) => unavailable(error.to_string()),
                };
            }
            SessionLifecycle::NotLoaded { .. } | SessionLifecycle::Closing { .. } => {}
        }
    }
    match check.await {
        ProviderSessionLoadability::AlreadyLoaded => {
            return if load_policy == LoadPolicy::LoadedOnly {
                ProviderSessionLoadOutcome::AlreadyLoaded
            } else {
                ProviderSessionLoadOutcome::Ready
            };
        }
        ProviderSessionLoadability::Loadable if load_policy == LoadPolicy::LoadedOnly => {
            return ProviderSessionLoadOutcome::NotLoaded;
        }
        ProviderSessionLoadability::Loadable => {}
        ProviderSessionLoadability::UnsupportedLoad => {
            return ProviderSessionLoadOutcome::UnsupportedLoad;
        }
        ProviderSessionLoadability::MissingRecord => {
            return ProviderSessionLoadOutcome::MissingRecord;
        }
        ProviderSessionLoadability::LiveElsewhere => {
            return ProviderSessionLoadOutcome::LiveElsewhere;
        }
        ProviderSessionLoadability::Unavailable { reason } => return unavailable(reason),
    }
    let Ok(operation) =
        collaboration_protocol::OperationId::try_from(restore_operation_id(supervisor).to_string())
    else {
        return unavailable("The Router could not identify this restore. Try again.");
    };
    let (_lease, confirm_load) = match supervisor.fence_load(target, &operation).await {
        Ok(admitted) => admitted,
        Err(failure) => return unavailable(String::from(failure.message)),
    };
    // A cold managed pool selects the pinned worker in fence_load. Verify
    // that worker before attempting a restore, while the ticket is held.
    let Some(capabilities) = supervisor.session_capabilities(target).await else {
        return unavailable(
            "The provider runtime is not available right now. Wait a moment and try again.",
        );
    };
    if !capabilities.load {
        return ProviderSessionLoadOutcome::UnsupportedLoad;
    }
    let Ok(owner) = supervisor.session_owner_for(target) else {
        return unavailable("The Router could not reach this session's owner. Retry this session.");
    };
    match owner
        .restore_for_delivery(restore_operation_id(supervisor))
        .await
    {
        Ok(settled) => match settled.reply {
            SessionOwnerReply::RestoreFinished(result) => {
                use provider_session_machines::session_owner::RestoreDisposition;
                if matches!(result.disposition, RestoreDisposition::Restored { .. })
                    && let Some(Err(error)) = confirm_load.map(|load| load())
                {
                    return unavailable(error);
                }
                owner_restore_outcome(result)
            }
            _ => {
                unavailable("The Router received an unexpected restore result. Retry this session.")
            }
        },
        Err(error) => unavailable(error.to_string()),
    }
}

pub fn restore_operation_id(supervisor: &ExternalProviderSupervisor) -> uuid::Uuid {
    let now = supervisor.clock().utc_now();
    let seconds = u64::try_from(now.timestamp()).unwrap_or_default();
    uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        seconds,
        now.timestamp_subsec_nanos(),
    ))
}

pub fn unavailable(reason: impl Into<String>) -> ProviderSessionLoadOutcome {
    load_failure(RestorePhase::Preflight, reason)
}
