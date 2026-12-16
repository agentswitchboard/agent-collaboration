//! Group 4: 3-route A / B / C Parent Approval custody across a live parent move
//! (D111 Option A):
//! - Parent `P` starts on `A`, delegate `D` starts under `P` and moves to `C`
//!   (where holder run `R_c` owns `D`).
//! - `B` is already connected with `MacCallKind::ApprovalNotice` announced
//!   BEFORE the request is raised and BEFORE `P` moves — `B` NEVER reconnects
//!   or reannounces capabilities!
//! - `BeforeApprovalNoticeWrite` holds `A`'s notice before wire write while `P`
//!   moves `A -> B`.
//! - After release: `A` gets ZERO `ApprovalNotice`, already-connected `B` gets
//!   the `ApprovalNotice` for the exact `request_id`, stale `A` List/Read/Decide
//!   are all refused with zero effects, moved `B` List/Read/Decide all succeed,
//!   `DeliverEnding` arrives ONLY on holder run `C`, and all row/destination/holder
//!   provenance survives persistent store reopen.
use std::collections::VecDeque;

use approval_request_protocol::{
    Answer, ApprovalNoticeReply, ApprovalRequestId, ApprovalSessionCall,
    DecideApprovalAsSessionReply, DecideApprovalAsSessionRequest, DeliverEndingReply,
    ListApprovalsForSessionReply, ListApprovalsForSessionRequest, OfferedOptionId,
    ReadApprovalForSessionReply, ReadApprovalForSessionRequest, RegisterRunReply, RouterRunId,
};
use central_link_protocol::{
    CentralLinkRpc, DataFrame, LinkCallRefusal, LinkFrame, MacCall, MacCallKind, MacLinkRpc,
    TypedCallResult,
    approval_rpc::{
        ApprovalHolderTarget, ApprovalNoticeRpc, ApprovalServiceTarget, DecideApprovalAsSessionRpc,
        ListApprovalsForSessionRpc, ReadApprovalForSessionRpc,
    },
};
use central_storage::{SqlValue, Statement};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use reqwest_websocket::WebSocket;
use workspace_ids::CentralSessionId;

use super::{
    BoundSession, MACHINE_B, MACHINE_C, PortableSessionFixture, assert_no_pending_frames,
    call_central, connect_ready_machine, install_owner_and_member_floors, owner_with_fresh_2fa,
    reattach_and_bind, reattach_and_bind_capturing, register_delegate, register_ordinary,
    send_machine_frame, text, uuid_key,
};
use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{
        answer_ending, next_ending, raise, receive_frame, register_run, require_receipt,
    },
    approval_provider_scenarios::{ProviderAsk, provider_raise},
};

fn session_call<Input>(
    session: &BoundSession,
    input: Input,
) -> ApprovalSessionCall<fleet_identity_protocol::SessionSecret, Input> {
    ApprovalSessionCall {
        session_id: session.central_session_id.clone(),
        secret: session.secret.clone(),
        input,
    }
}

async fn call_approval_rpc<R: CentralLinkRpc<Target = ApprovalServiceTarget>>(
    socket: &mut WebSocket,
    org: &OrganizationId,
    body: R::Request,
    key: u32,
) -> Result<TypedCallResult<R::Reply>> {
    let target = ApprovalServiceTarget {
        organization_id: org.clone(),
    };
    let raw = call_central::<R>(socket, target.clone(), body, key).await?;
    match raw {
        TypedCallResult::Refused { reason } => Ok(TypedCallResult::Refused { reason }),
        TypedCallResult::Answered { reply } => {
            let envelope = R::take_reply(reply).ok_or("unexpected approval reply variant")?;
            if envelope.target != target {
                return Err("approval reply targeted another organization".into());
            }
            Ok(TypedCallResult::Answered {
                reply: envelope.body,
            })
        }
    }
}

async fn receive_approval_notice_without_reply(
    buf: &mut VecDeque<LinkFrame>,
    socket: &mut WebSocket,
    expected_org: &OrganizationId,
    expected_machine: &workspace_ids::MachineId,
    expected_enrollment: &fleet_identity_protocol::EnrollmentId,
    expected_parent: &CentralSessionId,
    expected_request_id: &ApprovalRequestId,
) -> Result<(
    central_link_protocol::CorrelationId,
    central_link_protocol::approval_rpc::ApprovalNoticeTarget,
)> {
    let frame = match buf.pop_front() {
        Some(f) => f,
        None => receive_frame(socket).await?,
    };
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id,
        request,
    }) = frame
    else {
        return Err(format!("expected CallMac::ApprovalNotice, got {frame:?}").into());
    };
    let MacCall::ApprovalNotice(notice) = *request else {
        return Err(format!("expected ApprovalNotice, got {request:?}").into());
    };
    let target = notice.target;
    if &target.organization_id != expected_org
        || &target.machine_id != expected_machine
        || &target.enrollment_id != expected_enrollment
        || &target.session_id != expected_parent
        || &notice.body.request_id != expected_request_id
    {
        return Err(format!(
            "ApprovalNotice had wrong destination or request_id: target={target:?}, body={:?}",
            notice.body
        )
        .into());
    }
    Ok((correlation_id, target))
}

async fn ack_approval_notice(
    socket: &mut WebSocket,
    correlation_id: central_link_protocol::CorrelationId,
    target: central_link_protocol::approval_rpc::ApprovalNoticeTarget,
) -> Result<()> {
    send_machine_frame(
        socket,
        LinkFrame::Data(DataFrame::MacCallReply {
            correlation_id,
            result: Box::new(TypedCallResult::Answered {
                reply: ApprovalNoticeRpc::reply(Envelope {
                    target,
                    body: ApprovalNoticeReply::Received {},
                }),
            }),
        }),
    )
    .await
}

async fn receive_and_ack_approval_notice(
    buf: &mut VecDeque<LinkFrame>,
    socket: &mut WebSocket,
    expected_org: &OrganizationId,
    expected_machine: &workspace_ids::MachineId,
    expected_enrollment: &fleet_identity_protocol::EnrollmentId,
    expected_parent: &CentralSessionId,
    expected_request_id: &ApprovalRequestId,
) -> Result<()> {
    let (correlation_id, target) = receive_approval_notice_without_reply(
        buf,
        socket,
        expected_org,
        expected_machine,
        expected_enrollment,
        expected_parent,
        expected_request_id,
    )
    .await?;
    ack_approval_notice(socket, correlation_id, target).await
}

async fn read_parent_approval_ids(
    fixture: &impl PortableSessionFixture,
    request_id: &ApprovalRequestId,
) -> Result<(SqlValue, SqlValue, SqlValue, SqlValue, SqlValue)> {
    let rows = fixture
        .read(Statement {
            sql: "SELECT r.approval_row_id, d.approval_destination_id, d.session_id, d.first_read_at, r.record_state FROM approval_lifecycle_requests r JOIN approval_request_destinations d ON d.approval_row_id = r.approval_row_id WHERE r.request_id = ? AND d.destination_kind = 'parent_session'",
            args: vec![text(request_id.as_str())],
        })
        .await?
        .rows;
    let [row] = rows.as_slice() else {
        return Err(format!("expected 1 parent destination row, got {rows:?}").into());
    };
    let [row_id, dest_id, session_id, first_read_at, record_state] = row.as_slice() else {
        return Err("unexpected parent approval row width".into());
    };
    Ok((
        row_id.clone(),
        dest_id.clone(),
        session_id.clone(),
        first_read_at.clone(),
        record_state.clone(),
    ))
}

pub async fn run_parent_approval_three_route_move(
    fixture: &mut impl PortableSessionFixture,
) -> Result<()> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let machine_a = fixture.machine_a()?;
    let machine_b = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xd401), true)
        .await?;
    let machine_c = fixture
        .enroll_machine(MACHINE_C, &uuid_key(0xd402), true)
        .await?;
    install_owner_and_member_floors(fixture, 1, 1).await?;

    // Open ALL THREE sockets BEFORE raising or moving!
    // B announces ApprovalNotice right here and NEVER reconnects or reannounces.
    let mut sock_a =
        connect_ready_machine(fixture, &machine_a, &[MacCallKind::ApprovalNotice]).await?;
    let mut sock_b =
        connect_ready_machine(fixture, &machine_b, &[MacCallKind::ApprovalNotice]).await?;
    let mut sock_c =
        connect_ready_machine(fixture, &machine_c, &[MacCallKind::DeliverEnding]).await?;

    let router_run_c: RouterRunId = uuid_key(0xd405).parse()?;
    assert_eq!(
        register_run(&mut sock_c, &org, &router_run_c).await?,
        RegisterRunReply::Registered {}
    );
    let target_c = ApprovalHolderTarget {
        organization_id: org.clone(),
        machine_id: machine_c.machine_id.clone(),
        enrollment_id: machine_c.enrollment_id.clone(),
        router_run: router_run_c.clone(),
    };

    // Register parent P and delegate D under P on A, then move D -> C via real ReattachSession.
    let parent_a = register_ordinary(
        &mut sock_a,
        &org,
        &ws,
        &machine_a,
        "approval-parent",
        0xd410,
    )
    .await?;
    let delegate_a = register_delegate(
        &mut sock_a,
        &org,
        &ws,
        &machine_a,
        "approval-delegate",
        &parent_a,
        0xd412,
    )
    .await?;
    let mut owner_sock = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    let delegate_c = reattach_and_bind(
        fixture,
        &mut owner_sock,
        &mut sock_c,
        &delegate_a,
        &machine_c,
        "approval-delegate-c",
        0xd414,
    )
    .await?;

    // Hold BeforeApprovalNoticeWrite so A's initial notice pauses BEFORE wire write while P moves A -> B!
    let approval = provider_raise(
        &target_c,
        &delegate_c.central_session_id,
        11,
        ProviderAsk::Approval,
    )?;
    let request_id = approval.request_id().clone();

    fixture.hold_central("beforeApprovalNoticeWrite").await?;
    let (parent_b, captured_b, orig_approval_row_id, orig_destination_id) = {
        let raise_fut = raise(&mut sock_c, &org, approval.clone());
        let held_fut = fixture.until_held_central("beforeApprovalNoticeWrite");
        tokio::pin!(raise_fut);
        tokio::pin!(held_fut);

        let mut raise_done = false;
        let (parent_b, captured_b, orig_approval_row_id, orig_destination_id) = loop {
            tokio::select! {
                raised = &mut raise_fut, if !raise_done => {
                    require_receipt(raised?)?;
                    raise_done = true;
                }
                held = &mut held_fut => {
                    held?;
                    // Capture exact original approval_row_id and approval_destination_id
                    // WHILE A's first notice is held BEFORE reattaching P from A to B!
                    let (orig_row_id, orig_dest_id, orig_session, orig_first_read, orig_state) =
                        read_parent_approval_ids(fixture, &request_id).await?;
                    assert_eq!(orig_session, text(parent_a.central_session_id.as_str()));
                    assert_eq!(orig_first_read, SqlValue::Null);
                    assert_eq!(orig_state, text("waiting"));

                    // While A's notice is held before wire write, move P: A(g1) -> B(g2)!
                    let (moved, frames) = reattach_and_bind_capturing(
                        fixture,
                        &mut owner_sock,
                        &mut sock_b,
                        &parent_a,
                        &machine_b,
                        "approval-parent-b",
                        0xd420,
                    )
                    .await?;
                    fixture.release_central("beforeApprovalNoticeWrite").await?;
                    break (moved, frames, orig_row_id, orig_dest_id);
                }
            }
        };
        if !raise_done {
            require_receipt(raise_fut.await?)?;
        }
        (
            parent_b,
            captured_b,
            orig_approval_row_id,
            orig_destination_id,
        )
    };

    // Immediately after move (before read/decide/reopen), verify the exact pre-move row & destination IDs survived intact.
    let (post_move_row_id, post_move_dest_id, post_move_session, post_move_read, post_move_state) =
        read_parent_approval_ids(fixture, &request_id).await?;
    assert_eq!(post_move_row_id, orig_approval_row_id);
    assert_eq!(post_move_dest_id, orig_destination_id);
    assert_eq!(
        post_move_session,
        text(parent_b.central_session_id.as_str())
    );
    assert_eq!(post_move_read, SqlValue::Null);
    assert_eq!(post_move_state, text("waiting"));

    // A MUST receive ZERO ApprovalNotice frames; already-connected B MUST receive ApprovalNotice!
    let mut b_buf = VecDeque::from(captured_b);
    receive_and_ack_approval_notice(
        &mut b_buf,
        &mut sock_b,
        &org,
        &machine_b.machine_id,
        &machine_b.enrollment_id,
        &parent_b.central_session_id,
        &request_id,
    )
    .await?;
    assert_no_pending_frames(&mut sock_a).await?;

    // Stale A (parent_a g1 proof) List, Read, and Decide MUST ALL be refused with zero effects!
    assert_eq!(
        call_approval_rpc::<ListApprovalsForSessionRpc>(
            &mut sock_a,
            &org,
            session_call(&parent_a, ListApprovalsForSessionRequest { cursor: None }),
            0xd424,
        )
        .await?,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::SessionProofNotAccepted,
        }
    );
    assert_eq!(
        call_approval_rpc::<ReadApprovalForSessionRpc>(
            &mut sock_a,
            &org,
            session_call(
                &parent_a,
                ReadApprovalForSessionRequest {
                    request_id: request_id.clone(),
                },
            ),
            0xd426,
        )
        .await?,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::SessionProofNotAccepted,
        }
    );
    assert_eq!(
        call_approval_rpc::<DecideApprovalAsSessionRpc>(
            &mut sock_a,
            &org,
            session_call(
                &parent_a,
                DecideApprovalAsSessionRequest {
                    request_id: request_id.clone(),
                    operation_id: uuid_key(0xd427).parse()?,
                    value: Answer::Approval {
                        option_id: OfferedOptionId::new(1)?,
                    },
                },
            ),
            0xd428,
        )
        .await?,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::SessionProofNotAccepted,
        }
    );
    let unread_check = fixture
        .read(Statement {
            sql: "SELECT d.first_read_at, r.record_state FROM approval_lifecycle_requests r JOIN approval_request_destinations d ON d.approval_row_id = r.approval_row_id WHERE r.request_id = ?",
            args: vec![text(request_id.as_str())],
        })
        .await?
        .rows;
    assert_eq!(unread_check, vec![vec![SqlValue::Null, text("waiting")]]);

    // Moved B (parent_b g2 proof) List, Read, and Decide MUST ALL succeed!
    let TypedCallResult::Answered {
        reply: ListApprovalsForSessionReply::Page { items, .. },
    } = call_approval_rpc::<ListApprovalsForSessionRpc>(
        &mut sock_b,
        &org,
        session_call(&parent_b, ListApprovalsForSessionRequest { cursor: None }),
        0xd42a,
    )
    .await?
    else {
        return Err("expected moved B ListApprovalsForSession Page".into());
    };
    let [listed_item] = items.as_slice() else {
        return Err(format!("expected 1 listed approval, got {items:?}").into());
    };
    assert_eq!(listed_item.request_id, request_id);

    let TypedCallResult::Answered {
        reply: ReadApprovalForSessionReply::Request { view: shown },
    } = call_approval_rpc::<ReadApprovalForSessionRpc>(
        &mut sock_b,
        &org,
        session_call(
            &parent_b,
            ReadApprovalForSessionRequest {
                request_id: request_id.clone(),
            },
        ),
        0xd42c,
    )
    .await?
    else {
        return Err("expected moved B ReadApprovalForSession Request".into());
    };
    assert_eq!(shown.request_id(), &request_id);

    let TypedCallResult::Answered {
        reply: DecideApprovalAsSessionReply::SavedDecision { .. },
    } = call_approval_rpc::<DecideApprovalAsSessionRpc>(
        &mut sock_b,
        &org,
        session_call(
            &parent_b,
            DecideApprovalAsSessionRequest {
                request_id: request_id.clone(),
                operation_id: uuid_key(0xd42d).parse()?,
                value: Answer::Approval {
                    option_id: OfferedOptionId::new(1)?,
                },
            },
        ),
        0xd42e,
    )
    .await?
    else {
        return Err("expected moved B DecideApprovalAsSession SavedDecision".into());
    };

    // DeliverEnding MUST arrive ONLY on holder run C (NOT B, NOT A)!
    let (ending_corr, offered_ending) = next_ending(&mut sock_c, &target_c).await?;
    assert_eq!(offered_ending.request_id(), &request_id);
    assert_eq!(
        offered_ending.contents_digest(),
        &approval.contents_digest()?
    );
    answer_ending(
        &mut sock_c,
        target_c.clone(),
        ending_corr,
        DeliverEndingReply::Received {},
    )
    .await?;
    assert_no_pending_frames(&mut sock_b).await?;
    assert_no_pending_frames(&mut sock_a).await?;

    // --- Second approval: delayed old notice ack arriving AFTER P moves B(g2) -> A(g3) ---
    let approval_2 = provider_raise(
        &target_c,
        &delegate_c.central_session_id,
        12,
        ProviderAsk::Approval,
    )?;
    let request_id_2 = approval_2.request_id().clone();
    require_receipt(raise(&mut sock_c, &org, approval_2.clone()).await?)?;

    // B receives the ApprovalNotice on the wire and holds its reply in flight!
    let mut empty_b = VecDeque::new();
    let (delayed_corr_b, delayed_target_b) = receive_approval_notice_without_reply(
        &mut empty_b,
        &mut sock_b,
        &org,
        &machine_b.machine_id,
        &machine_b.enrollment_id,
        &parent_b.central_session_id,
        &request_id_2,
    )
    .await?;
    let (orig_row_2, orig_dest_2, orig_sess_2, orig_read_2, orig_state_2) =
        read_parent_approval_ids(fixture, &request_id_2).await?;
    assert_eq!(orig_sess_2, text(parent_b.central_session_id.as_str()));
    assert_eq!(orig_read_2, SqlValue::Null);
    assert_eq!(orig_state_2, text("waiting"));

    // Move P: B(g2) -> A(g3) while B's ApprovalNotice reply is still delayed!
    let (parent_a_g3, captured_a_2) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_a,
        &parent_b,
        &machine_a,
        "approval-parent",
        0xd440,
    )
    .await?;
    let mut a_buf_2 = VecDeque::from(captured_a_2);
    receive_and_ack_approval_notice(
        &mut a_buf_2,
        &mut sock_a,
        &org,
        &machine_a.machine_id,
        &machine_a.enrollment_id,
        &parent_a_g3.central_session_id,
        &request_id_2,
    )
    .await?;

    // Now send B's delayed old ApprovalNoticeReply AFTER P has already moved to A(g3)!
    ack_approval_notice(&mut sock_b, delayed_corr_b, delayed_target_b).await?;
    assert_no_pending_frames(&mut sock_b).await?;
    let (
        after_delayed_row_2,
        after_delayed_dest_2,
        after_delayed_sess_2,
        after_delayed_read_2,
        after_delayed_state_2,
    ) = read_parent_approval_ids(fixture, &request_id_2).await?;
    assert_eq!(after_delayed_row_2, orig_row_2);
    assert_eq!(after_delayed_dest_2, orig_dest_2);
    assert_eq!(
        after_delayed_sess_2,
        text(parent_a_g3.central_session_id.as_str())
    );
    assert_eq!(after_delayed_read_2, SqlValue::Null);
    assert_eq!(after_delayed_state_2, text("waiting"));

    // Moved A(g3) reads and decides approval_2; DeliverEnding arrives ONLY on holder C.
    let TypedCallResult::Answered {
        reply: ReadApprovalForSessionReply::Request { view: shown_2 },
    } = call_approval_rpc::<ReadApprovalForSessionRpc>(
        &mut sock_a,
        &org,
        session_call(
            &parent_a_g3,
            ReadApprovalForSessionRequest {
                request_id: request_id_2.clone(),
            },
        ),
        0xd444,
    )
    .await?
    else {
        return Err("expected moved A(g3) ReadApprovalForSession Request".into());
    };
    assert_eq!(shown_2.request_id(), &request_id_2);
    let TypedCallResult::Answered {
        reply: DecideApprovalAsSessionReply::SavedDecision { .. },
    } = call_approval_rpc::<DecideApprovalAsSessionRpc>(
        &mut sock_a,
        &org,
        session_call(
            &parent_a_g3,
            DecideApprovalAsSessionRequest {
                request_id: request_id_2.clone(),
                operation_id: uuid_key(0xd445).parse()?,
                value: Answer::Approval {
                    option_id: OfferedOptionId::new(1)?,
                },
            },
        ),
        0xd446,
    )
    .await?
    else {
        return Err("expected moved A(g3) DecideApprovalAsSession SavedDecision".into());
    };
    let (ending_corr_2, offered_ending_2) = next_ending(&mut sock_c, &target_c).await?;
    assert_eq!(offered_ending_2.request_id(), &request_id_2);
    assert_eq!(
        offered_ending_2.contents_digest(),
        &approval_2.contents_digest()?
    );
    answer_ending(
        &mut sock_c,
        target_c,
        ending_corr_2,
        DeliverEndingReply::Received {},
    )
    .await?;
    assert_no_pending_frames(&mut sock_b).await?;
    assert_no_pending_frames(&mut sock_a).await?;

    // Reopen persistent store and verify full provenance integrity for BOTH approvals!
    fixture
        .reopen_store()
        .await
        .map_err(|e| format!("reopen_store failed: {e}"))?;
    let after_rows = fixture
        .read(Statement {
            sql: "SELECT r.approval_row_id, r.request_id, r.machine_id, r.enrollment_id, r.router_run_id, r.holder_session_id, r.record_state, r.delivery_state, d.approval_destination_id, d.session_id, d.first_read_at FROM approval_lifecycle_requests r JOIN approval_request_destinations d ON d.approval_row_id = r.approval_row_id WHERE r.request_id = ? AND d.destination_kind = 'parent_session'",
            args: vec![text(request_id.as_str())],
        })
        .await
        .map_err(|e| format!("post-reopen read failed: {e}"))?
        .rows;
    let [after] = after_rows.as_slice() else {
        return Err(format!("expected 1 reopened approval row, got {after_rows:?}").into());
    };
    let [
        row_id,
        req_id,
        holder_machine,
        holder_enrollment,
        holder_run,
        holder_session,
        record_state,
        delivery_state,
        dest_id,
        dest_session,
        first_read_at,
    ] = after.as_slice()
    else {
        return Err("unexpected reopened approval row width".into());
    };
    assert_eq!(row_id, &orig_approval_row_id);
    assert_eq!(req_id, &text(request_id.as_str()));
    assert_eq!(holder_machine, &text(machine_c.machine_id.as_str()));
    assert_eq!(holder_enrollment, &text(machine_c.enrollment_id.as_str()));
    assert_eq!(holder_run, &text(router_run_c.as_str()));
    assert_eq!(
        holder_session,
        &text(delegate_c.central_session_id.as_str())
    );
    assert_eq!(record_state, &text("ended"));
    assert_eq!(delivery_state, &text("received_by_holder"));
    assert_eq!(dest_id, &orig_destination_id);
    assert_eq!(dest_session, &text(parent_b.central_session_id.as_str()));
    assert!(
        !matches!(first_read_at, SqlValue::Null),
        "expected single non-null first_read_at, got {first_read_at:?}",
    );
    let (reopened_row_2, reopened_dest_2, reopened_sess_2, reopened_read_2, reopened_state_2) =
        read_parent_approval_ids(fixture, &request_id_2).await?;
    assert_eq!(reopened_row_2, orig_row_2);
    assert_eq!(reopened_dest_2, orig_dest_2);
    assert_eq!(
        reopened_sess_2,
        text(parent_a_g3.central_session_id.as_str())
    );
    assert!(!matches!(reopened_read_2, SqlValue::Null));
    assert_eq!(reopened_state_2, text("ended"));
    Ok(())
}

#[path = "paged_parent_approvals.rs"]
mod paged_parent_approvals;
pub use paged_parent_approvals::run_paged_parent_approvals;
