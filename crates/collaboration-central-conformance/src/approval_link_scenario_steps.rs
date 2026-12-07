#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Assertions for approval link retirement and capacity.

use super::{
    ApprovalHolderTarget, ApprovalLinkFixture, DeliverEndingRequest, Raise, RaiseReply, Result,
    RouterRunId, SqlValue, Statement, StopReceiptEnding, WebSocket, provider_ask, raise, snapshot,
    text,
};
use workspace_ids::CentralSessionId;

pub(super) async fn run_outstanding(
    fixture: &impl ApprovalLinkFixture,
    run: &RouterRunId,
) -> Result<[i64; 2]> {
    let observed = fixture.read(Statement {
        sql: "SELECT count(CASE WHEN record_state='waiting' THEN 1 END), count(CASE WHEN delivery_state='owed' THEN 1 END) FROM approval_lifecycle_requests WHERE router_run_id=?",
        args: vec![text(run.as_str())],
    }).await?;
    match observed.rows.as_slice() {
        [row] => match row.as_slice() {
            [SqlValue::Integer(waiting), SqlValue::Integer(owed)] => {
                Ok([waiting.get(), owed.get()])
            }
            _ => Err("expected the Waiting and Owed counts".into()),
        },
        _ => Err("expected one outstanding count row".into()),
    }
}

pub(super) async fn retirement_requests(
    fixture: &impl ApprovalLinkFixture,
    run: &RouterRunId,
) -> Result<Vec<Vec<SqlValue>>> {
    Ok(fixture.read(Statement {
        sql: "SELECT request_id, record_state, delivery_state, ending_json, compact_ending_json, ended_at FROM approval_lifecycle_requests WHERE router_run_id=? ORDER BY request_id",
        args: vec![text(run.as_str())],
    }).await?.rows)
}

pub(super) async fn retirement_destinations(
    fixture: &impl ApprovalLinkFixture,
    run: &RouterRunId,
) -> Result<Vec<Vec<SqlValue>>> {
    Ok(fixture.read(Statement {
        sql: "SELECT r.request_id, d.* FROM approval_request_destinations d JOIN approval_lifecycle_requests r ON r.approval_row_id=d.approval_row_id WHERE r.router_run_id=? ORDER BY d.approval_destination_id",
        args: vec![text(run.as_str())],
    }).await?.rows)
}

pub(super) async fn require_replaced_run(
    fixture: &impl ApprovalLinkFixture,
    retired: &RouterRunId,
    replacement: &RouterRunId,
) -> Result<String> {
    let runs = fixture.read(Statement {
        sql: "SELECT router_run_id, retired_at FROM approval_router_runs WHERE router_run_id IN (?,?) ORDER BY registration_order",
        args: vec![text(retired.as_str()), text(replacement.as_str())],
    }).await?.rows;
    let [old_run, new_run] = runs.as_slice() else {
        return Err("expected the retained old run and its replacement".into());
    };
    let [SqlValue::Text(old_id), SqlValue::Text(retired_at)] = old_run.as_slice() else {
        return Err("the old run needs a retirement timestamp".into());
    };
    assert_eq!(old_id, retired.as_str());
    assert!(!retired_at.is_empty());
    assert_eq!(new_run, &[text(replacement.as_str()), SqlValue::Null]);
    Ok(retired_at.clone())
}

pub(super) fn require_retired_requests(
    before: &[Vec<SqlValue>],
    after: &[Vec<SqlValue>],
    first: &Raise,
    retired_at: &str,
) -> Result<()> {
    let [received_before, waiting @ ..] = before else {
        return Err("expected the received request before retirement".into());
    };
    let [received_after, retired @ ..] = after else {
        return Err("expected the received request after retirement".into());
    };
    if received_before.first() != Some(&text(first.request_id().as_str()))
        || received_after != received_before
    {
        return Err(format!(
            "retirement must retain the exact paid request {}: before {received_before:?}, after {received_after:?}",
            first.request_id().as_str(),
        ).into());
    }
    for (prior, settled) in waiting.iter().zip(retired) {
        let [
            SqlValue::Text(id),
            SqlValue::Text(state),
            SqlValue::Text(delivery),
            SqlValue::Text(ending),
            SqlValue::Text(compact),
            SqlValue::Text(ended_at),
        ] = settled.as_slice()
        else {
            return Err(
                format!("expected a retained request with a complete ending: {settled:?}").into(),
            );
        };
        if prior.first() != Some(&text(id))
            || state != "ended"
            || delivery != "closed_without_receipt"
            || ended_at != retired_at
        {
            return Err(format!(
                "expected {:?} to end without receipt at {retired_at}, got {settled:?}",
                prior.first(),
            )
            .into());
        }
        let reason = approval_request_protocol::CancelReason::RequesterGone {};
        let ending: DeliverEndingRequest = serde_json::from_str(ending)?;
        if ending.request_id().as_str() != id
            || ending.into_ending() != (approval_request_protocol::Ending::Cancelled { reason })
            || serde_json::from_str::<StopReceiptEnding>(compact)?
                != (StopReceiptEnding::Cancelled { reason })
        {
            return Err(format!(
                "expected both endings for {id} to record RequesterGone: {settled:?}"
            )
            .into());
        }
    }
    Ok(())
}

pub(super) async fn require_joined_capacity_refusal(
    fixture: &impl ApprovalLinkFixture,
    socket: &mut WebSocket,
    target: &ApprovalHolderTarget,
    provider: &CentralSessionId,
    ordinal: u16,
) -> Result<()> {
    let before = retirement_snapshot(fixture).await?;
    assert_eq!(
        raise(
            socket,
            &target.organization_id,
            provider_ask(&target.router_run, provider, ordinal)?
        )
        .await?,
        RaiseReply::TooManyOutstanding {},
    );
    assert_eq!(retirement_snapshot(fixture).await?, before);
    Ok(())
}

pub(super) async fn retirement_snapshot(
    fixture: &impl ApprovalLinkFixture,
) -> Result<Vec<Vec<Vec<SqlValue>>>> {
    let mut rows = vec![snapshot(fixture).await?];
    for sql in [
        "SELECT * FROM approval_router_runs ORDER BY router_run_id",
        "SELECT * FROM approval_request_destinations ORDER BY approval_destination_id",
        "SELECT * FROM engine_due_entries WHERE work_kind='approval_request' ORDER BY due_entry_id",
    ] {
        rows.push(fixture.read(Statement { sql, args: vec![] }).await?.rows);
    }
    Ok(rows)
}

pub(super) async fn require_capacity_refusal(
    fixture: &impl ApprovalLinkFixture,
    socket: &mut WebSocket,
    target: &ApprovalHolderTarget,
    provider: &CentralSessionId,
) -> Result<()> {
    let before = snapshot(fixture).await?;
    let reply = raise(
        socket,
        &target.organization_id,
        provider_ask(&target.router_run, provider, 256)?,
    )
    .await?;
    if reply != (RaiseReply::TooManyOutstanding {}) {
        return Err(format!("the 257th Raise returned {reply:?}").into());
    }
    if snapshot(fixture).await? != before {
        return Err("the refused 257th Raise changed stored approval requests".into());
    }
    Ok(())
}
