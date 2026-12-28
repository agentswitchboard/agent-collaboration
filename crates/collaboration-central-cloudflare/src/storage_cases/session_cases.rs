//! Test-only application and observation of the session service on Durable Object SQLite.

use central_engine_model::{Context, IdSource};
use central_link_call_composition::{OrganizationLoan, OrganizationLoanFailure};
use chrono::{DateTime, SecondsFormat};
use fleet_actor_identity::{
    ListSessionsRequest, LiveSessionFacts, RevokeSessionTarget, SessionAvailability,
    SessionCallOutcome, SessionLookupScope, SessionSecretSource, SessionService,
    SessionServiceError,
};
use fleet_approvals::{
    ActorApprovalSessionFacts, ApprovalEnrollment, ApprovalRouting, ApprovalSession,
    ApprovalSessionFacts,
};
use fleet_contracts::{ClientId, MachineConnectionAttachment};
use fleet_identity_protocol::{
    EndFleetSession, EndedSessionsSince, EnrollmentId, OrganizationId, PresentedSessionSecret,
    RegisterFleetSession, SessionSecret, UnixSeconds,
};
use fleet_lent_transaction::OrganizationTransaction;
use fleet_machine_login::link_authority::{ValidatedMachineConnection, restore_fixture_link};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx_core::{query::query, query_scalar::query_scalar};
use sqlx_durable_object::{Do, DoConnection, DoTransaction};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use worker::{Response, Result, Storage};
use workspace_ids::{CentralSessionId, MachineId, SessionId, SessionRef};

use crate::statement_store::WorkerExecutorLender;

#[path = "session_list_cases.rs"]
mod session_list_cases;

const FIXED_TIME: &str = "2026-11-22T10:00:00.000Z";
/// The one workspace every fixture machine may use.
const FIXTURE_WORKSPACE: &str = "019ac1c0-0000-7000-8000-0000000008f0";
const ADDRESS_QUERY: &str =
    include_str!("../../../fleet-actor-identity/src/queries/session_by_claimed_address.sql");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SessionCase {
    machine_id: MachineId,
    enrollment_id: EnrollmentId,
    now_ms: i64,
    command: SessionCommand,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum SessionCommand {
    Seed {
        unrelated_sessions: i64,
    },
    ReplaceIdleEnrollment {
        replacement_id: EnrollmentId,
    },
    WithdrawWorkspace,
    /// What the enrollment-ending transaction runs for an ended enrollment.
    SettleEndedEnrollment {
        ended_enrollment_id: EnrollmentId,
    },
    Register {
        request: RegisterFleetSession,
        candidate_id: uuid::Uuid,
        secret_seed: u8,
    },
    Close {
        request: fleet_identity_protocol::CloseFleetSession,
    },
    Reopen {
        request: fleet_identity_protocol::ReopenFleetSession,
    },
    ListClosed {
        request: fleet_identity_protocol::ClosedMachineSessions,
    },
    End {
        request: EndFleetSession,
    },
    EndedSince {
        request: EndedSessionsSince,
    },
    Authenticate {
        session_id: CentralSessionId,
        presented: PresentedSessionSecret,
    },
    Facts {
        session_id: CentralSessionId,
    },
    ApprovalFacts {
        session_id: CentralSessionId,
        requested_organization: OrganizationId,
    },
    CountActor {
        session_id: CentralSessionId,
    },
    StoredRow {
        session_id: CentralSessionId,
    },
    CorruptState {
        session_id: CentralSessionId,
    },
    FailSessionInsert,
    FailDelegateInsert,
    FailSessionUpdate,
    ClearFailures,
    Revoke {
        requested_organization: OrganizationId,
        target: RevokeSessionTarget,
    },
    LookupById {
        requested_organization: OrganizationId,
        session_id: CentralSessionId,
    },
    LookupByAddress {
        requested_organization: OrganizationId,
        address: SessionRef,
    },
    ListSessions {
        requested_organization: OrganizationId,
        request: ListSessionsRequest,
    },
    AddMachine {
        machine_id: MachineId,
        enrollment_id: EnrollmentId,
        request_id: String,
    },
    SeedOldSession {
        claim_id: uuid::Uuid,
        session_id: CentralSessionId,
        agent_session_id: SessionId,
        registered_at: String,
    },
    SeedListBudget {
        other_machine_id: MachineId,
        other_enrollment_id: EnrollmentId,
    },
    DropListIndexes,
}

struct HeldSessionId(uuid::Uuid);
impl IdSource for HeldSessionId {
    fn next_id(&mut self) -> uuid::Uuid {
        self.0
    }
}

struct HeldSessionSecret(u8);
impl SessionSecretSource for HeldSessionSecret {
    fn new_session_secret(&mut self) -> std::result::Result<SessionSecret, SessionServiceError> {
        Ok(SessionSecret::from_bytes(&[self.0; 32]))
    }
}

#[derive(Debug, thiserror::Error)]
enum SessionCaseError {
    #[error(transparent)]
    Sql(#[from] sqlx_core::Error),
    #[error(transparent)]
    Service(#[from] SessionServiceError),
    #[error(transparent)]
    Loan(#[from] OrganizationLoanFailure),
    #[error("the fixture supplied an invalid date, enrollment or request")]
    InvalidFixture,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct QueryRowsRead {
    statement: &'static str,
    rows_read: u64,
}

pub(super) async fn apply(
    storage: Storage,
    organization: OrganizationId,
    input: SessionCase,
) -> Result<Response> {
    let observed_reads = Arc::new(Mutex::new(Vec::new()));
    let capture_reads = observed_reads.clone();
    let measuring_service = Arc::new(AtomicBool::new(false));
    let observing_service = measuring_service.clone();
    let connection = DoConnection::new(storage).with_fetch_observer(move |sql, rows_read| {
        if !observing_service.load(Ordering::Relaxed) {
            return;
        }
        capture_reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(QueryRowsRead {
                statement: if sql.trim() == ADDRESS_QUERY.trim() {
                    "address"
                } else {
                    "other"
                },
                rows_read,
            });
    });
    let outcome = connection
        .transaction(move |transaction| async move {
            apply_command(&transaction, &organization, input, &measuring_service).await
        })
        .await;
    let reads = observed_reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match outcome {
        Ok(reply) => Response::from_json(&json!({ "reply": reply, "reads": *reads })),
        Err(error) => {
            Ok(Response::from_json(&json!({ "failure": error.to_string() }))?.with_status(409))
        }
    }
}

async fn apply_command(
    transaction: &DoTransaction,
    organization: &OrganizationId,
    input: SessionCase,
    measuring_service: &AtomicBool,
) -> std::result::Result<Value, SessionCaseError> {
    let caller = SessionLookupScope {
        machine_id: input.machine_id,
        enrollment_id: input.enrollment_id,
    };
    let now =
        DateTime::from_timestamp_millis(input.now_ms).ok_or(SessionCaseError::InvalidFixture)?;
    if let SessionCommand::Seed { unrelated_sessions } = input.command {
        query("INSERT INTO signin_organization_identity (id,organization_statement,created_at,updated_at) VALUES (?,'session-storage-fixture',0,0)")
            .bind(organization.as_str()).execute(transaction).await?;
        session_list_cases::seed(transaction, &caller, unrelated_sessions).await?;
        return Ok(json!({ "seeded": unrelated_sessions }));
    }
    if let SessionCommand::ApprovalFacts {
        requested_organization,
        ..
    } = &input.command
        && requested_organization != organization
    {
        return Ok(approval_facts_reply(false, None));
    }
    let mut lender = OrganizationLoan::verify(
        WorkerExecutorLender::from_storage_executor(transaction),
        organization,
    )
    .await?;
    // These budgets cover SessionService reads. The owner has already checked its stamp.
    measuring_service.store(true, Ordering::Relaxed);
    let mut ids = HeldSessionId(uuid::Uuid::nil());
    let mut context = Context { now, ids: &mut ids };
    match input.command {
        SessionCommand::Seed { .. } => Err(SessionCaseError::InvalidFixture),
        SessionCommand::ReplaceIdleEnrollment { replacement_id } => {
            let ended_at = now.to_rfc3339_opts(SecondsFormat::Millis, true);
            session_list_cases::replace_idle_enrollment(
                transaction,
                &caller,
                &replacement_id,
                &ended_at,
            )
            .await?;
            Ok(json!({ "replaced": true }))
        }
        SessionCommand::WithdrawWorkspace => {
            query("UPDATE login_machine_allowances SET state='withdrawn' WHERE machine_id=? AND workspace_id=?")
                .bind(caller.machine_id.as_str()).bind(FIXTURE_WORKSPACE)
                .execute(transaction).await?;
            Ok(json!({ "withdrawn": true }))
        }
        SessionCommand::SettleEndedEnrollment {
            ended_enrollment_id,
        } => {
            SessionService::in_transaction(&mut lender)
                .detach_ended_enrollment(&caller.machine_id, &ended_enrollment_id)
                .await
                .map_err(SessionServiceError::from)?;
            Ok(json!({ "settled": true }))
        }
        SessionCommand::Register {
            request,
            candidate_id,
            secret_seed,
        } => {
            let mut ids = HeldSessionId(candidate_id);
            context.ids = &mut ids;
            let Some(admitted) = admit_fixture(&mut lender, &caller, now).await? else {
                return Ok(json!({ "result": "revoked" }));
            };
            let reply = SessionService::in_transaction(&mut lender)
                .register(
                    &admitted,
                    request,
                    &mut context,
                    &mut HeldSessionSecret(secret_seed),
                )
                .await?;
            Ok(call_reply(reply))
        }
        SessionCommand::Close { request } => {
            let Some(admitted) = admit_fixture(&mut lender, &caller, now).await? else {
                return Ok(json!({ "result": "revoked" }));
            };
            Ok(call_reply(
                SessionService::in_transaction(&mut lender)
                    .close_session(&admitted, request, &mut context)
                    .await?,
            ))
        }
        SessionCommand::Reopen { request } => {
            let Some(admitted) = admit_fixture(&mut lender, &caller, now).await? else {
                return Ok(json!({ "result": "revoked" }));
            };
            Ok(call_reply(
                SessionService::in_transaction(&mut lender)
                    .reopen_session(&admitted, request, &mut context)
                    .await?,
            ))
        }
        SessionCommand::ListClosed { request } => {
            let Some(admitted) = admit_fixture(&mut lender, &caller, now).await? else {
                return Ok(json!({ "result": "revoked" }));
            };
            Ok(call_reply(
                SessionService::in_transaction(&mut lender)
                    .list_closed_machine_sessions(
                        &admitted,
                        request,
                        central_link_protocol::session_lifecycle_rpc::ENDED_SESSIONS_PAGE_BYTES,
                    )
                    .await?,
            ))
        }
        SessionCommand::End { request } => {
            let Some(admitted) = admit_fixture(&mut lender, &caller, now).await? else {
                return Ok(json!({ "result": "revoked" }));
            };
            Ok(call_reply(
                SessionService::in_transaction(&mut lender)
                    .end(&admitted, request, &mut context)
                    .await?,
            ))
        }
        SessionCommand::EndedSince { request } => {
            let Some(admitted) = admit_fixture(&mut lender, &caller, now).await? else {
                return Ok(json!({ "result": "revoked" }));
            };
            let outcome = SessionService::in_transaction(&mut lender)
                .ended_sessions_since(
                    &admitted,
                    request,
                    central_link_protocol::session_lifecycle_rpc::ENDED_SESSIONS_PAGE_BYTES,
                )
                .await?;
            Ok(call_reply(match outcome {
                SessionCallOutcome::Answered((page, _)) => SessionCallOutcome::Answered(page),
                SessionCallOutcome::Revoked => SessionCallOutcome::Revoked,
            }))
        }
        SessionCommand::Authenticate {
            session_id,
            presented,
        } => {
            let Some(admitted) = admit_fixture(&mut lender, &caller, now).await? else {
                return Ok(json!({ "result": "revoked" }));
            };
            let authenticated = SessionService::in_transaction(&mut lender)
                .authenticate_live_session(&admitted, &session_id, &presented, &mut context)
                .await
                .map_err(SessionServiceError::from)?;
            Ok(json!({ "admitted": authenticated.is_some() }))
        }
        SessionCommand::Facts { session_id } => {
            let availability = SessionService::in_transaction(&mut lender)
                .session_facts(&caller, &session_id)
                .await
                .map_err(SessionServiceError::from)?;
            Ok(match availability {
                SessionAvailability::Unavailable => json!({ "state": "unavailable" }),
                SessionAvailability::Live(LiveSessionFacts::Owner) => json!({ "state": "live" }),
                SessionAvailability::Live(LiveSessionFacts::Delegate { parent }) => json!({
                    "state": "live",
                    "parent": {
                        "sessionId": parent.session_id,
                        "machineId": parent.machine_id,
                        "enrollmentId": parent.enrollment_id,
                    },
                }),
            })
        }
        SessionCommand::ApprovalFacts {
            session_id,
            requested_organization,
        } => {
            if lender.organization_id() != &requested_organization {
                return Ok(approval_facts_reply(false, None));
            }
            let facts = ActorApprovalSessionFacts;
            let subject = ApprovalSession {
                enrollment: ApprovalEnrollment {
                    machine_id: caller.machine_id,
                    enrollment_id: caller.enrollment_id,
                },
                session_id,
            };
            let live = facts
                .session_is_live(&mut lender, &subject)
                .await
                .map_err(SessionServiceError::from)?;
            let route = facts
                .session_initial_route(&mut lender, &subject)
                .await
                .map_err(SessionServiceError::from)?;
            Ok(approval_facts_reply(live, route))
        }
        SessionCommand::CountActor { session_id } => {
            let count: i64 =
                query_scalar("SELECT COUNT(*) FROM actor_identities WHERE actor_id = ?")
                    .bind(session_id.as_str())
                    .fetch_one(transaction)
                    .await?;
            Ok(json!({ "count": count }))
        }
        SessionCommand::StoredRow { session_id } => {
            session_list_cases::stored_session_row_json(transaction, &session_id).await
        }
        SessionCommand::CorruptState { session_id } => {
            query("UPDATE actor_machine_sessions SET session_state = 'unrecognized' WHERE central_session_id = ?")
                .bind(session_id.as_str())
                .execute(transaction)
                .await?;
            Ok(json!({ "corrupted": true }))
        }
        SessionCommand::FailSessionInsert => {
            query("CREATE TRIGGER fixture_reject_session_insert BEFORE INSERT ON actor_machine_sessions BEGIN SELECT RAISE(ABORT, 'injected between actor and session inserts'); END")
                .execute(transaction).await?;
            Ok(json!({ "armed": true }))
        }
        SessionCommand::FailDelegateInsert => {
            query("CREATE TRIGGER fixture_reject_delegate_insert BEFORE INSERT ON actor_delegates BEGIN SELECT RAISE(ABORT, 'injected before delegate insert'); END")
                .execute(transaction).await?;
            Ok(json!({ "armed": true }))
        }
        SessionCommand::FailSessionUpdate => {
            query("CREATE TRIGGER fixture_reject_session_update BEFORE UPDATE ON actor_machine_sessions BEGIN SELECT RAISE(ABORT, 'injected before session update'); END")
                .execute(transaction).await?;
            Ok(json!({ "armed": true }))
        }
        SessionCommand::ClearFailures => {
            for trigger in [
                "DROP TRIGGER IF EXISTS fixture_reject_session_insert",
                "DROP TRIGGER IF EXISTS fixture_reject_delegate_insert",
                "DROP TRIGGER IF EXISTS fixture_reject_session_update",
            ] {
                query(trigger).execute(transaction).await?;
            }
            Ok(json!({ "cleared": true }))
        }
        SessionCommand::Revoke {
            requested_organization,
            target,
        } => Ok(call_reply(
            SessionService::in_transaction(&mut lender)
                .revoke(&requested_organization, target, &mut context)
                .await?,
        )),
        SessionCommand::LookupById {
            requested_organization,
            session_id,
        } => {
            let record = SessionService::in_transaction(&mut lender)
                .lookup_registered_session_by_id(&requested_organization, &session_id)
                .await
                .map_err(SessionServiceError::from)?;
            Ok(record.map_or(Value::Null, session_list_cases::registered_session_json))
        }
        SessionCommand::LookupByAddress {
            requested_organization,
            address,
        } => {
            let record = SessionService::in_transaction(&mut lender)
                .lookup_registered_session_by_address(&requested_organization, &address)
                .await
                .map_err(SessionServiceError::from)?;
            Ok(record.map_or(Value::Null, session_list_cases::registered_session_json))
        }
        SessionCommand::ListSessions {
            requested_organization,
            request,
        } => {
            let outcome = SessionService::in_transaction(&mut lender)
                .list_sessions(&requested_organization, request, now)
                .await;
            Ok(session_list_cases::list_page_json(outcome))
        }
        SessionCommand::AddMachine {
            machine_id,
            enrollment_id,
            request_id,
        } => {
            session_list_cases::add_machine(transaction, &machine_id, &enrollment_id, &request_id)
                .await?;
            Ok(json!({ "added": true }))
        }
        SessionCommand::SeedOldSession {
            claim_id,
            session_id,
            agent_session_id,
            registered_at,
        } => {
            if claim_id.get_version_num() != 7 {
                return Err(SessionCaseError::InvalidFixture);
            }
            session_list_cases::seed_old_session(
                transaction,
                &caller,
                &claim_id.to_string(),
                &session_id,
                &agent_session_id,
                &registered_at,
            )
            .await?;
            Ok(json!({ "seededOld": true }))
        }
        SessionCommand::SeedListBudget {
            other_machine_id,
            other_enrollment_id,
        } => {
            session_list_cases::seed_list_budget(
                transaction,
                &caller,
                &other_machine_id,
                &other_enrollment_id,
            )
            .await?;
            Ok(json!({ "seededBudget": true }))
        }
        SessionCommand::DropListIndexes => {
            session_list_cases::drop_list_indexes(transaction).await?;
            Ok(json!({ "dropped": true }))
        }
    }
}

async fn admit_fixture(
    lender: &mut impl OrganizationTransaction<Database = Do>,
    scope: &SessionLookupScope,
    now: DateTime<chrono::Utc>,
) -> std::result::Result<Option<ValidatedMachineConnection>, SessionCaseError> {
    let organization = lender.organization_id().clone();
    let attachment = MachineConnectionAttachment::from_token_claims(
        organization.clone(),
        scope.machine_id.clone(),
        scope.enrollment_id.clone(),
        ClientId::try_from(scope.enrollment_id.as_str().to_owned())
            .map_err(|_| SessionCaseError::InvalidFixture)?,
        UnixSeconds(now.timestamp() + 60),
    );
    Ok(
        restore_fixture_link(lender, &attachment, &organization, now.timestamp_millis())
            .await
            .map_err(SessionServiceError::from)?
            .ok(),
    )
}

fn approval_facts_reply(live: bool, route: Option<ApprovalRouting>) -> Value {
    let route = match route {
        Some(ApprovalRouting::Owner) => json!({ "kind": "owner" }),
        Some(ApprovalRouting::Delegate { admitted_parent }) => json!({
            "kind": "delegate",
            "parent": {
                "sessionId": admitted_parent.session_id,
                "machineId": admitted_parent.enrollment.machine_id,
                "enrollmentId": admitted_parent.enrollment.enrollment_id,
            }
        }),
        None => Value::Null,
    };
    json!({ "live": live, "route": route })
}

fn call_reply<Reply: Serialize>(outcome: SessionCallOutcome<Reply>) -> Value {
    match outcome {
        SessionCallOutcome::Answered(reply) => json!(reply),
        SessionCallOutcome::Revoked => json!({ "result": "revoked" }),
    }
}
