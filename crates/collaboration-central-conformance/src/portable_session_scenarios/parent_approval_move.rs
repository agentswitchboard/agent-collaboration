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

async fn receive_and_ack_approval_notice(
    buf: &mut VecDeque<LinkFrame>,
    socket: &mut WebSocket,
    expected_org: &OrganizationId,
    expected_machine: &workspace_ids::MachineId,
    expected_enrollment: &fleet_identity_protocol::EnrollmentId,
    expected_parent: &CentralSessionId,
    expected_request_id: &ApprovalRequestId,
) -> Result<()> {
    let frame = match buf.pop_front() {
        Some(f) => f,
        None => receive_frame(socket).await?,
    };
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id,
        request,
    }) = frame
    else {
        return Err(format!("expected CallMac::ApprovalNotice on B, got {frame:?}").into());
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
    let (parent_b, captured_b) = {
        let raise_fut = raise(&mut sock_c, &org, approval.clone());
        let held_fut = fixture.until_held_central("beforeApprovalNoticeWrite");
        tokio::pin!(raise_fut);
        tokio::pin!(held_fut);

        let mut raise_done = false;
        let (parent_b, captured_b) = loop {
            tokio::select! {
                raised = &mut raise_fut, if !raise_done => {
                    require_receipt(raised?)?;
                    raise_done = true;
                }
                held = &mut held_fut => {
                    held?;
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
                    break (moved, frames);
                }
            }
        };
        if !raise_done {
            require_receipt(raise_fut.await?)?;
        }
        (parent_b, captured_b)
    };

    // Record original approval_row_id and approval_destination_id before decision/reopen.
    let pre_rows = fixture
        .read(Statement {
            sql: "SELECT r.approval_row_id, d.approval_destination_id FROM approval_lifecycle_requests r JOIN approval_request_destinations d ON d.approval_row_id = r.approval_row_id WHERE r.request_id = ? AND d.destination_kind = 'parent_session'",
            args: vec![text(request_id.as_str())],
        })
        .await?
        .rows;
    let [pre_row] = pre_rows.as_slice() else {
        return Err(format!("expected 1 parent destination row, got {pre_rows:?}").into());
    };
    let [orig_approval_row_id, orig_destination_id] = pre_row.as_slice() else {
        return Err("unexpected pre_row width".into());
    };
    let orig_approval_row_id = orig_approval_row_id.clone();
    let orig_destination_id = orig_destination_id.clone();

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
        target_c,
        ending_corr,
        DeliverEndingReply::Received {},
    )
    .await?;
    assert_no_pending_frames(&mut sock_b).await?;
    assert_no_pending_frames(&mut sock_a).await?;

    // Reopen persistent store and verify full provenance integrity!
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
    Ok(())
}
