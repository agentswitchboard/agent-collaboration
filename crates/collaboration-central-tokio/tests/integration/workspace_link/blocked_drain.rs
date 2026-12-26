use super::*;

#[tokio::test]
async fn mail_approval_and_renewal_finish_beside_a_blocked_workspace_drain() -> Result<()> {
    use super::super::link_support::{created_workspace, workspace_reply};
    use central_link_protocol::LinkFrame;
    let fixture = collaboration_central_tokio::test_support::start_session_link_fixture(
        super::super::fixture::signed_clock()?,
    )
    .await?;
    let organization = &fixture.organization_id;
    let runtime = fixture.host.central(organization).await?;
    let (mut client, attempt, mut link, _) = connect_client(&fixture, &fixture.token).await?;
    let proof = register_fixture_caller(&fixture, &mut link).await?;
    let frame = proved_request(
        &mut client,
        create_workspace("019f0000-0000-7000-8000-00000000c931", "Held drain")?,
        &proof,
    )?;
    send(&mut link, &frame).await?;
    let (_, reply) = workspace_reply(&mut client, &attempt, &mut link).await?;
    let id = created_workspace(&reply)?.workspace_id;
    crate::workspace_requests::engine_v2_support::seed_workspace_drain(
        &runtime,
        &id,
        fixture.clock.utc_now(),
    )
    .await;
    let mut held = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::AfterEngineLoad, id.as_str());
    sign_in_digest(&fixture).await?;
    held.until_held().await;
    request(
        DueReplyRoute::MailLink,
        &fixture,
        &proof,
        &mut client,
        &attempt,
        &mut link,
    )
    .await?;
    let socket = &mut link;
    use central_link_protocol::{DataFrame, TokenRenewalResult, approval_rpc::RegisterRunReply};
    use collaboration_central_conformance::approval_link_scenarios::{
        ROUTER_RUN, bound_provider, provider_ask, raise, register_run, require_receipt,
    };
    let run = ROUTER_RUN.parse()?;
    if !matches!(
        register_run(socket, organization, &run).await?,
        RegisterRunReply::Registered {}
    ) {
        return Err("run registration refused while drain held".into());
    }
    let provider = bound_provider(socket, organization).await?;
    let approval = provider_ask(&run, &provider, 777)?;
    require_receipt(raise(socket, organization, approval).await?)?;
    fixture.clock.advance(std::time::Duration::from_secs(1))?;
    let correlation_id =
        "019f0000-0000-7000-8000-00000000c932".parse::<central_link_protocol::CorrelationId>()?;
    let token = fixture.mint_machine_token().await?;
    send(
        socket,
        &LinkFrame::Data(DataFrame::RenewMachineToken {
            correlation_id: correlation_id.clone(),
            token: token.try_into()?,
        }),
    )
    .await?;
    if !matches!(receive(socket).await?,LinkFrame::Data(DataFrame::MachineTokenRenewal{correlation_id:id,result:TokenRenewalResult::Renewed{..}}) if id==correlation_id)
    {
        return Err("renewal did not finish while drain held".into());
    }
    held.release();
    runtime.runtime().until_reply_drains_settle().await;
    let rows = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT drain_due_at FROM mail_workspace_drains WHERE workspace_id=?",
            args: vec![SqlValue::Text(id.to_string())],
        })
        .await?
        .rows;
    if rows != [vec![SqlValue::Null]] {
        return Err("the released drain did not finish".into());
    }
    fixture.close().await?;
    Ok(())
}
