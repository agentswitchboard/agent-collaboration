use super::*;

async fn private_reply(
    fixture: &Fixture,
) -> Result<(reqwest::StatusCode, reqwest::header::HeaderMap, Vec<u8>)> {
    let response = reqwest::Client::builder()
        .no_proxy()
        .unix_socket(fixture.signin_socket.clone())
        .build()?
        .post(format!(
            "http://central{ORGANIZATION_STATEMENT_DIGEST_ROUTE}"
        ))
        .json(&fleet_contracts::ReadOrganizationStatementDigest {
            organization_id: fixture.organization_id.clone(),
        })
        .send()
        .await?
        .error_for_status()?;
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
    let fixture = start_fixture().await?;
    let runtime = fixture.host.central(&fixture.organization_id).await?;
    let pauses = runtime.runtime().pause_points();
    let before = pauses.central_count(PausePoint::BeforeDeferredDueWork);
    let mut idle = private_reply(&fixture).await?;
    runtime.runtime().until_reply_drains_settle().await;
    if pauses.central_count(PausePoint::BeforeDeferredDueWork) != before {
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
    let mut held = pauses.hold_central(PausePoint::BeforeDeferredDueWork);
    let mut active = private_reply(&fixture).await?;
    held.until_held().await;
    held.release();
    runtime.runtime().until_reply_drains_settle().await;
    // Hyper stamps each write with its own Date. Compare its presence and
    // every application and framing header without reading the wall clock.
    if idle.1.remove(reqwest::header::DATE).is_some()
        != active.1.remove(reqwest::header::DATE).is_some()
    {
        return Err("Date header presence changed".into());
    }
    fixture.close().await?;
    if idle != active {
        return Err("due work changed the private reply status, headers or bytes".into());
    }
    Ok(())
}
