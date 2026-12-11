//! Approval calls that are serialized by their own approval transaction answer
//! while another caller holds the organization turn; only run registration,
//! which binds the physical socket, still waits for it (`LUNA-651`).
//!
//! Each host supplies `hold_turn`, which takes and keeps its organization
//! turn until the returned guard drops, and `until_turn_waiting`, which
//! resolves once that many callers wait for the turn.
use super::{
    Answer, Chain, DecideApprovalAsSessionReply, ListApprovalsForSessionReply, ParentSetup,
    PassOnApprovalReply, ReadApprovalForSessionReply, RegisterRunReply, Result, option, typed_id,
};
use crate::approval_link_scenarios::{
    ApprovalLinkFixture, bound_provider, provider_ask, raise, register_run, require_receipt, stop,
    stop_request,
};
use approval_request_protocol::{ApprovalDestination, StopReceiptEnding, StopReply};
use central_link_protocol::TypedCallResult;
use std::future::Future;

/// The call answers before any caller waits for the held turn.
async fn answers_without_the_turn<Reply>(
    call: impl Future<Output = Result<Reply>>,
    until_turn_waiting: &impl AsyncFn(usize) -> Result<()>,
    what: &str,
) -> Result<Reply> {
    tokio::select! {
        biased;
        answer = call => answer,
        waiting = until_turn_waiting(1) => {
            waiting?;
            Err(format!("{what} waited for the held organization turn").into())
        }
    }
}

/// A delegate's `Raise` and `Stop` answer on the holder's socket while the
/// turn is held. A `RegisterRun` on that socket waits for the turn and
/// answers once it is released.
pub async fn holder_calls_answer_while_the_turn_is_held<Held>(
    fixture: &impl ApprovalLinkFixture,
    hold_turn: impl Future<Output = Result<Held>>,
    until_turn_waiting: impl AsyncFn(usize) -> Result<()>,
) -> Result<()> {
    let target = fixture.target()?;
    let organization = &target.organization_id;
    let run = &target.router_run;
    let mut socket = fixture.connect().await?;
    if register_run(&mut socket, organization, run).await? != (RegisterRunReply::Registered {}) {
        return Err("the holder's run did not register".into());
    }
    let provider = bound_provider(&mut socket, organization).await?;
    let request = provider_ask(run, &provider, 0)?;

    let held = hold_turn.await?;
    require_receipt(
        answers_without_the_turn(
            raise(&mut socket, organization, request.clone()),
            &until_turn_waiting,
            "a delegate Raise",
        )
        .await?,
    )?;
    let stopped = answers_without_the_turn(
        stop(&mut socket, organization, stop_request(&request)?),
        &until_turn_waiting,
        "a delegate Stop",
    )
    .await?;
    if !matches!(
        stopped,
        TypedCallResult::Answered {
            reply: StopReply::Stands {
                ending: StopReceiptEnding::Cancelled { .. }
            }
        }
    ) {
        return Err(format!("the held-turn Stop did not cancel the request: {stopped:?}").into());
    }

    let registration = register_run(&mut socket, organization, run);
    tokio::pin!(registration);
    tokio::select! {
        biased;
        crossed = &mut registration => {
            return Err(format!("a RegisterRun crossed the held organization turn: {crossed:?}").into());
        }
        waiting = until_turn_waiting(1) => waiting?,
    }
    drop(held);
    if registration.await? != (RegisterRunReply::Registered {}) {
        return Err("the waiting RegisterRun did not register once the turn was released".into());
    }
    Ok(())
}

/// A parent session lists, reads, passes on and decides its child's request
/// while the turn is held; each answers from its approval transaction.
pub async fn parent_calls_answer_while_the_turn_is_held<Held>(
    fixture: &impl ApprovalLinkFixture,
    hold_turn: impl Future<Output = Result<Held>>,
    until_turn_waiting: impl AsyncFn(usize) -> Result<()>,
) -> Result<()> {
    let mut setup = ParentSetup::open(fixture, Chain::Direct).await?;
    let id = setup.approval.request_id().clone();

    let held = hold_turn.await?;
    let ListApprovalsForSessionReply::Page { items, .. } =
        answers_without_the_turn(setup.list(), &until_turn_waiting, "a parent List").await?;
    if !matches!(items.as_slice(), [summary] if summary.request_id == id) {
        return Err(format!("the held-turn List missed the child's request: {items:?}").into());
    }
    let read =
        answers_without_the_turn(setup.read(id.clone()), &until_turn_waiting, "a parent Read")
            .await?;
    if !matches!(read, ReadApprovalForSessionReply::Request { .. }) {
        return Err(format!("the held-turn Read did not return the request: {read:?}").into());
    }
    let passed = answers_without_the_turn(
        setup.pass(id.clone(), typed_id(0x7181)?),
        &until_turn_waiting,
        "a parent PassOn",
    )
    .await?;
    if passed
        != (PassOnApprovalReply::PassedOn {
            to: ApprovalDestination::People {},
        })
    {
        return Err(format!("the held-turn PassOn did not pass to people: {passed:?}").into());
    }
    let decision: Answer = option(1)?;
    let decided = answers_without_the_turn(
        setup.decide(id, typed_id(0x7182)?, decision),
        &until_turn_waiting,
        "a parent Decide",
    )
    .await?;
    if !matches!(decided, DecideApprovalAsSessionReply::SavedDecision { .. }) {
        return Err(format!("the held-turn Decide did not save: {decided:?}").into());
    }
    drop(held);
    Ok(())
}
