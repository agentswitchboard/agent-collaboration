//! A failed deadline transition discards the entire recovery page, including
//! offers accumulated before the failing row.
use super::{
    ApprovalDispatchCase, ApprovalDispatchRollbackHost, MacCallKind, NonZeroUsize, ProviderAsk,
    Result, SqlValue, Statement, announce_mac_calls, prepare, provider_raise, query, raise,
    require_receipt, text,
};
use crate::approval_link_scenarios::{heartbeat, receive_frame};
use central_link_protocol::{DataFrame, LinkFrame, MacCall};

pub async fn verify_notice_deadline_rollback(
    host: &impl ApprovalDispatchRollbackHost,
) -> Result<()> {
    let prepared = prepare(host, ApprovalDispatchCase::NoticeRecoveryFloor).await?;
    let expired = prepared.request()?;
    let target = host.target()?;
    host.set_time(host.now_ms() + 10_000).await?;
    let mut holder = host.connect_machine().await?;
    assert_eq!(
        super::register_run(&mut holder, &target.organization_id, &target.router_run).await?,
        super::RegisterRunReply::Registered {}
    );
    let healthy = provider_raise(
        &target,
        expired.requesting_session(),
        304,
        ProviderAsk::Approval,
    )?;
    let receipt =
        require_receipt(raise(&mut holder, &target.organization_id, healthy.clone()).await?)?;
    assert!(receipt.window.deadline().timestamp_millis() > prepared.at);
    holder
        .close(reqwest_websocket::CloseCode::Normal, None)
        .await?;

    // Simulate a legacy ID minted just before the older save. The healthy
    // destination must be first in the recovery range despite its later deadline.
    let window_ms = (receipt.window.deadline() - receipt.window.raised_at()).num_milliseconds();
    let before_older_save = (prepared.at - window_ms - 1).max(0);
    let earlier_id = format!(
        "{:08x}-{:04x}-7000-8000-000000000001",
        before_older_save >> 16,
        before_older_save & 0xffff
    );
    host.write(Statement {
        sql: "UPDATE approval_request_destinations
              SET approval_destination_id=?2
              WHERE request_id=?1 AND destination_kind='parent_session'",
        args: vec![text(healthy.request_id().as_str()), text(&earlier_id)],
    })
    .await?;
    host.set_time(prepared.at).await?;
    let mut socket = host.connect_machine().await?;
    let unread = || {
        query(
            "SELECT d.request_id,d.first_read_at,r.record_state FROM approval_request_destinations d JOIN approval_lifecycle_requests r USING(approval_row_id) WHERE d.destination_kind='parent_session' ORDER BY d.approval_destination_id",
        )
    };
    let expected = vec![healthy.request_id(), expired.request_id()]
        .into_iter()
        .map(|id| vec![text(id.as_str()), SqlValue::Null, text("waiting")])
        .collect::<Vec<_>>();
    assert_eq!(host.read(unread()).await?.rows, expected);
    let before = host.snapshot(false).await?;
    host.prepare_notice_recovery().await?;
    host.arm_corrupt(NonZeroUsize::MIN).await?;
    announce_mac_calls(&mut socket, vec![MacCallKind::ApprovalNotice]).await?;
    tokio::select! {
        done=host.finish_notice_recovery()=>done?,
        stray=receive_frame(&mut socket)=>return Err(format!("offer escaped failed recovery: {stray:?}").into()),
    }
    let trace = host.trace().await?;
    assert!(
        matches!(trace.as_slice(),[(1,sql)] if sql.starts_with("UPDATE approval_lifecycle_requests")),
        "wrong deadline cut: {trace:?}"
    );
    heartbeat(&mut socket).await?;
    assert_eq!(host.read(unread()).await?.rows, expected);
    assert_eq!(host.snapshot(false).await?, before);
    socket
        .close(reqwest_websocket::CloseCode::Normal, None)
        .await?;
    assert_eq!(host.snapshot(true).await?, before);

    // Prove that the earlier row really was eligible and that an uncut
    // recovery commits the expiry before offering the retained notice.
    let mut retry = host.connect_machine().await?;
    announce_mac_calls(&mut retry, vec![MacCallKind::ApprovalNotice]).await?;
    let LinkFrame::Data(DataFrame::CallMac { request, .. }) = receive_frame(&mut retry).await?
    else {
        return Err("missing healthy offer after rollback".into());
    };
    assert!(
        matches!(*request,MacCall::ApprovalNotice(ref notice) if &notice.body.request_id==healthy.request_id())
    );
    assert_eq!(
        host.read(unread()).await?.rows,
        vec![
            vec![
                text(healthy.request_id().as_str()),
                SqlValue::Null,
                text("waiting")
            ],
            vec![
                text(expired.request_id().as_str()),
                SqlValue::Null,
                text("ended")
            ],
        ]
    );
    retry
        .close(reqwest_websocket::CloseCode::Normal, None)
        .await?;
    Ok(())
}
