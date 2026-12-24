#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Applies prompt-cache keep-warm commands inside the organization's lent transaction.
//!
//! Every `Set` / `Clear` verifies that the referenced workspace, machine, or session
//! belongs to this organization's authoritative tables, and every `ResolveEffective`
//! derives `(organization, workspace, machine, harness)` directly from
//! `actor_machine_sessions` instead of trusting caller-supplied tuple fields.
//! `SetSessionToggle` changes only the authenticated caller's own toggle.
use crate::s4a_wake_composition::EngineIds;
use central_engine_model::{Context, EngineTime};
use central_link_protocol::keep_warm_rpc::{
    CentralSessionId, KEEP_WARM_DEFAULT_PAGE_SIZE, KeepWarmAnswer, KeepWarmCommandReply,
    KeepWarmModelWire, KeepWarmOperation, KeepWarmOverrideKeyWire, KeepWarmRefusalCode,
    KeepWarmResult, MachineId,
};
use central_storage::StoreFailure;
use fleet_lent_transaction::OrganizationTransaction;
use fleet_runtime_ports::{IdSource, workspace_decode_error::corrupt};
use fleet_wakes::{
    KeepWarmCadenceRefusal, KeepWarmChange, KeepWarmCleared, KeepWarmModelKey, KeepWarmOverrideKey,
    KeepWarmPageSize, KeepWarmScope, KeepWarmService, KeepWarmServiceError, KeepWarmSubject,
};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query::query, row::Row, types::Type,
};

#[path = "keep_warm_wire.rs"]
mod keep_warm_wire;
use keep_warm_wire::{
    domain_model, domain_policy, domain_scope, wire_effective, wire_override, wire_scope,
};

/// Executes one keep-warm operation authorized by a verified live session caller.
pub async fn apply_keep_warm_command<T: OrganizationTransaction>(
    tx: &mut T,
    caller: &CentralSessionId,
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
            model,
            policy,
        } => {
            let policy = match domain_policy(policy) {
                Ok(policy) => policy,
                Err(refusal) => return Ok(cadence_refusal(refusal)),
            };
            let Ok(model) = domain_model(model) else {
                return Ok(invalid_model());
            };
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
            let change = KeepWarmChange {
                scope: domain,
                harness,
                model,
                policy,
            };
            match service.set_override(change, &mut context).await {
                Ok(row) => Ok(answered(KeepWarmAnswer::Set {
                    override_row: wire_override(row),
                })),
                Err(error) => map_service_error(error),
            }
        }
        KeepWarmOperation::Clear {
            scope,
            harness,
            model,
        } => {
            let Ok(model) = domain_model(model) else {
                return Ok(invalid_model());
            };
            let domain = domain_scope(scope);
            if let Some(refusal) = verify_scope_membership(tx, &domain).await? {
                return Ok(refusal);
            }
            let mut service = KeepWarmService::in_transaction(tx);
            match service
                .clear_override(&domain, &harness, model.as_ref())
                .await
            {
                Ok(cleared) => Ok(answered(KeepWarmAnswer::Cleared {
                    cleared: matches!(cleared, KeepWarmCleared::Cleared),
                })),
                Err(error) => map_service_error(error),
            }
        }
        KeepWarmOperation::List { after, limit } => list(tx, after, limit).await,
        KeepWarmOperation::ResolveEffective { session_id, model } => {
            let Ok(model) = domain_model(model) else {
                return Ok(invalid_model());
            };
            resolve_effective_for_session(tx, session_id, model, None)
                .await
                .map(|resolved| match resolved {
                    Ok(effective) => answered(KeepWarmAnswer::Effective {
                        effective: effective.into_view(),
                    }),
                    Err(refusal) => refusal,
                })
        }
        KeepWarmOperation::SetSessionToggle { enabled, model } => {
            // Checked before writing, so a refused model leaves the toggle as it was.
            let Ok(model) = domain_model(model) else {
                return Ok(invalid_model());
            };
            let subject = match session_subject(tx, caller.clone(), model, None).await? {
                Ok(subject) => subject,
                Err(reply) => return Ok(reply),
            };
            let mut service = KeepWarmService::in_transaction(tx);
            if let Err(error) = service.set_session_toggle(caller, enabled, now).await {
                return map_service_error(error);
            }
            // The answer resolves for the model the session runs, as the Mac's
            // own lookup does, so both report the same policy.
            resolve_subject(tx, subject)
                .await
                .map(|resolved| match resolved {
                    Ok(effective) => answered(KeepWarmAnswer::SessionToggle {
                        session_id: caller.clone(),
                        enabled,
                        effective: effective.into_view(),
                    }),
                    Err(refusal) => refusal,
                })
        }
    }
}

/// Executes a read-only keep-warm effective lookup for a session registered on `machine_id`,
/// for the model the Mac reports the session runs, if any.
pub async fn apply_keep_warm_for_registered_session<T: OrganizationTransaction>(
    tx: &mut T,
    machine_id: &MachineId,
    session_id: CentralSessionId,
    model: Option<KeepWarmModelWire>,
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
    let Ok(model) = domain_model(model) else {
        return Ok(invalid_model());
    };
    resolve_effective_for_session(tx, session_id, model, Some(machine_id))
        .await
        .map(|resolved| match resolved {
            Ok(effective) => answered(KeepWarmAnswer::Effective {
                effective: effective.into_view(),
            }),
            Err(refusal) => refusal,
        })
}

async fn list<T: OrganizationTransaction>(
    tx: &mut T,
    after: Option<KeepWarmOverrideKeyWire>,
    limit: Option<u16>,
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
    let size = match KeepWarmPageSize::try_from(limit.unwrap_or(KEEP_WARM_DEFAULT_PAGE_SIZE)) {
        Ok(size) => size,
        Err(error) => return map_service_error(error),
    };
    let after = match after {
        None => None,
        Some(key) => {
            let Ok(model) = domain_model(key.model) else {
                return Ok(invalid_model());
            };
            Some(KeepWarmOverrideKey {
                scope: domain_scope(key.scope),
                harness: key.harness,
                model,
            })
        }
    };
    let mut service = KeepWarmService::in_transaction(tx);
    match service.list_overrides(after.as_ref(), size).await {
        Ok(page) => Ok(answered(KeepWarmAnswer::Listed {
            overrides: page.overrides.into_iter().map(wire_override).collect(),
            next: page.next.map(|key| KeepWarmOverrideKeyWire {
                scope: wire_scope(key.scope),
                harness: key.harness,
                model: key
                    .model
                    .and_then(|model| model.as_str().parse::<KeepWarmModelWire>().ok()),
            }),
        })),
        Err(error) => map_service_error(error),
    }
}

/// A resolved policy and the subject it was resolved for.
struct ResolvedKeepWarm {
    subject: KeepWarmSubject,
    effective: fleet_wakes::EffectiveKeepWarm,
}

impl ResolvedKeepWarm {
    fn into_view(self) -> central_link_protocol::keep_warm_rpc::EffectiveKeepWarmView {
        wire_effective(&self.subject, self.effective)
    }
}

async fn resolve_effective_for_session<T: OrganizationTransaction>(
    tx: &mut T,
    session_id: CentralSessionId,
    model: Option<KeepWarmModelKey>,
    required_active_machine: Option<&MachineId>,
) -> Result<Result<ResolvedKeepWarm, KeepWarmCommandReply>, StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<i64>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    match session_subject(tx, session_id, model, required_active_machine).await? {
        Ok(subject) => resolve_subject(tx, subject).await,
        Err(reply) => Ok(Err(reply)),
    }
}

async fn session_subject<T: OrganizationTransaction>(
    tx: &mut T,
    session_id: CentralSessionId,
    model: Option<KeepWarmModelKey>,
    required_active_machine: Option<&MachineId>,
) -> Result<Result<KeepWarmSubject, KeepWarmCommandReply>, StoreFailure>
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
        "SELECT workspace_id, current_machine_id, agent_program, custom_agent_id, custom_agent_name, session_state \
         FROM actor_machine_sessions WHERE central_session_id = ?",
    )
    .bind(session_id.as_str().to_owned())
    .fetch_optional(tx.executor())
    .await
    .map_err(|_| StoreFailure::Unavailable)?;
    let Some(row) = row else {
        return Ok(Err(scope_not_found(
            "keep-warm session does not exist in this organization",
        )));
    };
    let text = |column: &str, corrupt_column: &str| -> Result<String, StoreFailure> {
        row.try_get(column).map_err(|_| corrupt(corrupt_column))
    };
    let workspace_text = text("workspace_id", "actor_machine_sessions.workspace_id")?;
    let machine_text = text(
        "current_machine_id",
        "actor_machine_sessions.current_machine_id",
    )?;
    let harness_text = text("agent_program", "actor_machine_sessions.agent_program")?;
    let state_text = text("session_state", "actor_machine_sessions.session_state")?;
    let workspace = workspace_text
        .parse()
        .map_err(|_| corrupt("actor_machine_sessions.workspace_id"))?;
    let machine: MachineId = machine_text
        .parse()
        .map_err(|_| corrupt("actor_machine_sessions.machine_id"))?;

    if let Some(expected_machine) = required_active_machine
        && (machine != *expected_machine || state_text != "active")
    {
        return Ok(Err(scope_not_found(
            "keep-warm session is not active on this machine",
        )));
    }
    let optional = |column: &str| -> Result<Option<String>, StoreFailure> {
        row.try_get(column).map_err(|_| corrupt(column))
    };
    let fleet_identity_protocol::AgentProgram::BuiltIn(harness) =
        fleet_identity_protocol::AgentProgram::from_parts(
            &harness_text,
            optional("custom_agent_id")?.as_deref(),
            optional("custom_agent_name")?.as_deref(),
        )
        .map_err(|_| corrupt("actor_machine_sessions.agent_program"))?
    else {
        return Ok(Err(refused(
            KeepWarmRefusalCode::AgentHasNoKeepWarm,
            "custom agents do not offer keep-warm",
        )));
    };
    let subject = KeepWarmSubject {
        organization: tx.organization_id().clone(),
        workspace,
        machine,
        session: session_id,
        harness,
        model,
    };
    Ok(Ok(subject))
}

async fn resolve_subject<T: OrganizationTransaction>(
    tx: &mut T,
    subject: KeepWarmSubject,
) -> Result<Result<ResolvedKeepWarm, KeepWarmCommandReply>, StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<i64>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let mut service = KeepWarmService::in_transaction(tx);
    match service.resolve_effective(&subject).await {
        Ok(effective) => Ok(Ok(ResolvedKeepWarm { subject, effective })),
        Err(error) => map_service_error(error).map(Err),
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

fn invalid_model() -> KeepWarmCommandReply {
    refused(
        KeepWarmRefusalCode::InvalidModel,
        "keep-warm model must be a trimmed, lower-case id of 1 to 128 characters without whitespace",
    )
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
        KeepWarmServiceError::ModelOverrideAtSessionScope => (
            KeepWarmRefusalCode::InvalidModel,
            "keep-warm model overrides apply to the org, a workspace or a machine, not a session",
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
