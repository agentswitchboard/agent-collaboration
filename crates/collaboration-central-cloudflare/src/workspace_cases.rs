//! Controls the actual modern CentralObject only in test-support bundles.
use super::{CentralObject, ObjectAddress, OrganizationId, statement_store};
use crate::store_wire::{OwnedStatement, OwnedStoreCall};
use fleet_runtime::{HeldPause, PausePoint};
use serde::Deserialize;
use std::{cell::RefCell, collections::BTreeMap};
use worker::{Env, Request, Response, Result};
use worker::{Headers, Method, RequestInit, js_sys};
#[path = "engine_due_migration_fixture.rs"]
mod engine_due_migration_fixture;
#[path = "workspace_fixture_admission.rs"]
mod fixture_admission;
#[path = "workspace_store_crash_cut_cases.rs"]
mod store_crash_cut_cases;
#[path = "workspace_store_cases.rs"]
mod workspace_store_cases;
#[path = "workspace_turn_cases.rs"]
mod workspace_turn_cases;

#[derive(Default)]
pub(crate) struct Controls {
    pub(super) migrate_runs: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    pub(super) org_identity_reads: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    pub(super) fail_approval_after_write: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) approval_write_probe: central_link_call_composition::ApprovalWriteProbe,
    pub(super) fail_registered_session_reply: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) fail_typed_refusal_send: std::cell::Cell<bool>,
    pub(super) faults: std::sync::Arc<fleet_runtime::TestFaults>,
    pub(super) zero_next_write_alarm: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) lose_read: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) legacy_workspace_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    pub(super) workspace_page_reads: std::sync::Arc<std::sync::Mutex<Option<Vec<u64>>>>,
    pub(super) retired_page_reads: std::sync::Arc<std::sync::Mutex<Option<Vec<u64>>>>,
    pub(super) direct_mark_guard_reads: std::sync::Arc<std::sync::Mutex<Option<Vec<u64>>>>,
    pub(super) store_crash_cut: statement_store::crash_cut::StoreCrashCutSlot,
    observations: RefCell<BTreeMap<workspace_ids::WorkspaceId, HeldPause>>,
    holds: RefCell<BTreeMap<(workspace_ids::WorkspaceId, Point), HeldPause>>,
    central_holds: RefCell<BTreeMap<Point, HeldPause>>,
    engine_holds: RefCell<BTreeMap<u64, HeldPause>>,
    next_engine_hold: std::cell::Cell<u64>,
    /// A probe caller admitted once, ahead of a held turn, so a request can
    /// run without its own admission.
    admitted_probe_caller: RefCell<Option<collaboration_central_core::WorkspaceCaller>>,
    alarm_waiters: RefCell<Vec<futures_channel::oneshot::Sender<()>>>,
    pub(crate) ticket_custody: crate::ticket_custody_cases::TicketCustodyTestState,
}
#[derive(Clone, Copy, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "camelCase")]
enum Point {
    AfterReads,
    AfterStoreApplied,
    BeforeStoreCommit,
    BeforeWorkspaceRequestApplying,
    BeforeCentralMailApplying,
    AfterWorkspaceExecute,
    EngineCompletionEntered,
    BeforeDrainCommit,
    AfterDrainCommit,
    BeforeTimerCommit,
    BeforeWakeRequestCommit,
    BeforeReceiptTransaction,
    BeforeMachineLinkWelcome,
    AfterMachineLinkWelcome,
    BeforeSessionTransaction,
    AfterCentralCallDispatch,
    BeforeApprovalCommit,
    ApprovalEndingNeverReached,
    ApprovalEndingAnswerApplied,
    BeforeApprovalEndingWrite,
    BeforeApprovalEndingEnqueue,
    BeforeApprovalCarrierTurn,
    BeforeParentApprovalTransaction,
    BeforeParentApprovalReply,
    BeforeSessionReattachReply,
    BeforeApprovalNoticeWrite,
    BeforeScheduleStartWrite,
    AfterApprovalNoticeAttempt,
    AfterApprovalNoticeRecovery,
    BeforeMacEndingOffer,
    AfterMacEndingOffer,
    BeforeMacNoticeOffer,
    AfterMacNoticeOffer,
    MacEndingRecoveryStarted,
    MacEndingRecoveryFinished,
    MacEndingRegistrationRecoveryScheduled,
    BeforePersonApprovalTurn,
    AfterPersonApprovalCommit,
    AfterIdleExpiryCommit,
    AfterIdleRenewalPlatformSendError,
    BeforePrivateEnrollmentInvalidation,
    BeforeIdleEnrollmentCleanup,
    AfterIdleEnrollmentCleanup,
    AfterTimerCommit,
    AfterEngineAttemptGate,
    AfterEngineLoad,
    AfterEngineCommit,
    BeforeEngineFailureWrite,
    AfterEngineAbsentLookup,
    BeforeControlClear,
    BeforeRenewalApplyingSample,
    BeforeMachineAuthorityCloseWrite,
    AfterMachineFrameHandled,
    AfterMachineMailOffer,
    BeforeSignInSample,
    AfterSignInSample,
    AfterTicketFeedSnapshot,
}
impl From<Point> for PausePoint {
    fn from(point: Point) -> Self {
        match point {
            Point::AfterReads => Self::AfterReads,
            Point::AfterStoreApplied => Self::AfterStoreApplied,
            Point::BeforeStoreCommit => Self::BeforeStoreCommit,
            Point::BeforeWorkspaceRequestApplying => Self::BeforeWorkspaceRequestApplying,
            Point::BeforeCentralMailApplying => Self::BeforeCentralMailApplying,
            Point::AfterWorkspaceExecute => Self::AfterWorkspaceExecute,
            Point::EngineCompletionEntered => Self::EngineCompletionEntered,
            Point::BeforeDrainCommit => Self::BeforeDrainCommit,
            Point::AfterDrainCommit => Self::AfterDrainCommit,
            Point::BeforeTimerCommit => Self::BeforeTimerCommit,
            Point::BeforeWakeRequestCommit => Self::BeforeWakeRequestCommit,
            Point::BeforeReceiptTransaction => Self::BeforeReceiptTransaction,
            Point::BeforeMachineLinkWelcome => Self::BeforeMachineLinkWelcome,
            Point::AfterMachineLinkWelcome => Self::AfterMachineLinkWelcome,
            Point::BeforeSessionTransaction => Self::BeforeSessionTransaction,
            Point::AfterCentralCallDispatch => Self::AfterCentralCallDispatch,
            Point::BeforeApprovalCommit => Self::BeforeApprovalCommit,
            Point::ApprovalEndingNeverReached => Self::ApprovalEndingNeverReached,
            Point::ApprovalEndingAnswerApplied => Self::ApprovalEndingAnswerApplied,
            Point::BeforeApprovalEndingWrite => Self::BeforeApprovalEndingWrite,
            Point::BeforeApprovalEndingEnqueue => Self::BeforeApprovalEndingEnqueue,
            Point::BeforeApprovalCarrierTurn => Self::BeforeApprovalCarrierTurn,
            Point::BeforeParentApprovalTransaction => Self::BeforeParentApprovalTransaction,
            Point::BeforeParentApprovalReply => Self::BeforeParentApprovalReply,
            Point::BeforeSessionReattachReply => Self::BeforeSessionReattachReply,
            Point::BeforeApprovalNoticeWrite => Self::BeforeApprovalNoticeWrite,
            Point::BeforeScheduleStartWrite => Self::BeforeScheduleStartWrite,
            Point::AfterApprovalNoticeAttempt => Self::AfterApprovalNoticeAttempt,
            Point::AfterApprovalNoticeRecovery => Self::AfterApprovalNoticeRecovery,
            Point::BeforeMacEndingOffer => Self::BeforeMacEndingOffer,
            Point::AfterMacEndingOffer => Self::AfterMacEndingOffer,
            Point::BeforeMacNoticeOffer => Self::BeforeMacNoticeOffer,
            Point::AfterMacNoticeOffer => Self::AfterMacNoticeOffer,
            Point::MacEndingRecoveryStarted => Self::MacEndingRecoveryStarted,
            Point::MacEndingRecoveryFinished => Self::MacEndingRecoveryFinished,
            Point::MacEndingRegistrationRecoveryScheduled => {
                Self::MacEndingRegistrationRecoveryScheduled
            }
            Point::BeforePersonApprovalTurn => Self::BeforePersonApprovalTurn,
            Point::AfterPersonApprovalCommit => Self::AfterPersonApprovalCommit,
            Point::AfterIdleExpiryCommit => Self::AfterIdleExpiryCommit,
            Point::AfterIdleRenewalPlatformSendError => Self::AfterIdleRenewalPlatformSendError,
            Point::BeforePrivateEnrollmentInvalidation => Self::BeforePrivateEnrollmentInvalidation,
            Point::BeforeIdleEnrollmentCleanup => Self::BeforeIdleEnrollmentCleanup,
            Point::AfterIdleEnrollmentCleanup => Self::AfterIdleEnrollmentCleanup,
            Point::AfterTimerCommit => Self::AfterTimerCommit,
            Point::AfterEngineAttemptGate => Self::AfterEngineAttemptGate,
            Point::AfterEngineLoad => Self::AfterEngineLoad,
            Point::AfterEngineCommit => Self::AfterEngineCommit,
            Point::BeforeEngineFailureWrite => Self::BeforeEngineFailureWrite,
            Point::AfterEngineAbsentLookup => Self::AfterEngineAbsentLookup,
            Point::BeforeControlClear => Self::BeforeControlClear,
            Point::BeforeRenewalApplyingSample => Self::BeforeRenewalApplyingSample,
            Point::BeforeMachineAuthorityCloseWrite => Self::BeforeMachineAuthorityCloseWrite,
            Point::AfterMachineFrameHandled => Self::AfterMachineFrameHandled,
            Point::AfterMachineMailOffer => Self::AfterMachineMailOffer,
            Point::BeforeSignInSample => Self::BeforeSignInSample,
            Point::AfterSignInSample => Self::AfterSignInSample,
            Point::AfterTicketFeedSnapshot => Self::AfterTicketFeedSnapshot,
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EnginePause {
    point: Point,
    key: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Pause {
    workspace: workspace_ids::WorkspaceId,
    point: Point,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Wait {
    workspace: workspace_ids::WorkspaceId,
    count: usize,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Store {
    workspace: workspace_ids::WorkspaceId,
    call: OwnedStoreCall,
}
fn error(message: impl ToString) -> worker::Error {
    worker::Error::RustError(message.to_string())
}

pub(crate) async fn route(
    mut request: Request,
    env: &Env,
) -> Result<std::result::Result<Response, Request>> {
    let path = request.path();
    let Some(rest) = path.strip_prefix("/test-support/workspace/") else {
        return Ok(Err(request));
    };
    let Some((organization, operation)) = rest.split_once('/') else {
        return Ok(Ok(Response::error("missing operation", 400)?));
    };
    let organization: OrganizationId =
        serde_json::from_value(serde_json::Value::String(organization.to_owned()))?;
    if operation == "typed-mac-call" {
        return Ok(Ok(super::workspace_typed_link::probe(
            env,
            organization,
            request,
        )
        .await?));
    }
    let ending_path = match operation {
        "typed-ending-call" => Some(super::workspace_typed_link::FIXTURE_ENDING_CALL_PATH),
        "typed-ending-production-ingress" => Some(super::workspace_typed_link::MACHINE_CALL_PATH),
        _ => None,
    };
    if let Some(path) = ending_path {
        return Ok(Ok(super::workspace_typed_link::probe_ending(
            env,
            organization,
            request,
            path,
        )
        .await?));
    }
    let address = ObjectAddress::Central(organization.clone());

    let headers = Headers::new();
    crate::cloudflare_transport::address_header(&headers, &address)?;
    let body = request.bytes().await?;
    if operation == "clock"
        && let Ok(milliseconds) = serde_json::from_slice::<i64>(&body)
    {
        // The front door verifies bearers on the time this object is told.
        crate::workspace_link_entry::front_door_probe::record_held_time(
            &organization,
            milliseconds,
        );
    }
    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_headers(headers)
        .with_body(Some(js_sys::Uint8Array::from(body.as_slice()).into()));
    let path = format!("/test/{operation}");
    let forwarded = Request::new_with_init(&format!("https://central.internal{path}"), &init)?;
    Ok(Ok(crate::cloudflare_transport::stub(env, &address)?
        .fetch_with_request(forwarded)
        .await?))
}
pub(super) async fn control(
    object: &CentralObject,
    organization: OrganizationId,
    mut request: Request,
) -> Result<Response> {
    let path = request.path();
    if path == "/test/typed-mac-waiting" {
        let correlation = request
            .json::<central_link_protocol::CorrelationId>()
            .await?;
        return Response::from_json(&object.pending_mac_calls.is_waiting(&correlation));
    }
    if path == "/test/approval-crash-cut" {
        return store_crash_cut_cases::arm(object, request).await;
    }
    if path == "/test/drop-approval-before-write" {
        return Response::from_json(&object.pending_mac_calls.drop_approval_before_write());
    }
    if path == "/test/approval-fixture-decide" {
        let runtime = object.runtime(organization).await?;
        let completion = runtime
            .fixture_decide_approval(request.json().await?)
            .await
            .map_err(|error| worker::Error::RustError(error.to_string()))?;
        if let Some(completion) = completion {
            object.state.wait_until(completion);
        }
        return Response::from_json(&true);
    }
    if path == "/test/fail-approval-after-write" {
        object.controls.fail_approval_after_write.store(
            request.json::<bool>().await?,
            std::sync::atomic::Ordering::Release,
        );
        return Response::from_json(&true);
    }
    if path == "/test/approval-write-probe-corrupt" {
        let cut: std::num::NonZeroUsize = request.json().await?;
        object.controls.approval_write_probe.arm_failure(
            Some(cut),
            central_storage::StoreFailure::Corrupt {
                reason: central_storage::CorruptReason::BadValue {
                    column: "approval_requests.deadline_ms".into(),
                },
            },
        );
        return Response::from_json(&true);
    }
    if path == "/test/approval-write-probe-arm" {
        object
            .controls
            .approval_write_probe
            .arm(request.json().await?);
        return Response::from_json(&true);
    }
    if path == "/test/approval-write-probe-trace" {
        return Response::from_json(&object.controls.approval_write_probe.trace());
    }
    if path == "/test/fail-registered-session-reply" {
        object.controls.fail_registered_session_reply.store(
            request.json::<bool>().await?,
            std::sync::atomic::Ordering::Release,
        );
        return Response::from_json(&true);
    }
    if path == "/test/fail-typed-refusal-send" {
        object
            .controls
            .fail_typed_refusal_send
            .set(request.json::<bool>().await?);
        return Response::from_json(&true);
    }
    if path == "/test/machine-login-revoke" {
        let control: collaboration_central_core::MachineLoginControl = request.json().await?;
        let runtime = object.runtime(organization).await?;
        return Response::from_json(
            &collaboration_central_core::machine_login_control(runtime.as_ref(), control).await,
        );
    }
    if matches!(path.as_str(), "/test/request" | "/test/mail") {
        return fixture_admission::dispatch(object, organization, request).await;
    }
    if path == "/test/receipt-clock-after-enrollment-read" {
        object
            .clock
            .move_after_receipt_enrollment_read(request.json::<i64>().await?);
        return Response::from_json(&true);
    }
    // Holding time before initialization also pins the first minted identity.
    if path == "/test/clock" {
        object.clock.hold(request.json::<i64>().await?);
        return Response::from_json(&true);
    }
    if path == "/test/engine-read-fault" {
        let fault = request.json().await?;
        object.controls.faults.arm_read(fault);
        return Response::from_json(&true);
    }
    let runtime = object.runtime(organization.clone()).await?;
    match path.as_str() {
        "/test/legacy-person-ticket-feed" => {
            use super::workspace_person_socket::{is_person_socket, mark_legacy_person_feed};
            for socket in object
                .state
                .get_websockets()
                .into_iter()
                .filter(super::workspace_socket_attachment::socket_open)
            {
                if is_person_socket(&object.state, &socket)? {
                    mark_legacy_person_feed(&socket)?;
                    return Response::from_json(&true);
                }
            }
            Response::from_json(&false)
        }
        "/test/legacy-ticket-feed" | "/test/future-ticket-feed" | "/test/full-ticket-feed" => {
            use super::workspace_socket_attachment::{SocketAttachment, socket_open};
            for socket in object
                .state
                .get_websockets()
                .into_iter()
                .filter(socket_open)
            {
                if super::workspace_person_socket::is_person_socket(&object.state, &socket)? {
                    continue;
                }
                if let Some(mut record) = SocketAttachment::read(&socket)? {
                    if path == "/test/full-ticket-feed" {
                        let Some(first) = record.ticket_feeds.first().cloned() else {
                            continue;
                        };
                        let (calls, mail, run, ids): (
                            central_link_protocol::SocketMacCallState,
                            central_link_protocol::SocketDirectMailOffers,
                            workspace_ids::RouterRunId,
                            Vec<workspace_ids::TicketAuthoritySyncId>,
                        ) = request.json().await?;
                        record.mac_calls = calls;
                        record.mail_offers = mail;
                        record.registered_run = Some(run);
                        record.ticket_feeds = ids
                            .into_iter()
                            .map(|sync_id| {
                                let mut cursor = first.clone();
                                cursor.sync_id = sync_id;
                                cursor.cursor = 9_007_199_254_740_991;
                                cursor.stream_seq = cursor.cursor;
                                cursor
                            })
                            .collect();
                        let expected = serde_json::to_vec(&record).map_err(error)?;
                        let outcome = match record.save(&socket) {
                            Err(reason) => Err(reason.to_string()),
                            Ok(()) => {
                                let saved = SocketAttachment::read(&socket)?
                                    .ok_or_else(|| error("missing attachment"))?;
                                if serde_json::to_vec(&saved).map_err(error)? == expected {
                                    Ok(())
                                } else {
                                    Err("full attachment changed on read".to_owned())
                                }
                            }
                        };
                        return Response::from_json(&outcome);
                    }
                    if path == "/test/legacy-ticket-feed" {
                        record.ticket_feed_open = true;
                        record.ticket_feeds.clear();
                    } else if let Some(cursor) = record.ticket_feeds.first_mut() {
                        cursor.cursor = 9_007_199_254_740_991;
                    } else {
                        continue;
                    }
                    record.save(&socket)?;
                    return Response::from_json(&true);
                }
            }
            Response::from_json(&false)
        }
        "/test/s4a-wake-command" => {
            let command: workspace_model::s4a_wake_wire::WakeCommand = request.json().await?;
            Response::from_json(&runtime.execute_s4a_wake_command(command).await)
        }
        "/test/workspace-collaboration-command" => {
            let command: workspace_model::workspace_collaboration_wire::WorkspaceCollaborationCommand =
                request.json().await?;
            Response::from_json(&runtime.execute_workspace_collaboration(command).await)
        }
        "/test/workspace-bot-command" => {
            let command: workspace_model::workspace_bot_wire::WorkspaceBotCommand =
                request.json().await?;
            Response::from_json(&runtime.execute_workspace_bot(command).await)
        }
        "/test/list-sessions" => {
            use fleet_runtime_ports::Clock as _;
            struct ListSessionsTxError(central_storage::StoreFailure);
            impl From<sqlx_core::Error> for ListSessionsTxError {
                fn from(_: sqlx_core::Error) -> Self {
                    Self(central_storage::StoreFailure::Unavailable)
                }
            }
            let now_ms = object.clock.now().unix_millis();
            let org = organization.clone();
            let result: std::result::Result<
                Vec<workspace_ids::CentralSessionId>,
                central_storage::StoreFailure,
            > = object
                .connection
                .transaction(move |transaction| async move {
                    let mut loan = central_link_call_composition::OrganizationLoan::verify(
                        statement_store::WorkerExecutorLender::from_storage_executor(&transaction),
                        &org,
                    )
                    .await
                    .map_err(|_| ListSessionsTxError(central_storage::StoreFailure::Unavailable))?;
                    central_link_call_composition::list_organization_sessions_for_test(
                        &mut loan, &org, now_ms,
                    )
                    .await
                    .map_err(ListSessionsTxError)
                })
                .await
                .map_err(|error| error.0);
            Response::from_json(&result)
        }
        "/test/workspace-bot-direct-send" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct BotDirectSendCall {
                bot_id: workspace_ids::WorkspaceBotId,
                request: workspace_model::central_mail::CentralMailRequest,
            }
            let call: BotDirectSendCall = request.json().await?;
            Response::from_json(
                &runtime
                    .send_direct_message_from_workspace_bot(&call.bot_id, call.request)
                    .await,
            )
        }
        "/test/workspace-bot-boundary" => {
            #[derive(Deserialize)]
            #[serde(
                tag = "kind",
                rename_all = "camelCase",
                rename_all_fields = "camelCase",
                deny_unknown_fields
            )]
            enum BotBoundaryProbe {
                WorkspaceAccess {
                    bot_id: workspace_ids::WorkspaceBotId,
                    target_workspace_id: workspace_ids::WorkspaceId,
                },
                DirectSendToSession {
                    bot_id: workspace_ids::WorkspaceBotId,
                    recipient: workspace_ids::SessionRef,
                },
                NoticeFanout {
                    source_workspace_id: workspace_ids::WorkspaceId,
                    bot_id: workspace_ids::WorkspaceBotId,
                    thread_id: Option<workspace_ids::ThreadId>,
                    item: workspace_model::ItemRef,
                },
                MailDelivery {
                    origin_workspace_id: workspace_ids::WorkspaceId,
                    bot_id: workspace_ids::WorkspaceBotId,
                    item: Option<workspace_model::ItemRef>,
                    thread_id: Option<workspace_ids::ThreadId>,
                },
            }
            let probe: BotBoundaryProbe = request.json().await?;
            let result = match probe {
                BotBoundaryProbe::WorkspaceAccess {
                    bot_id,
                    target_workspace_id,
                } => {
                    runtime
                        .admit_workspace_bot_workspace_access(&bot_id, &target_workspace_id)
                        .await
                }
                BotBoundaryProbe::DirectSendToSession { bot_id, recipient } => {
                    runtime
                        .admit_workspace_bot_direct_send_to_session(&bot_id, &recipient)
                        .await
                }
                BotBoundaryProbe::NoticeFanout {
                    source_workspace_id,
                    bot_id,
                    thread_id,
                    item,
                } => {
                    runtime
                        .admit_workspace_bot_notice_fanout(
                            &source_workspace_id,
                            &bot_id,
                            thread_id.as_ref(),
                            &item,
                        )
                        .await
                }
                BotBoundaryProbe::MailDelivery {
                    origin_workspace_id,
                    bot_id,
                    item,
                    thread_id,
                } => {
                    runtime
                        .admit_workspace_bot_mail_delivery(
                            &origin_workspace_id,
                            &bot_id,
                            item.as_ref().map(|item| (item, thread_id.as_ref())),
                        )
                        .await
                }
            };
            Response::from_json(&result)
        }
        "/test/park-mail-pump" => {
            object
                .mail_offers
                .park_pump
                .store(request.json().await?, std::sync::atomic::Ordering::Relaxed);
            Response::from_json(&true)
        }
        "/test/pending-mail-drains" => {
            let machine: String = request.json().await?;
            let socket = object
                .state
                .get_websockets_with_tag(&machine)
                .into_iter()
                .find(super::workspace_socket_attachment::socket_open)
                .ok_or_else(|| error("machine socket missing"))?;
            let attachment = super::workspace_socket_attachment::SocketAttachment::read(&socket)?
                .ok_or_else(|| error("missing attachment"))?;
            Response::from_json(&attachment.pending_mail_drains)
        }
        "/test/first-mail-scan" => {
            let token: String = request.json().await?;
            let connection = runtime
                .admit_machine_connection(&token)
                .await
                .map_err(error)?
                .map_err(|_| error("refused"))?;
            let fleet_contracts::mail_link::WelcomeScanOutcome::Ready(page) = runtime
                .windowed_welcome_scan_page_in_held_turn(
                    connection.attachment_ref(),
                    None,
                    None,
                    false,
                )
                .await
                .map_err(error)?
            else {
                return Err(error("lapsed"));
            };
            Response::from_json(&(
                page.deliveries.len(),
                page.exhausted,
                page.next_cursor.map(|key| key.message_id),
            ))
        }
        "/test/mail-admission-failure" => {
            let (targets, remote, remaining) = request.json().await?;
            runtime.fail_mail_admissions(targets, remote, remaining);
            Response::from_json(&true)
        }
        "/test/mail-admission-count" => Response::from_json(&runtime.mail_admission_count()),
        "/test/windowed-welcome-ids" => {
            let token: String = request.json().await?;
            let result: std::result::Result<
                Option<Vec<workspace_ids::MessageId>>,
                central_storage::StoreFailure,
            > = match runtime.admit_machine_connection(&token).await {
                Err(failure) => Err(failure),
                Ok(Err(_)) => Ok(None),
                Ok(Ok(connection)) => {
                    let attachment = connection.attachment();
                    let mut cursor = None;
                    let mut all_ids = Vec::new();
                    let mut failed = None;
                    let mut lapsed = false;
                    loop {
                        match runtime
                            .windowed_welcome_scan_page_in_held_turn(
                                &attachment,
                                cursor.as_ref(),
                                None,
                                false,
                            )
                            .await
                        {
                            Err(failure) => {
                                failed = Some(failure);
                                break;
                            }
                            Ok(
                                fleet_contracts::mail_link::WelcomeScanOutcome::AuthorityLapsed(_),
                            ) => {
                                lapsed = true;
                                break;
                            }
                            Ok(fleet_contracts::mail_link::WelcomeScanOutcome::Ready(rows)) => {
                                cursor = rows.next_cursor;
                                all_ids.extend(
                                    rows.deliveries
                                        .into_iter()
                                        .map(|row| row.message.message_id),
                                );
                                if rows.exhausted {
                                    break;
                                }
                            }
                        }
                    }
                    if let Some(failure) = failed {
                        Err(failure)
                    } else if lapsed {
                        Ok(None)
                    } else {
                        Ok(Some(all_ids))
                    }
                }
            };
            Response::from_json(&result)
        }
        "/test/prepare-windowed-delivery" => {
            let (token, message_id): (String, workspace_ids::MessageId) = request.json().await?;
            let result: std::result::Result<&'static str, central_storage::StoreFailure> =
                match runtime.admit_machine_connection(&token).await {
                    Err(failure) => Err(failure),
                    Ok(Err(_)) => Ok("authorityLapsed"),
                    Ok(Ok(connection)) => match runtime
                        .prepare_windowed_delivery(&connection.attachment(), &message_id)
                        .await
                    {
                        Err(failure) => Err(failure),
                        Ok(fleet_contracts::mail_link::WindowedDeliveryDecision::Ready(_)) => {
                            Ok("ready")
                        }
                        Ok(fleet_contracts::mail_link::WindowedDeliveryDecision::RemoteWorkspaceUnavailable)=>Ok("remoteWorkspaceUnavailable"),
                        Ok(fleet_contracts::mail_link::WindowedDeliveryDecision::Ineligible) => {
                            Ok("ineligible")
                        }
                        Ok(
                            fleet_contracts::mail_link::WindowedDeliveryDecision::AuthorityLapsed(
                                _,
                            ),
                        ) => Ok("authorityLapsed"),
                    },
                };
            Response::from_json(&result)
        }
        "/test/direct-receipt-fixture" => {
            let (authority, message, receipt): (
                fleet_contracts::MachineConnectionAttachment,
                workspace_ids::MessageId,
                workspace_model::central_mail::ReceiptKind,
            ) = request.json().await?;
            Response::from_json(
                &runtime
                    .apply_delivery_receipt(&authority, &message, receipt)
                    .await,
            )
        }
        "/test/workspace-page-read-observations" => {
            let arm = request.json::<bool>().await?;
            let mut observations = object
                .controls
                .workspace_page_reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let observed = observations.take();
            if arm {
                *observations = Some(Vec::new());
            }
            Response::from_json(&observed)
        }
        "/test/retired-page-read-observations" => {
            let arm = request.json::<bool>().await?;
            let mut observations = object
                .controls
                .retired_page_reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Response::from_json(&std::mem::replace(&mut *observations, arm.then(Vec::new)))
        }
        "/test/direct-mark-guard-read-observations" => {
            let arm = request.json::<bool>().await?;
            let mut observations = object
                .controls
                .direct_mark_guard_reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Response::from_json(&std::mem::replace(&mut *observations, arm.then(Vec::new)))
        }
        "/test/completion-attempts" => {
            Response::from_json(&runtime.runtime().completion_attempts())
        }
        "/test/engine-admin-control" => {
            let control = request.json().await?;
            Response::from_json(
                &collaboration_central_core::fixture_engine_admin(runtime.as_ref(), control).await,
            )
        }
        #[cfg(feature = "test-support")]
        "/test/compare-due-table" => {
            use fleet_runtime_ports::Clock as _;
            let now = chrono::DateTime::from_timestamp_millis(object.clock.now().unix_millis())
                .ok_or_else(|| error("invalid comparison time"))?;
            let differences = object
                .connection
                .transaction(move |transaction| async move {
                    let mut loan =
                        statement_store::WorkerExecutorLender::from_storage_executor(&transaction);
                    let policy = central_engine_model::DueBatchPolicy::DEFAULT;
                    let compared = fleet_engine::compare_due_table(
                        &mut loan,
                        now,
                        policy.per_kind_cap,
                        central_engine_model::AlarmInputs {
                            now,
                            last_batch_start: None,
                            leftovers_beyond_cap: false,
                            earliest_on_grid_due: None,
                            earliest_legacy_due: None,
                        },
                        &policy,
                    )
                    .await
                    .map_err(|failure| sqlx_core::Error::Protocol(format!("{failure:?}")))?;
                    Ok::<_, sqlx_core::Error>(
                        compared
                            .into_iter()
                            .map(|diff| format!("{diff:?}"))
                            .collect::<Vec<_>>(),
                    )
                })
                .await
                .map_err(error)?;
            Response::from_json(&differences)
        }
        "/test/engine-alarm-inputs" => {
            use fleet_runtime_ports::CentralStore as _;

            let inputs = runtime
                .runtime()
                .statement_host()
                .engine_alarm_inputs()
                .await;
            Response::from_json(&inputs.map(|times| {
                [
                    times.earliest_on_grid_due_unix_millis,
                    times.earliest_legacy_due_unix_millis,
                ]
            }))
        }
        "/test/engine-completion-entries" => {
            Response::from_json(&runtime.runtime().engine_completion_entries())
        }
        "/test/try-completion-turns" => {
            let workspace = request.json::<workspace_ids::WorkspaceId>().await?;
            let central_free = runtime.runtime().try_central_turn().is_some();
            let workspace_free = runtime
                .runtime()
                .workspace_turns()
                .try_take(&workspace)
                .is_some();
            Response::from_json(&[central_free, workspace_free])
        }
        "/test/zero-next-write-alarm" => {
            object
                .controls
                .zero_next_write_alarm
                .store(true, std::sync::atomic::Ordering::SeqCst);
            Response::from_json(&true)
        }
        "/test/legacy-unit-invocations" => {
            Response::from_json(&runtime.runtime().legacy_unit_invocations())
        }
        "/test/due-unit-starts" => Response::from_json(&runtime.runtime().due_unit_starts()),
        "/test/engine-commit-fault-pending" => {
            Response::from_json(&object.controls.faults.commit_pending())
        }
        "/test/engine-commit-fault" => {
            let fault = request.json().await?;
            object.controls.faults.arm_commit(fault);
            Response::from_json(&true)
        }
        "/test/machine-restore-failure" => {
            let (skip, failure) = request.json().await?;
            runtime.fail_machine_restore_after(skip, failure);
            Response::from_json(&true)
        }
        "/test/fail-mail-offer" => {
            runtime.fail_next_mail_offer(request.json().await?);
            Response::from_json(&true)
        }
        "/test/fail-idle-renewal-send" => {
            runtime.fail_next_idle_renewal_send();
            Response::from_json(&true)
        }
        "/test/engine-probe-seed" => {
            Response::from_json(&runtime.seed_probe(request.json().await?).await)
        }
        "/test/engine-probe-request" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct ProbeCall {
                caller: workspace_model::Caller,
                token: String,
                request: collaboration_central_core::engine_probe::ProbeRequest,
            }
            let call: ProbeCall = request.json().await?;
            let Some(caller) =
                fixture_admission::admitted_caller(&runtime, &call.token, call.caller).await?
            else {
                return Response::error("probe caller not admitted", 401);
            };
            Response::from_json(&runtime.request_probe(&caller, call.request).await)
        }
        "/test/engine-owed-seed" => {
            Response::from_json(&runtime.seed_owed_reply(request.json().await?).await)
        }
        "/test/engine-owed-request" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct OwedCall {
                caller: workspace_model::Caller,
                token: String,
                request: collaboration_central_core::engine_owed_probe::OwedReplyRequest,
            }
            let call: OwedCall = request.json().await?;
            let Some(caller) =
                fixture_admission::admitted_caller(&runtime, &call.token, call.caller).await?
            else {
                return Response::error("probe caller not admitted", 401);
            };
            Response::from_json(&runtime.request_owed_reply(&caller, call.request).await)
        }
        "/test/lose-provisioning-reply" => {
            runtime.lose_next_provisioning_reply();
            Response::from_json(&true)
        }
        "/test/alarm-batch-fault-pending" => {
            Response::from_json(&object.controls.faults.alarm_batch_pending())
        }
        "/test/fail-issuer-cache" => {
            Response::from_json(&runtime.fail_next_issuer_cache(request.json().await?))
        }
        "/test/mac-delivery-count" => {
            let point: Point = request.json().await?;
            Response::from_json(&runtime.runtime().pause_points().central_count(point.into()))
        }
        "/test/approval-delivery-scheduled-count" => Response::from_json(
            &runtime
                .runtime()
                .pause_points()
                .approval_delivery_scheduled_count(),
        ),
        "/test/until-mac-delivery-count" => {
            let (point, minimum): (Point, u64) = request.json().await?;
            runtime
                .runtime()
                .pause_points()
                .until_central_count(point.into(), minimum)
                .await;
            Response::from_json(&true)
        }
        "/test/mac-call-waits" => Response::from_json(&object.clock.mac_call_waits()),
        "/test/fail-alarm-batch" => {
            let failure = request.json().await?;
            object.controls.faults.arm_alarm_batch(failure);
            Response::from_json(&true)
        }
        "/test/drain" => {
            let workspace = request.json().await?;
            Response::from_json(&runtime.drain_workspace(&workspace).await)
        }
        "/test/queue" => {
            let session: workspace_ids::SessionRef = request.json().await?;
            Response::from_json(&runtime.queued_for_session(&session).await)
        }
        "/test/alarm" => Response::from_json(&object.state.storage().get_alarm().await?),
        "/test/hold-central"
        | "/test/hold-engine"
        | "/test/until-held-engine"
        | "/test/release-engine"
        | "/test/until-central-waiting"
        | "/test/until-admission-waiting"
        | "/test/admission-waiting"
        | "/test/engine-probe-admit"
        | "/test/engine-probe-request-admitted"
        | "/test/until-held-central"
        | "/test/release-central"
        | "/test/hold-ticket-feed-wakes"
        | "/test/release-ticket-feed-wakes"
        | "/test/wake-ticket-feeds" => {
            workspace_turn_cases::control(object, &runtime, &path, request).await
        }
        "/test/central-batch"
        | "/test/central-read"
        | "/test/engine-due-schedules"
        | "/test/engine-due-system-expiries"
        | "/test/store"
        | "/test/store-failing-upgrade"
        | "/test/reset-store"
        | "/test/central-failing-upgrade"
        | "/test/lose-read"
        | "/test/lose-reply"
        | "/test/hold"
        | "/test/until-held"
        | "/test/guard-next-read"
        | "/test/waiting-before-read"
        | "/test/crash"
        | "/test/until-waiting"
        | "/test/release" => workspace_store_cases::control(object, &runtime, &path, request).await,
        _ => Response::error("unknown workspace control", 404),
    }
}

#[path = "workspace_raw_controls.rs"]
mod raw_controls;
pub(super) use raw_controls::{alarm_with_receipt, raw_control};
