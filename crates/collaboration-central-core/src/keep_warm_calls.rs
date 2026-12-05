#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Applies prompt-cache keep-warm commands inside the organization's lent transaction.
//!
//! Every `Set` / `Clear` verifies that the referenced workspace, machine, or session
//! belongs to this organization's authoritative tables, and every `ResolveEffective`
//! derives `(organization, workspace, machine, harness)` directly from
//! `actor_machine_sessions` instead of trusting caller-supplied tuple fields.
use crate::s4a_wake_composition::EngineIds;
use central_engine_model::{Context, EngineTime};
use central_link_protocol::keep_warm_rpc::{
    CentralSessionId, EffectiveKeepWarmView, HarnessKind, KEEP_WARM_DEFAULT_PAGE_SIZE,
    KeepWarmAnswer, KeepWarmCommandReply, KeepWarmOperation, KeepWarmOverrideKeyWire,
    KeepWarmOverrideView, KeepWarmPolicyWire, KeepWarmRefusalCode, KeepWarmResult,
    KeepWarmScopeWire, KeepWarmSourceWire, KeepWarmSubjectView, MachineId,
};
use central_storage::StoreFailure;
use fleet_lent_transaction::OrganizationTransaction;
use fleet_runtime_ports::{IdSource, workspace_decode_error::corrupt};
use fleet_wakes::{
    EffectiveKeepWarm, KeepWarmCadence, KeepWarmCadenceRefusal, KeepWarmChange, KeepWarmCleared,
    KeepWarmOverride, KeepWarmOverrideKey, KeepWarmPageSize, KeepWarmPolicy, KeepWarmScope,
    KeepWarmService, KeepWarmServiceError, KeepWarmSource, KeepWarmSubject,
};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query::query, row::Row, types::Type,
};

/// Executes one keep-warm operation authorized by a verified live session caller.
pub async fn apply_keep_warm_command<T: OrganizationTransaction>(
    tx: &mut T,
    operation: KeepWarmOperation,
    now: EngineTime,
    ids: &dyn IdSource,
) -> Result<KeepWarmCommandReply, StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<i64>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    match operation {
        KeepWarmOperation::Set {
            scope,
            harness,
            policy,
        } => {
            let policy = match domain_policy(policy) {
                Ok(policy) => policy,
                Err(refusal) => return Ok(cadence_refusal(refusal)),
            };
            if harness == HarnessKind::Antigravity && matches!(policy, KeepWarmPolicy::Enabled(_)) {
                return Ok(refused(
                    KeepWarmRefusalCode::InvalidCadence,
                    "prompt-cache keep-warm cannot be enabled for antigravity",
                ));
            }
            let domain = domain_scope(scope);
            if let Some(refusal) = verify_scope_membership(tx, &domain).await? {
                return Ok(refusal);
            }
            let mut service = KeepWarmService::in_transaction(tx);
            let mut engine_ids = EngineIds(ids);
            let mut context = Context {
                now,
                ids: &mut engine_ids,
            };
            match service
                .set_override(
                    KeepWarmChange {
                        scope: domain,
                        harness,
                        policy,
                    },
                    &mut context,
                )
                .await
            {
                Ok(row) => Ok(answered(KeepWarmAnswer::Set {
                    override_row: wire_override(row),
                })),
                Err(error) => map_service_error(error),
            }
        }
        KeepWarmOperation::Clear { scope, harness } => {
            let domain = domain_scope(scope);
            if let Some(refusal) = verify_scope_membership(tx, &domain).await? {
                return Ok(refusal);
            }
            let mut service = KeepWarmService::in_transaction(tx);
            match service.clear_override(&domain, &harness).await {
                Ok(cleared) => Ok(answered(KeepWarmAnswer::Cleared {
                    cleared: matches!(cleared, KeepWarmCleared::Cleared),
                })),
                Err(error) => map_service_error(error),
            }
        }
        KeepWarmOperation::List { after, limit } => {
            let size =
                match KeepWarmPageSize::try_from(limit.unwrap_or(KEEP_WARM_DEFAULT_PAGE_SIZE)) {
                    Ok(size) => size,
                    Err(error) => return map_service_error(error),
                };
            let after = after.map(|key| KeepWarmOverrideKey {
                scope: domain_scope(key.scope),
                harness: key.harness,
            });
            let mut service = KeepWarmService::in_transaction(tx);
            match service.list_overrides(after.as_ref(), size).await {
                Ok(page) => Ok(answered(KeepWarmAnswer::Listed {
                    overrides: page.overrides.into_iter().map(wire_override).collect(),
                    next: page.next.map(|key| KeepWarmOverrideKeyWire {
                        scope: wire_scope(key.scope),
                        harness: key.harness,
                    }),
                })),
                Err(error) => map_service_error(error),
            }
        }
        KeepWarmOperation::ResolveEffective { session_id } => {
            resolve_effective_for_session(tx, session_id, None).await
        }
    }
}

/// Executes a read-only keep-warm effective lookup for a session registered on `machine_id`.
pub async fn apply_keep_warm_for_registered_session<T: OrganizationTransaction>(
    tx: &mut T,
    machine_id: &MachineId,
    session_id: CentralSessionId,
) -> Result<KeepWarmCommandReply, StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<i64>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    resolve_effective_for_session(tx, session_id, Some(machine_id)).await
}

async fn resolve_effective_for_session<T: OrganizationTransaction>(
    tx: &mut T,
    session_id: CentralSessionId,
    required_active_machine: Option<&MachineId>,
) -> Result<KeepWarmCommandReply, StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<i64>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let row = query(
        "SELECT workspace_id, current_machine_id, agent_program, session_state \
         FROM actor_machine_sessions WHERE central_session_id = ?",
    )
    .bind(session_id.as_str().to_owned())
    .fetch_optional(tx.executor())
    .await
    .map_err(|_| StoreFailure::Unavailable)?;
    let Some(row) = row else {
        return Ok(scope_not_found(
            "keep-warm session does not exist in this organization",
        ));
    };
    let workspace_text: String = row
        .try_get("workspace_id")
        .map_err(|_| corrupt("actor_machine_sessions.workspace_id"))?;
    let machine_text: String = row
        .try_get("current_machine_id")
        .map_err(|_| corrupt("actor_machine_sessions.current_machine_id"))?;
    let harness_text: String = row
        .try_get("agent_program")
        .map_err(|_| corrupt("actor_machine_sessions.agent_program"))?;
    let state_text: String = row
        .try_get("session_state")
        .map_err(|_| corrupt("actor_machine_sessions.session_state"))?;
    let workspace = workspace_text
        .parse()
        .map_err(|_| corrupt("actor_machine_sessions.workspace_id"))?;
    let machine: MachineId = machine_text
        .parse()
        .map_err(|_| corrupt("actor_machine_sessions.machine_id"))?;
    let harness = decode_harness(&harness_text)?;
    if let Some(expected_machine) = required_active_machine
        && (machine != *expected_machine || state_text != "active")
    {
        return Ok(scope_not_found(
            "keep-warm session is not active on this machine",
        ));
    }
    let subject = KeepWarmSubject {
        organization: tx.organization_id().clone(),
        workspace,
        machine,
        session: session_id,
        harness,
    };
    let mut service = KeepWarmService::in_transaction(tx);
    match service.resolve_effective(&subject).await {
        Ok(effective) => Ok(answered(KeepWarmAnswer::Effective {
            effective: wire_effective(&subject, effective),
        })),
        Err(error) => map_service_error(error),
    }
}

async fn verify_scope_membership<T: OrganizationTransaction>(
    tx: &mut T,
    scope: &KeepWarmScope,
) -> Result<Option<KeepWarmCommandReply>, StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let (sql, id, missing_message) = match scope {
        KeepWarmScope::Organization(organization) => {
            if organization != tx.organization_id() {
                return Ok(Some(refused(
                    KeepWarmRefusalCode::WrongOrganization,
                    "keep-warm scope belongs to a different organization",
                )));
            }
            return Ok(None);
        }
        KeepWarmScope::Workspace(workspace) => (
            "SELECT 1 FROM directory_workspaces WHERE workspace_id = ?",
            workspace.as_str().to_owned(),
            "keep-warm workspace does not exist in this organization",
        ),
        KeepWarmScope::Machine(machine) => (
            "SELECT 1 FROM login_machines WHERE machine_id = ?",
            machine.as_str().to_owned(),
            "keep-warm machine does not exist in this organization",
        ),
        KeepWarmScope::Session(session) => (
            "SELECT 1 FROM actor_machine_sessions WHERE central_session_id = ?",
            session.as_str().to_owned(),
            "keep-warm session does not exist in this organization",
        ),
    };
    let present = query(sql)
        .bind(id)
        .fetch_optional(tx.executor())
        .await
        .map_err(|_| StoreFailure::Unavailable)?;
    Ok(if present.is_some() {
        None
    } else {
        Some(scope_not_found(missing_message))
    })
}

fn decode_harness(value: &str) -> Result<HarnessKind, StoreFailure> {
    match value {
        "claude" => Ok(HarnessKind::Claude),
        "codex" => Ok(HarnessKind::Codex),
        "cursor" => Ok(HarnessKind::Cursor),
        "antigravity" => Ok(HarnessKind::Antigravity),
        _ => Err(corrupt("actor_machine_sessions.agent_program")),
    }
}

fn answered(answer: KeepWarmAnswer) -> KeepWarmCommandReply {
    KeepWarmCommandReply {
        result: KeepWarmResult::Answered { answer },
    }
}

fn refused(code: KeepWarmRefusalCode, message: &str) -> KeepWarmCommandReply {
    KeepWarmCommandReply {
        result: KeepWarmResult::Refused {
            code,
            message: message.to_owned(),
        },
    }
}

fn scope_not_found(message: &str) -> KeepWarmCommandReply {
    refused(KeepWarmRefusalCode::ScopeNotFound, message)
}

fn map_service_error(error: KeepWarmServiceError) -> Result<KeepWarmCommandReply, StoreFailure> {
    let (code, message) = match error {
        KeepWarmServiceError::Store(failure) => return Err(failure),
        KeepWarmServiceError::WrongOrganization => (
            KeepWarmRefusalCode::WrongOrganization,
            "keep-warm scope belongs to a different organization",
        ),
        KeepWarmServiceError::InvalidIdentifier => (
            KeepWarmRefusalCode::InvalidIdentifier,
            "keep-warm override id must be a canonical UUIDv7",
        ),
        KeepWarmServiceError::InvalidPageSize => (
            KeepWarmRefusalCode::InvalidPageSize,
            "keep-warm list limit must be between 1 and 100",
        ),
        KeepWarmServiceError::TimeOutOfRange => (
            KeepWarmRefusalCode::TimeOutOfRange,
            "Central clock time is outside the supported storage range",
        ),
    };
    Ok(refused(code, message))
}

fn cadence_refusal(refusal: KeepWarmCadenceRefusal) -> KeepWarmCommandReply {
    let message = match refusal {
        KeepWarmCadenceRefusal::EveryMinutesOutOfRange => {
            "keep-warm every_minutes must be between 1 and 1440"
        }
        KeepWarmCadenceRefusal::ForHoursOutOfRange => {
            "keep-warm for_hours must be between 1 and 168"
        }
    };
    refused(KeepWarmRefusalCode::InvalidCadence, message)
}

fn domain_scope(scope: KeepWarmScopeWire) -> KeepWarmScope {
    match scope {
        KeepWarmScopeWire::Org { id } => KeepWarmScope::Organization(id),
        KeepWarmScopeWire::Workspace { id } => KeepWarmScope::Workspace(id),
        KeepWarmScopeWire::Machine { id } => KeepWarmScope::Machine(id),
        KeepWarmScopeWire::Session { id } => KeepWarmScope::Session(id),
    }
}

fn wire_scope(scope: KeepWarmScope) -> KeepWarmScopeWire {
    match scope {
        KeepWarmScope::Organization(id) => KeepWarmScopeWire::Org { id },
        KeepWarmScope::Workspace(id) => KeepWarmScopeWire::Workspace { id },
        KeepWarmScope::Machine(id) => KeepWarmScopeWire::Machine { id },
        KeepWarmScope::Session(id) => KeepWarmScopeWire::Session { id },
    }
}

fn domain_policy(policy: KeepWarmPolicyWire) -> Result<KeepWarmPolicy, KeepWarmCadenceRefusal> {
    match policy {
        KeepWarmPolicyWire::Disabled {} => Ok(KeepWarmPolicy::Disabled),
        KeepWarmPolicyWire::Enabled {
            every_minutes,
            for_hours,
        } => KeepWarmCadence::new(every_minutes, for_hours).map(KeepWarmPolicy::Enabled),
    }
}

fn wire_policy(policy: KeepWarmPolicy) -> KeepWarmPolicyWire {
    match policy {
        KeepWarmPolicy::Disabled => KeepWarmPolicyWire::Disabled {},
        KeepWarmPolicy::Enabled(cadence) => KeepWarmPolicyWire::Enabled {
            every_minutes: cadence.every_minutes(),
            for_hours: cadence.for_hours(),
        },
    }
}

fn wire_override(row: KeepWarmOverride) -> KeepWarmOverrideView {
    KeepWarmOverrideView {
        override_id: row.override_id.as_str().to_owned(),
        scope: wire_scope(row.scope),
        harness: row.harness,
        policy: wire_policy(row.policy),
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn wire_effective(
    subject: &KeepWarmSubject,
    effective: EffectiveKeepWarm,
) -> EffectiveKeepWarmView {
    let source = match effective.source {
        KeepWarmSource::CompiledDefault => KeepWarmSourceWire::CompiledDefault {},
        KeepWarmSource::Override { scope, override_id } => KeepWarmSourceWire::Override {
            scope: wire_scope(scope),
            override_id: override_id.as_str().to_owned(),
        },
    };
    EffectiveKeepWarmView {
        subject: KeepWarmSubjectView {
            organization_id: subject.organization.clone(),
            workspace_id: subject.workspace.clone(),
            machine_id: subject.machine.clone(),
            session_id: subject.session.clone(),
            harness: subject.harness.clone(),
        },
        policy: wire_policy(effective.policy),
        source,
    }
}
