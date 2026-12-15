//! A real reattach must answer before a damaged notice or a second recovery page.
use super::super::welcome_paging::write_rows;
use super::{
    ApprovalHolderTarget, ApprovalRequestId, DataFrame, LinkFrame, MACHINE_B, MACHINE_C, MacCall,
    MacCallKind, PortableSessionFixture, ProviderAsk, ReadApprovalForSessionReply,
    ReadApprovalForSessionRequest, ReadApprovalForSessionRpc, RegisterRunReply, Result,
    RouterRunId, SqlValue, Statement, TypedCallResult, ack_approval_notice,
    assert_no_pending_frames, call_approval_rpc, connect_ready_machine,
    install_owner_and_member_floors, owner_with_fresh_2fa, provider_raise, raise,
    reattach_and_bind, reattach_and_bind_capturing, receive_frame, register_delegate,
    register_ordinary, register_run, require_receipt, session_call, text, uuid_key,
};

pub async fn run_paged_parent_approvals(fixture: &impl PortableSessionFixture) -> Result<()> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let a = fixture.machine_a()?;
    let b = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0x9011), true)
        .await?;
    let c = fixture
        .enroll_machine(MACHINE_C, &uuid_key(0x9012), true)
        .await?;
    install_owner_and_member_floors(fixture, 1, 1).await?;
    let mut source = connect_ready_machine(fixture, &a, &[]).await?;
    let mut destination =
        connect_ready_machine(fixture, &b, &[MacCallKind::ApprovalNotice]).await?;
    let mut holder = connect_ready_machine(fixture, &c, &[MacCallKind::DeliverEnding]).await?;
    let run: RouterRunId = uuid_key(0x9013).parse()?;
    assert_eq!(
        register_run(&mut holder, &org, &run).await?,
        RegisterRunReply::Registered {}
    );
    let target = ApprovalHolderTarget {
        organization_id: org.clone(),
        machine_id: c.machine_id.clone(),
        enrollment_id: c.enrollment_id.clone(),
        router_run: run,
    };
    let parent = register_ordinary(&mut source, &org, &ws, &a, "paged-parent", 0x9014).await?;
    let child =
        register_delegate(&mut source, &org, &ws, &a, "paged-child", &parent, 0x9016).await?;
    let mut owner = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    let child = reattach_and_bind(
        fixture,
        &mut owner,
        &mut holder,
        &child,
        &c,
        "paged-holder",
        0x9018,
    )
    .await?;
    drop(source);
    let mut expected = std::collections::BTreeSet::new();
    for index in 1..=106 {
        let approval = provider_raise(
            &target,
            &child.central_session_id,
            index,
            ProviderAsk::Approval,
        )?;
        let id = approval.request_id().clone();
        require_receipt(raise(&mut holder, &org, approval).await?)?;
        assert!(expected.insert(id));
    }
    let corrupt=fixture.read(Statement{
        sql:"SELECT request_id FROM approval_request_destinations WHERE destination_kind='parent_session' AND first_read_at IS NULL ORDER BY approval_destination_id LIMIT 1 OFFSET 99",
        args:vec![],
    }).await?;
    let [SqlValue::Text(corrupt_id)] = corrupt
        .rows
        .first()
        .ok_or("missing hundredth approval")?
        .as_slice()
    else {
        return Err("unexpected approval id".into());
    };
    assert!(expected.remove(&corrupt_id.parse::<ApprovalRequestId>()?));
    write_rows(
        fixture,
        "UPDATE approval_lifecycle_requests SET contents_digest='damaged' WHERE request_id=?1",
        vec![text(corrupt_id)],
        1,
    )
    .await?;
    let (moved, early) = reattach_and_bind_capturing(
        fixture,
        &mut owner,
        &mut destination,
        &parent,
        &b,
        "paged-moved",
        0x9020,
    )
    .await?;
    assert!(early.is_empty(), "notice overtook Reattached");
    assert_eq!(moved.central_session_id, parent.central_session_id);
    for index in 0..105 {
        let LinkFrame::Data(DataFrame::CallMac {
            correlation_id,
            request,
        }) = receive_frame(&mut destination).await?
        else {
            return Err("missing notice".into());
        };
        let MacCall::ApprovalNotice(notice) = *request else {
            return Err("wrong call".into());
        };
        assert_eq!(notice.target.session_id, moved.central_session_id);
        assert_eq!(notice.target.machine_id, b.machine_id);
        let id = notice.body.request_id;
        assert!(expected.remove(&id), "unexpected or duplicate notice {id}");
        // A network ACK alone keeps the debt in the 96-slot ledger. Reading
        // settles this notice while the attempt is still waiting for its ACK.
        let result = call_approval_rpc::<ReadApprovalForSessionRpc>(
            &mut destination,
            &org,
            session_call(
                &moved,
                ReadApprovalForSessionRequest {
                    request_id: id.clone(),
                },
            ),
            0x9100 + index,
        )
        .await?;
        assert!(
            matches!(result,TypedCallResult::Answered{reply:ReadApprovalForSessionReply::Request{view}} if view.request_id()==&id)
        );
        ack_approval_notice(&mut destination, correlation_id, notice.target).await?;
    }
    assert!(expected.is_empty());
    assert_no_pending_frames(&mut destination).await
}
