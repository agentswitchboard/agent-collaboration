//! Seed the owning approval tables while exercising the real person socket.

use approval_request_protocol::{
    ApprovalWindow, CancelReason, CentralTime, DeliverEndingRequest, Ending, HolderStopCause,
    Raise, RequestKind,
};
use central_storage::SqlValue;
use chrono::SecondsFormat;
use serde_json::{Value, json};

use super::approval_harness::PersonApprovalHarness;
use super::{NOW_SECONDS, ORGANIZATION};
use crate::ConformanceResult;

const MACHINE: &str = "019f0000-0000-7000-8000-00000000c301";
const ENROLLMENT: &str = "019f0000-0000-7000-8000-00000000c302";
const ROUTER_RUN: &str = "019f0000-0000-7000-8000-00000000c303";
const HOLDER: &str = "019f0000-0000-7000-8000-00000000c304";
const PARENT: &str = "019f0000-0000-7000-8000-00000000c305";
pub(super) const APPROVAL_FIXTURE_WORKSPACE: &str = "019f0000-0000-7000-8000-00000000c306";

pub(super) fn id(serial: u32) -> String {
    format!("019f0000-0000-7000-8000-{serial:012x}")
}

pub(super) fn time(offset_seconds: i64) -> ConformanceResult<CentralTime> {
    CentralTime::from_timestamp(NOW_SECONDS + offset_seconds, 0)
        .ok_or_else(|| "fixture time".into())
}

fn stored_time(at: CentralTime) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub(super) fn text(value: impl ToString) -> SqlValue {
    SqlValue::Text(value.to_string())
}

#[derive(Clone, Copy)]
pub enum AnswerClass {
    Once,
    Question,
    KeptUntilChanged,
    LastingDecline,
    LastingAbort,
    UnverifiedLifetime,
    HeldStartAllow,
    HeldEndDecline,
}

impl AnswerClass {
    pub(super) fn answer(self) -> Value {
        match self {
            Self::Once => json!({"kind":"approval","optionId":1}),
            Self::KeptUntilChanged => json!({"kind":"approval","optionId":5}),
            Self::UnverifiedLifetime => json!({"kind":"approval","optionId":6}),
            Self::LastingDecline => json!({"kind":"approval","optionId":8}),
            Self::LastingAbort => json!({"kind":"approval","optionId":9}),
            Self::Question => json!({"kind":"question","answer":{"kind":"answered",
                "fields":[{"fieldId":1,"value":{"kind":"boolean","value":true}}]}}),
            Self::HeldStartAllow => {
                json!({"kind":"unprovenCall","decision":"allow"})
            }
            Self::HeldEndDecline => {
                json!({"kind":"unprovenCall","decision":"decline"})
            }
        }
    }

    fn raise(self, request_id: &str) -> ConformanceResult<Raise> {
        let provider = json!({"routerRun":ROUTER_RUN, "sessionId":HOLDER});
        let shape = match self {
            Self::Once
            | Self::KeptUntilChanged
            | Self::LastingDecline
            | Self::LastingAbort
            | Self::UnverifiedLifetime => {
                json!({"kind":"providerApproval","requestId":request_id,"holder":provider,"offer":{
                    "title":"Read the plan","description":"Private offer details","subject":null,
                    "options":[
                        {"id":1,"label":"Once","effect":"allow","lasts":{"kind":"thisRequest"}},
                        {"id":2,"label":"Decline","effect":"decline","lasts":{"kind":"thisRequest"}},
                        {"id":3,"label":"This turn","effect":"allow","lasts":{"kind":"thisTurn","kept":"agentMemory"}},
                        {"id":4,"label":"This session","effect":"allow","lasts":{"kind":"thisSession","kept":"agentMemory"}},
                        {"id":5,"label":"Always","effect":"allow","lasts":{"kind":"keptUntilChanged","kept":"agentRulesFile"}},
                        {"id":6,"label":"Provider default","effect":"allow","lasts":{"kind":"notVerified"}},
                        {"id":8,"label":"Remember decline","effect":"decline","lasts":{"kind":"keptUntilChanged","kept":"agentRulesFile"}},
                        {"id":9,"label":"Remember abort","effect":"abort","lasts":{"kind":"keptUntilChanged","kept":"agentRulesFile"}}
                    ]
                }})
            }
            Self::Question => {
                json!({"kind":"providerQuestion","requestId":request_id,"holder":provider,
                "offer":{"prompt":"Private question","fields":[{"kind":"boolean","fieldId":1,
                    "label":"Continue","description":null,"required":true}]}})
            }
            Self::HeldStartAllow | Self::HeldEndDecline => {
                let operation = match self {
                    Self::HeldStartAllow => json!({
                        "kind":"startSession","agentProgram":"claude","workingFolder":"/workspace",
                        "mode":"default","workFolders":[]
                    }),
                    Self::HeldEndDecline => {
                        json!({"kind":"endSessionForGood","sessionId":HOLDER})
                    }
                    Self::Once
                    | Self::Question
                    | Self::KeptUntilChanged
                    | Self::LastingDecline
                    | Self::LastingAbort
                    | Self::UnverifiedLifetime => {
                        return Err("expected a held call".into());
                    }
                };
                json!({"kind":"unprovenCall","requestId":request_id,
                    "holder":{"routerRun":ROUTER_RUN},
                    "invocation":approval_request_protocol::InvocationDigest::from_bound_bytes(b"fixture held call"),
                    "offer":{"operation":operation}})
            }
        };
        Ok(serde_json::from_value(shape)?)
    }
}

#[derive(Clone, Copy)]
pub(super) enum InitialApproval {
    Waiting,
    WaitingAt(CentralTime),
    Hidden,
    PastDeadline,
    DeadlineInOneSecond,
    Cancelled,
    CancelledAt(CentralTime),
}

pub(super) async fn seed(
    host: &impl PersonApprovalHarness,
    serial: u32,
    class: AnswerClass,
    initial: InitialApproval,
) -> ConformanceResult<String> {
    seed_in_organization(host, ORGANIZATION, serial, class, initial).await
}

pub(super) async fn seed_in_organization(
    host: &impl PersonApprovalHarness,
    organization: &str,
    serial: u32,
    class: AnswerClass,
    initial: InitialApproval,
) -> ConformanceResult<String> {
    let request_id = id(serial);
    let row_id = id(1000 + serial);
    let destination_id = id(2000 + serial);
    let raise = class.raise(&request_id)?;
    let raised = match initial {
        InitialApproval::WaitingAt(at) => at,
        InitialApproval::CancelledAt(at) => at - chrono::Duration::seconds(5),
        InitialApproval::PastDeadline => time(-3600)?,
        InitialApproval::DeadlineInOneSecond => time(-3599)?,
        InitialApproval::Waiting | InitialApproval::Hidden | InitialApproval::Cancelled => {
            time(-10)?
        }
    };
    let window = ApprovalWindow::from_first_save(raised)?;
    let (state, ended_at, ending, delivery, erase_after, compact) = match initial {
        InitialApproval::Cancelled | InitialApproval::CancelledAt(_) => {
            let ended_at = if let InitialApproval::CancelledAt(at) = initial {
                at
            } else {
                time(-5)?
            };
            (
                "ended",
                text(stored_time(ended_at)),
                text(serde_json::to_string(&DeliverEndingRequest::from_raise(
                    &raise,
                    Ending::Cancelled {
                        reason: CancelReason::Stopped {
                            cause: HolderStopCause::TurnStopped,
                        },
                    },
                )?)?),
                text("closed_without_receipt"),
                SqlValue::Integer((ended_at.timestamp_millis() + 5_184_000_000).try_into()?),
                text(serde_json::to_string(
                    &approval_request_protocol::StopReceiptEnding::Cancelled {
                        reason: CancelReason::Stopped {
                            cause: HolderStopCause::TurnStopped,
                        },
                    },
                )?),
            )
        }
        InitialApproval::Waiting
        | InitialApproval::WaitingAt(_)
        | InitialApproval::Hidden
        | InitialApproval::PastDeadline
        | InitialApproval::DeadlineInOneSecond => (
            "waiting",
            SqlValue::Null,
            SqlValue::Null,
            SqlValue::Null,
            SqlValue::Null,
            SqlValue::Null,
        ),
    };
    let kind = match raise.kind() {
        RequestKind::ProviderApproval => "provider_approval",
        RequestKind::ProviderQuestion => "provider_question",
        RequestKind::UnprovenCall => "unproven_call",
    };
    let invocation = match &raise {
        Raise::UnprovenCall { invocation, .. } => text(invocation.as_str()),
        Raise::ProviderApproval { .. } | Raise::ProviderQuestion { .. } => SqlValue::Null,
    };
    host.write(
        "INSERT INTO approval_lifecycle_requests
         (approval_row_id,organization_id,machine_id,enrollment_id,router_run_id,request_id,contents_digest,
          record_state,request_kind,holder_session_id,offer_json,invocation_digest,waiting_status,
          first_saved_at,deadline_ms,ended_at,ending_json,delivery_state,created_at,updated_at,erase_after_ms,compact_ending_json)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,'pending',?13,?14,?15,?16,?17,?13,COALESCE(?15,?13),?18,?19)",
        vec![text(&row_id), text(organization), text(MACHINE), text(ENROLLMENT), text(ROUTER_RUN),
            text(&request_id), text(raise.contents_digest()?.as_str()), text(state), text(kind),
            raise.requesting_session().map_or(SqlValue::Null, |id|text(id.as_str())),
            text(serde_json::to_string(&raise.offer_view())?), invocation,
            text(stored_time(raised)), SqlValue::Integer(window.deadline().timestamp_millis().try_into()?),
            ended_at, ending, delivery, erase_after, compact],
    ).await?;
    if raise.requesting_session().is_some() {
        seed_provider_provenance(host, text(&row_id)).await?;
    }
    if matches!(initial, InitialApproval::Hidden) {
        host.write(
            "INSERT INTO approval_request_destinations
             (approval_destination_id,approval_row_id,organization_id,request_id,destination_kind,session_machine_id,
              session_enrollment_id,session_id,raised_notice_at,created_at,updated_at)
             VALUES (?1,?2,?3,?4,'parent_session',?5,?6,?7,?8,?8,?8)",
            vec![text(destination_id),text(row_id),text(organization),text(&request_id),text(MACHINE),text(ENROLLMENT),
                 text(PARENT),text(stored_time(raised))],
        ).await?;
    } else {
        host.write(
            "INSERT INTO approval_request_destinations
             (approval_destination_id,approval_row_id,organization_id,request_id,destination_kind,created_at,updated_at)
             VALUES (?1,?2,?3,?4,'people',?5,?5)",
            vec![text(destination_id),text(row_id),text(organization),text(&request_id),text(stored_time(raised))],
        ).await?;
    }
    Ok(request_id)
}

pub(super) async fn seed_provider_provenance(
    host: &impl PersonApprovalHarness,
    row_id: SqlValue,
) -> ConformanceResult<()> {
    let at = text(stored_time(time(-3600)?));
    // Every fixture write expects one row. When approvals share their holder,
    // confirm the existing binding with a guarded update to the same values.
    host.write(
        "INSERT INTO directory_workspaces (workspace_id, name, state, created_at, updated_at)
         VALUES (?1, 'Person approval fixture workspace', 'active', ?2, ?2)
         ON CONFLICT (workspace_id) DO UPDATE SET name=excluded.name
         WHERE directory_workspaces.name=excluded.name AND directory_workspaces.state=excluded.state",
        vec![text(APPROVAL_FIXTURE_WORKSPACE), at.clone()],
    )
    .await?;
    host.write(
        "INSERT INTO actor_identities (actor_id, actor_kind, created_at, updated_at)
         VALUES (?1, 'session', ?2, ?2)
         ON CONFLICT (actor_id) DO UPDATE SET actor_kind=excluded.actor_kind
         WHERE actor_identities.actor_kind=excluded.actor_kind",
        vec![text(HOLDER), at.clone()],
    )
    .await?;
    host.write(
        "INSERT INTO actor_machine_sessions (central_session_id, launch_machine_id, launch_enrollment_id,
             launch_agent_session_id, current_machine_id, current_enrollment_id,
             current_agent_session_id, attachment_generation, workspace_id, agent_program, session_kind, creator_kind,
             secret_hash, secret_binding_state, session_state, registered_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?1, ?2, ?3, ?1, 1, ?4, 'codex', 'ordinary', 'operator',
             'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA', 'unconfirmed', 'active', ?5, ?5, ?5)
         ON CONFLICT (central_session_id) DO UPDATE SET workspace_id=excluded.workspace_id
         WHERE actor_machine_sessions.current_machine_id=excluded.current_machine_id
           AND actor_machine_sessions.current_enrollment_id=excluded.current_enrollment_id
           AND actor_machine_sessions.current_agent_session_id=excluded.current_agent_session_id
           AND actor_machine_sessions.workspace_id=excluded.workspace_id",
        vec![
            text(HOLDER),
            text(MACHINE),
            text(ENROLLMENT),
            text(APPROVAL_FIXTURE_WORKSPACE),
            at,
        ],
    )
    .await?;
    host.write(
        "INSERT INTO approval_requests (approval_row_id,workspace_id,origin_kind,machine_id,created_at,updated_at)
         SELECT lifecycle.approval_row_id, holder.workspace_id, 'machine_session', holder.current_machine_id,
                lifecycle.created_at, lifecycle.updated_at
         FROM approval_lifecycle_requests AS lifecycle
         JOIN actor_machine_sessions AS holder ON holder.central_session_id=lifecycle.holder_session_id
             AND holder.current_machine_id=lifecycle.machine_id AND holder.current_enrollment_id=lifecycle.enrollment_id
         WHERE lifecycle.approval_row_id=?1",
        vec![row_id],
    )
    .await
}
