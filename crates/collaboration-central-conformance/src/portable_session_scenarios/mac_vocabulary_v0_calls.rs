//! Dual-host conformance proof for a `v0.1.257`-style Mac (no vocabulary header,
//! so Central treats it as `0`) calling `closeSession`, `reopenSession`, and
//! `listClosedMachineSessions` and receiving the real answers (T-0225 Change 2).

use central_link_protocol::{
    CentralLinkRpc, TypedCallResult,
    session_lifecycle_rpc::{CloseSessionRpc, ListClosedMachineSessionsRpc, ReopenSessionRpc},
};
use fleet_identity_protocol::{
    CloseFleetSession, CloseFleetSessionReply, CloseSessionTarget, ClosedMachineSessions,
    EndedSessionsPageLimit, ReopenFleetSession, ReopenFleetSessionReply, ReopenSessionTarget,
    SessionCloseCaller,
};

use super::super::{MACHINE_B, PortableSessionFixture, call_central, register_ordinary, uuid_key};
use crate::ConformanceResult as Result;

/// Connects a Mac without `x-switchboard-mac-vocabulary` (matching `v0.1.257`),
/// closes a session, repeats close (`AlreadyClosed`), lists closed sessions,
/// reopens it, repeats reopen (`AlreadyOpen`), closes it again (`Closed`), and
/// lists closed sessions again. Every call must return its real answer rather
/// than `UnknownCall`.
pub async fn run_mac_without_vocabulary_header_closes_reopens_and_lists_closed(
    fixture: &impl PortableSessionFixture,
) -> Result<()> {
    let org = fixture.organization_id()?;
    let workspace = fixture.workspace_id()?;
    let mac = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xf501), true)
        .await?;

    let mut socket = fixture
        .connect_machine_with_headers(&mac.bearer, &[])
        .await?;
    let session = register_ordinary(
        &mut socket,
        &org,
        &workspace,
        &mac,
        "v0-close-reopen-target",
        0xf510,
    )
    .await?;

    // 1. Close while open -> Closed.
    let close_req = || CloseFleetSession {
        caller: SessionCloseCaller::RouterOperator {},
        target: CloseSessionTarget::CentralId {
            session_id: session.central_session_id.clone(),
            attachment_generation: session.generation,
        },
    };
    let raw =
        call_central::<CloseSessionRpc>(&mut socket, org.clone(), close_req(), 0xf520).await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!("close without vocabulary header was refused: {raw:?}").into());
    };
    let envelope = CloseSessionRpc::take_reply(reply).ok_or("unexpected close reply variant")?;
    assert!(
        matches!(
            &envelope.body,
            CloseFleetSessionReply::Closed { central_session_id, .. }
                if central_session_id == &session.central_session_id
        ),
        "expected Closed, got {:?}",
        envelope.body
    );

    // 2. Close again while closed -> AlreadyClosed.
    let raw =
        call_central::<CloseSessionRpc>(&mut socket, org.clone(), close_req(), 0xf522).await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!("repeat close without header was refused: {raw:?}").into());
    };
    let envelope = CloseSessionRpc::take_reply(reply).ok_or("unexpected repeat close reply")?;
    assert!(
        matches!(
            &envelope.body,
            CloseFleetSessionReply::AlreadyClosed { central_session_id, .. }
                if central_session_id == &session.central_session_id
        ),
        "expected AlreadyClosed, got {:?}",
        envelope.body
    );

    // 3. List closed sessions -> includes our closed session.
    let list_req = || ClosedMachineSessions {
        after_closed_at: None,
        after_session_id: None,
        limit: EndedSessionsPageLimit::default(),
    };
    let raw =
        call_central::<ListClosedMachineSessionsRpc>(&mut socket, org.clone(), list_req(), 0xf524)
            .await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(
            format!("listClosedMachineSessions without header was refused: {raw:?}").into(),
        );
    };
    let page = ListClosedMachineSessionsRpc::take_reply(reply)
        .ok_or("unexpected listClosedMachineSessions reply")?
        .body;
    assert!(
        page.sessions
            .iter()
            .any(|row| row.central_session_id == session.central_session_id),
        "closed session missing from page: {page:?}"
    );
    assert_eq!(page.next, None);

    // 4. Reopen -> Reopened.
    let reopen_req = || ReopenFleetSession {
        caller: SessionCloseCaller::RouterOperator {},
        target: ReopenSessionTarget::CentralId {
            session_id: session.central_session_id.clone(),
            attachment_generation: session.generation,
        },
    };
    let raw =
        call_central::<ReopenSessionRpc>(&mut socket, org.clone(), reopen_req(), 0xf526).await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!("reopen without vocabulary header was refused: {raw:?}").into());
    };
    let envelope = ReopenSessionRpc::take_reply(reply).ok_or("unexpected reopen reply")?;
    assert!(
        matches!(
            &envelope.body,
            ReopenFleetSessionReply::Reopened { central_session_id, .. }
                if central_session_id == &session.central_session_id
        ),
        "expected Reopened, got {:?}",
        envelope.body
    );

    // 5. Repeat reopen while open -> AlreadyOpen.
    let raw =
        call_central::<ReopenSessionRpc>(&mut socket, org.clone(), reopen_req(), 0xf528).await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!("repeat reopen without header was refused: {raw:?}").into());
    };
    let envelope = ReopenSessionRpc::take_reply(reply).ok_or("unexpected repeat reopen reply")?;
    assert!(
        matches!(
            &envelope.body,
            ReopenFleetSessionReply::AlreadyOpen { central_session_id, .. }
                if central_session_id == &session.central_session_id
        ),
        "expected AlreadyOpen, got {:?}",
        envelope.body
    );

    // 6. Close again after reopen -> Closed.
    let raw =
        call_central::<CloseSessionRpc>(&mut socket, org.clone(), close_req(), 0xf52a).await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!("second close without header was refused: {raw:?}").into());
    };
    let envelope = CloseSessionRpc::take_reply(reply).ok_or("unexpected second close reply")?;
    assert!(
        matches!(
            &envelope.body,
            CloseFleetSessionReply::Closed { central_session_id, .. }
                if central_session_id == &session.central_session_id
        ),
        "expected Closed after reopen, got {:?}",
        envelope.body
    );

    // 7. List closed sessions again -> includes our closed session.
    let raw =
        call_central::<ListClosedMachineSessionsRpc>(&mut socket, org.clone(), list_req(), 0xf52c)
            .await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!(
            "second listClosedMachineSessions without header was refused: {raw:?}"
        )
        .into());
    };
    let page = ListClosedMachineSessionsRpc::take_reply(reply)
        .ok_or("unexpected second listClosedMachineSessions reply")?
        .body;
    assert!(
        page.sessions
            .iter()
            .any(|row| row.central_session_id == session.central_session_id),
        "re-closed session missing from page: {page:?}"
    );
    Ok(())
}
