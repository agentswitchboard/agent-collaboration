#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Applies D99 prompt-cache keep-warm commands inside the organization's lent transaction.
use crate::s4a_wake_composition::EngineIds;
use central_engine_model::{Context, EngineTime};
use central_link_protocol::keep_warm_rpc::{
    EffectiveKeepWarmView, KEEP_WARM_DEFAULT_PAGE_SIZE, KeepWarmAnswer, KeepWarmCommandReply,
    KeepWarmOperation, KeepWarmOverrideKeyWire, KeepWarmOverrideView, KeepWarmPolicyWire,
    KeepWarmRefusalCode, KeepWarmResult, KeepWarmScopeWire, KeepWarmSourceWire,
    KeepWarmSubjectWire,
};
use central_storage::StoreFailure;
use fleet_lent_transaction::OrganizationTransaction;
use fleet_runtime_ports::IdSource;
use fleet_wakes::{
    EffectiveKeepWarm, KeepWarmCadence, KeepWarmCadenceRefusal, KeepWarmChange, KeepWarmCleared,
    KeepWarmOverride, KeepWarmOverrideKey, KeepWarmPageSize, KeepWarmPolicy, KeepWarmScope,
    KeepWarmService, KeepWarmServiceError, KeepWarmSource, KeepWarmSubject,
};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};

/// Executes one keep-warm command on the organization's lent transaction.
/// A `StoreFailure` means the host must roll back and refuse the link call as a fault.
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
    let mut service = KeepWarmService::in_transaction(tx);
    let outcome = match operation {
        KeepWarmOperation::Set {
            scope,
            harness,
            policy,
        } => {
            let policy = match domain_policy(policy) {
                Ok(policy) => policy,
                Err(refusal) => return Ok(cadence_refusal(refusal)),
            };
            let mut engine_ids = EngineIds(ids);
            let mut context = Context {
                now,
                ids: &mut engine_ids,
            };
            service
                .set_override(
                    KeepWarmChange {
                        scope: domain_scope(scope),
                        harness,
                        policy,
                    },
                    &mut context,
                )
                .await
                .map(|row| KeepWarmAnswer::Set {
                    override_row: wire_override(row),
                })
        }
        KeepWarmOperation::Clear { scope, harness } => service
            .clear_override(&domain_scope(scope), &harness)
            .await
            .map(|cleared| KeepWarmAnswer::Cleared {
                cleared: matches!(cleared, KeepWarmCleared::Cleared),
            }),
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
            service
                .list_overrides(after.as_ref(), size)
                .await
                .map(|page| KeepWarmAnswer::Listed {
                    overrides: page.overrides.into_iter().map(wire_override).collect(),
                    next: page.next.map(|key| KeepWarmOverrideKeyWire {
                        scope: wire_scope(key.scope),
                        harness: key.harness,
                    }),
                })
        }
        KeepWarmOperation::ResolveEffective { subject } => service
            .resolve_effective(&domain_subject(subject))
            .await
            .map(|effective| KeepWarmAnswer::Effective {
                effective: wire_effective(effective),
            }),
    };
    match outcome {
        Ok(answer) => Ok(KeepWarmCommandReply {
            result: KeepWarmResult::Answered { answer },
        }),
        Err(error) => map_service_error(error),
    }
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
    Ok(KeepWarmCommandReply {
        result: KeepWarmResult::Refused {
            code,
            message: message.to_owned(),
        },
    })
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
    KeepWarmCommandReply {
        result: KeepWarmResult::Refused {
            code: KeepWarmRefusalCode::InvalidCadence,
            message: message.to_owned(),
        },
    }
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

fn domain_subject(subject: KeepWarmSubjectWire) -> KeepWarmSubject {
    KeepWarmSubject {
        organization: subject.organization,
        workspace: subject.workspace,
        machine: subject.machine,
        session: subject.session,
        harness: subject.harness,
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

fn wire_effective(effective: EffectiveKeepWarm) -> EffectiveKeepWarmView {
    let source = match effective.source {
        KeepWarmSource::CompiledDefault => KeepWarmSourceWire::CompiledDefault {},
        KeepWarmSource::Override { scope, override_id } => KeepWarmSourceWire::Override {
            scope: wire_scope(scope),
            override_id: override_id.as_str().to_owned(),
        },
    };
    EffectiveKeepWarmView {
        policy: wire_policy(effective.policy),
        source,
    }
}
