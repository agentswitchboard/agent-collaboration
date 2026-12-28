use super::*;

async fn private_reply(
    fixture: &Fixture,
) -> Result<(reqwest::StatusCode, reqwest::header::HeaderMap, Vec<u8>)> {
    use central_link_protocol::mcp_control_plane_rpc::MCP_PORTAL_ROUTE;
    // The portal returns buffered JSON. The sign-in adapter has already
    // converted its body to a stream by the time the Worker sees it.
    let response = fixture.client.post(format!("{}{MCP_PORTAL_ROUTE}",fixture.host.signin_origin()))
        .json(&serde_json::json!({
            "organizationId": fixture.organization,
            "call": {"operation":"pollDecision","operationId":"019f0000-0000-7000-8000-00000000c7a1","centralPollToken":"not-a-token"}
        }))
        .send().await?.error_for_status()?;
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.bytes().await?.to_vec();
    if status != reqwest::StatusCode::OK
        || bytes.is_empty()
        || headers
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            != Some(bytes.len().to_string().as_str())
    {
        return Err("expected a complete private reply with an exact Content-Length".into());
    }
    Ok((status, headers, bytes))
}

#[tokio::test]
async fn private_reply_preserves_status_headers_and_bytes_when_due_work_follows() -> Result<()> {
    let fixture = Fixture::new().await?;
    let runtime = fixture.runtime();
    let before: (u64, u64) = runtime.control("raw-reply-due-activity", &()).await?;
    let idle = private_reply(&fixture).await?;
    if runtime
        .control::<(u64, u64)>("raw-reply-due-activity", &())
        .await?
        != before
    {
        return Err("idle reply scheduled work".into());
    }
    let key: uuid::Uuid = "019f0000-0000-7000-8000-00000000db35".parse()?;
    let due = fixture.clock.utc_now() + chrono::Duration::seconds(5);
    if !matches!(
        runtime
            .seed_probe(SeedProbe {
                key,
                group: key,
                due: Some(due),
                claim: key.to_string()
            })
            .await?,
        BatchOutcome::Applied { .. }
    ) {
        return Err("due probe was not stored".into());
    }
    let _: bool = runtime.control("hold-central", &BEFORE_DEFERRED).await?;
    let active = private_reply(&fixture).await?;
    let _: bool = runtime
        .control("until-held-central", &BEFORE_DEFERRED)
        .await?;
    let _: bool = runtime.control("release-central", &BEFORE_DEFERRED).await?;
    let _: bool = runtime.control("until-reply-drains-settle", &()).await?;
    if runtime
        .control::<(u64, u64)>("raw-reply-due-activity", &())
        .await?
        != (before.0 + 1, 0)
    {
        return Err("expected one completed reply task".into());
    }
    fixture.close().await?;
    if idle != active {
        return Err("due work changed the private reply status, headers or bytes".into());
    }
    Ok(())
}
