//! Test-only application of Central's keep-warm overrides on Durable Object
//! SQLite (wakes/DEL-02, initiative/D99), through the same organization loan
//! and service the Tokio host uses.
use central_engine_model::{Context, IdSource};
use central_link_call_composition::{OrganizationLoan, OrganizationLoanFailure};
use chrono::{DateTime, SecondsFormat};
use fleet_identity_protocol::{HarnessKind, OrganizationId};
use fleet_wakes::{
    EffectiveKeepWarm, KeepWarmCadence, KeepWarmChange, KeepWarmCleared, KeepWarmOverride,
    KeepWarmOverrideKey, KeepWarmPageSize, KeepWarmPolicy, KeepWarmScope, KeepWarmService,
    KeepWarmServiceError, KeepWarmSource, KeepWarmSubject,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx_core::query::query;
use sqlx_durable_object::{DoConnection, DoTransaction};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use worker::{Response, Result, Storage};
use workspace_ids::{CentralSessionId, MachineId, WorkspaceId};

use crate::statement_store::WorkerExecutorLender;

const FIXED_TIME: &str = "2026-11-22T10:00:00.000Z";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct KeepWarmCase {
    now_ms: i64,
    command: KeepWarmCommand,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum KeepWarmCommand {
    /// The organization's stamp, which the loan checks.
    Seed,
    SeedLegacy,
    /// `count` overrides for other machines, none covering the subject.
    SeedUnrelated {
        count: i64,
    },
    /// An enabled row with no cadence, written past the service.
    StoreEnabledWithoutCadence {
        scope: ScopeInput,
        harness: HarnessKind,
        override_id: String,
    },
    Set {
        scope: ScopeInput,
        harness: HarnessKind,
        policy: PolicyInput,
        override_id: uuid::Uuid,
    },
    Clear {
        scope: ScopeInput,
        harness: HarnessKind,
    },
    Resolve {
        subject: SubjectInput,
    },
    List {
        after: Option<KeyInput>,
        size: u16,
    },
}

#[derive(Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum ScopeInput {
    Org { id: OrganizationId },
    Workspace { id: WorkspaceId },
    Machine { id: MachineId },
    Session { id: CentralSessionId },
}

impl From<ScopeInput> for KeepWarmScope {
    fn from(scope: ScopeInput) -> Self {
        match scope {
            ScopeInput::Org { id } => Self::Organization(id),
            ScopeInput::Workspace { id } => Self::Workspace(id),
            ScopeInput::Machine { id } => Self::Machine(id),
            ScopeInput::Session { id } => Self::Session(id),
        }
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum PolicyInput {
    Disabled,
    Enabled { every_minutes: u16, max_pings: u16 },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SubjectInput {
    organization: OrganizationId,
    workspace: WorkspaceId,
    machine: MachineId,
    session: CentralSessionId,
    harness: HarnessKind,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct KeyInput {
    scope: ScopeInput,
    harness: HarnessKind,
}

struct HeldId(uuid::Uuid);
impl IdSource for HeldId {
    fn next_id(&mut self) -> uuid::Uuid {
        self.0
    }
}

#[derive(Debug, thiserror::Error)]
enum KeepWarmCaseError {
    #[error(transparent)]
    Sql(#[from] sqlx_core::Error),
    #[error(transparent)]
    Loan(#[from] OrganizationLoanFailure),
    #[error("keep-warm service refused: {0:?}")]
    Service(KeepWarmServiceError),
    #[error("the fixture supplied an invalid time or count")]
    InvalidFixture,
}

pub(super) async fn apply(
    storage: Storage,
    organization: OrganizationId,
    input: KeepWarmCase,
) -> Result<Response> {
    let rows_read = Arc::new(Mutex::new(0_u64));
    let counted = rows_read.clone();
    let measuring = Arc::new(AtomicBool::new(false));
    let observing = measuring.clone();
    let connection = DoConnection::new(storage).with_fetch_observer(move |_, read| {
        if observing.load(Ordering::Relaxed) {
            *counted
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) += read;
        }
    });
    let outcome = connection
        .transaction(move |transaction| async move {
            apply_command(&transaction, &organization, input, &measuring).await
        })
        .await;
    let rows_read = *rows_read
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match outcome {
        Ok(reply) => Response::from_json(&json!({ "reply": reply, "rowsRead": rows_read })),
        Err(error) => {
            Ok(Response::from_json(&json!({ "failure": error.to_string() }))?.with_status(409))
        }
    }
}

async fn apply_command(
    transaction: &DoTransaction,
    organization: &OrganizationId,
    input: KeepWarmCase,
    measuring: &AtomicBool,
) -> std::result::Result<Value, KeepWarmCaseError> {
    let now =
        DateTime::from_timestamp_millis(input.now_ms).ok_or(KeepWarmCaseError::InvalidFixture)?;
    match input.command {
        KeepWarmCommand::SeedLegacy => {
            query("INSERT INTO signin_organization_identity (id,organization_statement,created_at,updated_at) VALUES (?,'keep-warm-fixture',0,0)").bind(organization.as_str()).execute(transaction).await?;
            let workspace = "019ac1c0-0000-7000-8000-000000000002";
            let machine = "019ac1c0-0000-7000-8000-000000000003";
            let session = "019ac1c0-0000-7000-8000-000000000004";
            query("INSERT INTO directory_workspaces(workspace_id,name,state,created_at,updated_at) VALUES (?,'Workspace','active',?,?)").bind(workspace).bind(FIXED_TIME).bind(FIXED_TIME).execute(transaction).await?;
            query("INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at) VALUES (?,'session',?,?)").bind(session).bind(FIXED_TIME).bind(FIXED_TIME).execute(transaction).await?;
            query("INSERT INTO actor_machine_sessions(central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) VALUES (?1,?2,?3,'agent',?2,?3,'agent',1,?4,'claude','ordinary','operator','hash','confirmed','active',?5,?5,?5)")
            .bind(session).bind(machine).bind("019ac1c0-0000-7000-8000-000000000005").bind(workspace).bind(FIXED_TIME).execute(transaction).await?;
            for (id, kind, owner, harness, minutes, hours) in [
                (
                    51,
                    "org",
                    organization.as_str(),
                    "antigravity",
                    23_i64,
                    1_i64,
                ),
                (52, "org", organization.as_str(), "claude", 55, 3),
                (53, "machine", machine, "cursor", 20, 1),
                (54, "workspace", workspace, "antigravity", 120, 1),
                (55, "org", organization.as_str(), "codex", 0, 0),
                (56, "session", session, "cursor", 0, 0),
            ] {
                query("INSERT INTO keep_warm_overrides VALUES (?,?,?,?,?,?,?,?,?)")
                    .bind(format!("019ac1c0-0000-7000-8000-{id:012x}"))
                    .bind(kind)
                    .bind(owner)
                    .bind(harness)
                    .bind(i64::from(minutes > 0))
                    .bind((minutes > 0).then_some(minutes))
                    .bind((hours > 0).then_some(hours))
                    .bind(FIXED_TIME)
                    .bind(FIXED_TIME)
                    .execute(transaction)
                    .await?;
            }
            query("INSERT INTO keep_warm_model_overrides VALUES ('019ac1c0-0000-7000-8000-000000000039','org',?,'claude','opus',1,25,3,?,?)").bind(organization.as_str()).bind(FIXED_TIME).bind(FIXED_TIME).execute(transaction).await?;
            query("INSERT INTO keep_warm_session_toggles VALUES (?,0,?,?)")
                .bind(session)
                .bind(FIXED_TIME)
                .bind(FIXED_TIME)
                .execute(transaction)
                .await?;
            return Ok(json!({"seeded":true}));
        }
        KeepWarmCommand::Seed => {
            query("INSERT INTO signin_organization_identity (id,organization_statement,created_at,updated_at) VALUES (?,'keep-warm-fixture',0,0)")
                .bind(organization.as_str()).execute(transaction).await?;
            return Ok(json!({ "seeded": true }));
        }
        KeepWarmCommand::SeedUnrelated { count } => {
            if !(1..=10_000).contains(&count) {
                return Err(KeepWarmCaseError::InvalidFixture);
            }
            query("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<?) INSERT INTO keep_warm_overrides SELECT printf('019f0000-0000-7000-8000-%012x',i),'machine',printf('019f0000-0000-7000-8000-1%011x',i),'claude',0,NULL,NULL,?,?,NULL FROM n")
                .bind(count).bind(FIXED_TIME).bind(FIXED_TIME).execute(transaction).await?;
            return Ok(json!({ "seeded": count }));
        }
        KeepWarmCommand::StoreEnabledWithoutCadence {
            scope,
            harness,
            override_id,
        } => {
            let scope = KeepWarmScope::from(scope);
            query("INSERT INTO keep_warm_overrides VALUES (?,?,?,?,1,NULL,NULL,?,?,NULL)")
                .bind(override_id)
                .bind(scope_tag(&scope))
                .bind(scope_id(&scope))
                .bind(harness_tag(&harness))
                .bind(FIXED_TIME)
                .bind(FIXED_TIME)
                .execute(transaction)
                .await?;
            return Ok(json!({ "stored": true }));
        }
        KeepWarmCommand::Set { .. }
        | KeepWarmCommand::Clear { .. }
        | KeepWarmCommand::Resolve { .. }
        | KeepWarmCommand::List { .. } => {}
    }
    let mut lender = OrganizationLoan::verify(
        WorkerExecutorLender::from_storage_executor(transaction),
        organization,
    )
    .await?;
    measuring.store(true, Ordering::Relaxed);
    let mut service = KeepWarmService::in_transaction(&mut lender);
    let reply = match input.command {
        KeepWarmCommand::Set {
            scope,
            harness,
            policy,
            override_id,
        } => {
            let policy = match policy {
                PolicyInput::Disabled => KeepWarmPolicy::Disabled,
                PolicyInput::Enabled {
                    every_minutes,
                    max_pings,
                } => match KeepWarmCadence::new(every_minutes, max_pings) {
                    Ok(cadence) => KeepWarmPolicy::Enabled(cadence),
                    Err(refusal) => return Ok(json!({ "result": format!("{refusal:?}") })),
                },
            };
            let mut ids = HeldId(override_id);
            service
                .set_override(
                    KeepWarmChange {
                        scope: scope.into(),
                        harness,
                        model: None,
                        policy,
                    },
                    &mut Context { now, ids: &mut ids },
                )
                .await
                .map(|row| override_json(&row))
        }
        KeepWarmCommand::Clear { scope, harness } => service
            .clear_override(&scope.into(), &harness, None)
            .await
            .map(|cleared| match cleared {
                KeepWarmCleared::Cleared => json!({ "result": "cleared" }),
                KeepWarmCleared::NotFound => json!({ "result": "notFound" }),
            }),
        KeepWarmCommand::Resolve { subject } => service
            .resolve_effective(&KeepWarmSubject {
                organization: subject.organization,
                workspace: subject.workspace,
                machine: subject.machine,
                session: subject.session,
                harness: subject.harness,
                model: None,
            })
            .await
            .map(|effective| effective_json(&effective)),
        KeepWarmCommand::List { after, size } => match KeepWarmPageSize::try_from(size) {
            Err(refused) => Err(refused),
            Ok(size) => {
                let after = after.map(|key| KeepWarmOverrideKey {
                    scope: key.scope.into(),
                    harness: key.harness,
                    model: None,
                });
                service.list_overrides(after.as_ref(), size).await.map(|page| {
                    json!({
                        "overrides": page.overrides.iter().map(override_json).collect::<Vec<_>>(),
                        "next": page.next.map(|key| json!({
                            "scope": scope_json(&key.scope),
                            "harness": harness_tag(&key.harness),
                        })),
                    })
                })
            }
        },
        KeepWarmCommand::Seed
        | KeepWarmCommand::SeedLegacy
        | KeepWarmCommand::SeedUnrelated { .. }
        | KeepWarmCommand::StoreEnabledWithoutCadence { .. } => {
            return Err(KeepWarmCaseError::InvalidFixture);
        }
    };
    match reply {
        Ok(reply) => Ok(reply),
        Err(KeepWarmServiceError::WrongOrganization) => {
            Ok(json!({ "result": "wrongOrganization" }))
        }
        Err(KeepWarmServiceError::InvalidIdentifier) => {
            Ok(json!({ "result": "invalidIdentifier" }))
        }
        Err(KeepWarmServiceError::InvalidPageSize) => Ok(json!({ "result": "invalidPageSize" })),
        Err(KeepWarmServiceError::TimeOutOfRange) => Ok(json!({ "result": "timeOutOfRange" })),
        Err(KeepWarmServiceError::ModelOverrideAtSessionScope) => {
            Ok(json!({ "result": "modelOverrideAtSessionScope" }))
        }
        Err(failure @ KeepWarmServiceError::Store(_)) => Err(KeepWarmCaseError::Service(failure)),
    }
}

fn scope_tag(scope: &KeepWarmScope) -> &'static str {
    match scope {
        KeepWarmScope::Organization(_) => "org",
        KeepWarmScope::Workspace(_) => "workspace",
        KeepWarmScope::Machine(_) => "machine",
        KeepWarmScope::Session(_) => "session",
    }
}

fn scope_id(scope: &KeepWarmScope) -> &str {
    match scope {
        KeepWarmScope::Organization(id) => id.as_str(),
        KeepWarmScope::Workspace(id) => id.as_str(),
        KeepWarmScope::Machine(id) => id.as_str(),
        KeepWarmScope::Session(id) => id.as_str(),
    }
}

fn harness_tag(harness: &HarnessKind) -> &'static str {
    match harness {
        HarnessKind::Codex => "codex",
        HarnessKind::Claude => "claude",
        HarnessKind::Cursor => "cursor",
        HarnessKind::Antigravity => "antigravity",
    }
}

fn scope_json(scope: &KeepWarmScope) -> Value {
    json!({ "kind": scope_tag(scope), "id": scope_id(scope) })
}

fn policy_json(policy: KeepWarmPolicy) -> Value {
    match policy {
        KeepWarmPolicy::Disabled => json!({ "kind": "disabled" }),
        KeepWarmPolicy::Enabled(cadence) => json!({
            "kind": "enabled",
            "everyMinutes": cadence.every_minutes(),
            "maxPings": cadence.max_pings(),
        }),
    }
}

fn override_json(row: &KeepWarmOverride) -> Value {
    json!({
        "overrideId": row.override_id.as_str(),
        "scope": scope_json(&row.scope),
        "harness": harness_tag(&row.harness),
        "policy": policy_json(row.policy),
        "createdAt": row.created_at.to_rfc3339_opts(SecondsFormat::Millis, true),
        "updatedAt": row.updated_at.to_rfc3339_opts(SecondsFormat::Millis, true),
    })
}

fn effective_json(effective: &EffectiveKeepWarm) -> Value {
    let source = match &effective.source {
        KeepWarmSource::CompiledDefault => json!({ "kind": "compiledDefault" }),
        KeepWarmSource::Override {
            scope, override_id, ..
        } => json!({
            "kind": "override",
            "scope": scope_json(scope),
            "overrideId": override_id.as_str(),
        }),
        KeepWarmSource::SessionToggleOff { inherited } => json!({
            "kind": "sessionToggleOff",
            "inheritedEveryMinutes": inherited.every_minutes(),
            "inheritedMaxPings": inherited.max_pings(),
        }),
    };
    json!({ "policy": policy_json(effective.policy), "source": source })
}
