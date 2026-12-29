use super::*;

#[tokio::test]
async fn mail_approval_and_renewal_finish_beside_a_blocked_workspace_drain() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let runtime = fixture.runtime();
    let mut link = ConnectedLink::open_with_session(&fixture).await?;
    let organization = &fixture.organization;
    let (id, held) = hold_workspace_drain(&fixture, &mut link).await?;
    request(DueReplyRoute::MailLink, &fixture, &mut link).await?;
    let socket = &mut link.socket;
    use central_link_protocol::{TokenRenewalResult, approval_rpc::RegisterRunReply};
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
    super::super::renewal::advance(&fixture, 1).await?;
    let frame = super::super::renewal::renew(
        "019f0000-0000-7000-8000-00000000c932",
        &super::super::renewal::fresh(&fixture, 1, 601)?,
    )?;
    let answer = super::super::renewal::renewal(&mut link, frame).await?;
    if !matches!(answer, TokenRenewalResult::Renewed { .. }) {
        return Err("renewal did not finish while drain held".into());
    }
    runtime.release_engine(held).await;
    let _: bool = runtime.control("until-reply-drains-settle", &()).await?;
    link.close().await?;
    let rows = runtime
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

async fn hold_workspace_drain(
    fixture: &Fixture,
    link: &mut ConnectedLink,
) -> Result<(workspace_ids::WorkspaceId, u64)> {
    let runtime = fixture.runtime();
    let exchange = link
        .call(WorkspaceRequest {
            workspace_id: None,
            request_id: Some("019f0000-0000-7000-8000-00000000c931".parse()?),
            operation: WorkspaceOperation::CreateWorkspace {
                name: "Held drain".to_owned().try_into()?,
            },
        })
        .await?;
    let workspace_model::WorkspaceResult::Done(
        workspace_model::WorkspaceAnswer::WorkspaceCreated { workspace },
    ) = &super::super::workspace_reply(&exchange.reply)?.result
    else {
        return Err("workspace creation failed".into());
    };
    let id = workspace.workspace_id.clone();
    crate::workspace_requests::engine_v2_support::seed_workspace_drain(
        &runtime,
        &id,
        fixture.clock.utc_now(),
    )
    .await;
    let held = runtime.hold_engine("afterEngineLoad", id.as_str()).await;
    sign_in_digest(fixture).await?;
    runtime.until_held_engine(held).await;
    Ok((id, held))
}

#[tokio::test]
async fn workerd_live_and_renewed_approval_endings_finish_during_a_blocked_drain() {
    use collaboration_central_conformance::parent_approval_scenarios::missed_ending_offer_scenarios::approvals_during_blocked_drain;
    let fixture = Fixture::with_production_dispatcher()
        .await
        .expect("start Worker fixture");
    let runtime = fixture.runtime();
    let mut link = ConnectedLink::open_with_session(&fixture)
        .await
        .expect("connect session");
    let (id, held) = hold_workspace_drain(&fixture, &mut link)
        .await
        .expect("hold drain");
    let observed = approvals_during_blocked_drain(&fixture, &mut link.socket, &id, async || {
        runtime.release_engine(held).await;
        let settled: bool = runtime.control("until-reply-drains-settle", &()).await?;
        assert!(settled);
        Ok(())
    })
    .await;
    link.close().await.expect("close link");
    fixture.close().await.expect("close Worker fixture");
    observed.expect("Worker scenario");
}
