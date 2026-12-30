#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Shared delegate-parent lookup used by account exhaustion routing and helper turn notices.

use collaboration_protocol::{SessionRef as ProviderRef, UuidIdentity};
use std::future::Future;
use switchboard_session_store::{ProviderOperationStore, StoredDelegateParent};
use tokio::sync::Mutex;
use workspace_ids::{CentralSessionId, MachineId, SessionRef};

/// What `provider_session_records` says about a session's delegate parent.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ResolvedDelegateParent {
    Session(SessionRef),
    Human,
    None,
    SelfParent,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub(crate) enum DelegateParentReadError {
    #[error("session machine does not match this Mac")]
    MachineMismatch,
    #[error("provider operation store could not read delegate parent")]
    Store,
    #[error("stored delegate parent identifier is invalid")]
    InvalidIdentifier,
    #[error("remote delegate parent could not be resolved")]
    RemoteLookup,
}

/// Resolves the local `provider_session_records` target for `session`, returning `Ok(None)`
/// when the session has no record on this service.
pub(crate) async fn provider_session_target(
    store: &Mutex<ProviderOperationStore>,
    service_id: &UuidIdentity,
    machine: &MachineId,
    session: &SessionRef,
) -> Result<Option<ProviderRef>, DelegateParentReadError> {
    if &session.machine_id != machine {
        return Err(DelegateParentReadError::MachineMismatch);
    }
    let mut store = store.lock().await;
    let target = match store
        .session_target(&session.session_id)
        .await
        .map_err(|_| DelegateParentReadError::Store)?
    {
        Some(target) => target,
        None => {
            let Ok(central) = CentralSessionId::try_from(session.session_id.as_str().to_owned())
            else {
                return Ok(None);
            };
            let Some(target) = store
                .session_target_by_central_id(&central, machine)
                .await
                .map_err(|_| DelegateParentReadError::Store)?
            else {
                return Ok(None);
            };
            target
        }
    };
    if &target.endpoint.service_id != service_id {
        return Ok(None);
    }
    Ok(Some(target))
}

/// Resolves the delegate parent of `session` from `ProviderOperationStore::delegate_parent`.
pub(crate) async fn resolve_delegate_parent<F, E>(
    store: &Mutex<ProviderOperationStore>,
    service_id: &UuidIdentity,
    machine: &MachineId,
    session: &SessionRef,
    resolve_remote: impl FnOnce(CentralSessionId) -> F,
) -> Result<ResolvedDelegateParent, DelegateParentReadError>
where
    F: Future<Output = Result<SessionRef, E>> + Send,
{
    let Some(target) = provider_session_target(store, service_id, machine, session).await? else {
        return Ok(ResolvedDelegateParent::None);
    };
    let Some(creator) = store
        .lock()
        .await
        .delegate_parent(&target)
        .await
        .map_err(|_| DelegateParentReadError::Store)?
    else {
        return Ok(ResolvedDelegateParent::None);
    };
    let parent = match creator {
        StoredDelegateParent::Human { .. } => return Ok(ResolvedDelegateParent::Human),
        StoredDelegateParent::RemoteCentralSession(id) => resolve_remote(id)
            .await
            .map_err(|_| DelegateParentReadError::RemoteLookup)?,
        StoredDelegateParent::LocalSession(parent) => SessionRef {
            machine_id: machine.clone(),
            session_id: String::from(parent.session_id)
                .parse()
                .map_err(|_| DelegateParentReadError::InvalidIdentifier)?,
        },
    };
    if parent == *session
        || (parent.machine_id == *machine
            && parent.session_id.as_str() == String::from(target.session_id))
    {
        return Ok(ResolvedDelegateParent::SelfParent);
    }
    Ok(ResolvedDelegateParent::Session(parent))
}

/// Local-Mac delegate parent lookup paired with the helper's `provider_session_target`.
///
/// `ProviderOperationStore::delegate_parent` returns `RemoteCentralSession(central_id)` whenever
/// `parent_central_session_id` is recorded, which includes enrolled local Leads on this Mac as
/// well as remote Leads on another Mac (`provider_session_registration_store.rs`). Looking up
/// `central_id` in this Mac's `credentials.sqlite` resolves a local Lead on this Mac (`Some(row)`
/// on `machine`) and distinguishes a Lead not known on this Mac (`None` or another machine)
/// without reporting a generic lookup failure.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum LocalDelegateParentWithTarget {
    LocalSession {
        observe_target: ProviderRef,
        parent: SessionRef,
    },
    ParentNotKnownOnThisMac,
    HumanOrNoneOrSelf,
}

pub(crate) async fn resolve_local_delegate_parent_with_target(
    store: &Mutex<ProviderOperationStore>,
    service_id: &UuidIdentity,
    machine: &MachineId,
    session: &SessionRef,
    credentials: &crate::external_provider_supervisor::NoticeCredentials,
) -> Result<LocalDelegateParentWithTarget, DelegateParentReadError> {
    let Some(target) = provider_session_target(store, service_id, machine, session).await? else {
        return Ok(LocalDelegateParentWithTarget::HumanOrNoneOrSelf);
    };
    let Some(creator) = store
        .lock()
        .await
        .delegate_parent(&target)
        .await
        .map_err(|_| DelegateParentReadError::Store)?
    else {
        return Ok(LocalDelegateParentWithTarget::HumanOrNoneOrSelf);
    };
    let parent = match creator {
        StoredDelegateParent::Human { .. } => {
            return Ok(LocalDelegateParentWithTarget::HumanOrNoneOrSelf);
        }
        StoredDelegateParent::RemoteCentralSession(central) => {
            let Some(credentials_store) = credentials.get() else {
                return Err(DelegateParentReadError::RemoteLookup);
            };
            let row = credentials_store
                .lock()
                .await
                .lookup_session_credential_by_central_id(&central)
                .await
                .map_err(|_| DelegateParentReadError::Store)?;
            let Some(row) = row else {
                return Ok(LocalDelegateParentWithTarget::ParentNotKnownOnThisMac);
            };
            if &row.machine_id != machine {
                return Ok(LocalDelegateParentWithTarget::ParentNotKnownOnThisMac);
            }
            SessionRef {
                machine_id: row.machine_id,
                session_id: row.agent_session_id,
            }
        }
        StoredDelegateParent::LocalSession(parent) => SessionRef {
            machine_id: machine.clone(),
            session_id: String::from(parent.session_id)
                .parse()
                .map_err(|_| DelegateParentReadError::InvalidIdentifier)?,
        },
    };
    if parent == *session
        || (parent.machine_id == *machine
            && parent.session_id.as_str() == String::from(target.session_id.clone()))
    {
        return Ok(LocalDelegateParentWithTarget::HumanOrNoneOrSelf);
    }
    Ok(LocalDelegateParentWithTarget::LocalSession {
        observe_target: target,
        parent,
    })
}

/// Resolves a remote parent's `(machine_id, agent_session_id)` from the credentials store.
pub(crate) async fn resolve_remote_parent_from_credentials(
    credentials: &crate::external_provider_supervisor::NoticeCredentials,
    central: &CentralSessionId,
) -> Result<SessionRef, DelegateParentReadError> {
    let store = credentials
        .get()
        .ok_or(DelegateParentReadError::RemoteLookup)?;
    let row = store
        .lock()
        .await
        .lookup_session_credential_by_central_id(central)
        .await
        .map_err(|_| DelegateParentReadError::RemoteLookup)?
        .ok_or(DelegateParentReadError::RemoteLookup)?;
    Ok(SessionRef {
        machine_id: row.machine_id,
        session_id: row.agent_session_id,
    })
}
