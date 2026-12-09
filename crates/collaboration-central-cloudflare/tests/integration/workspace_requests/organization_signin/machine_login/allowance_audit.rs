use super::support::*;
use futures_util::SinkExt;
use reqwest_websocket::Message;

/// One audit page of 100 read by an auditor on a fresh person link; returns the
/// call's typed result (answered body or refusal).
async fn change_page(fixture: &MachineFixture) -> Result<Value> {
    let now = fixture.now();
    let mut auditor = signed::Person::owner(ORG, now)?;
    auditor.permissions = vec!["organization:readAudit".to_owned()];
    auditor.second_factor_at = None;
    let client = crate::workspace_requests::support::http_client_builder()
        .no_proxy()
        .build()?;
    let url = format!(
        "{}/v1/organizations/{ORG}/ws/web",
        fixture.inner.host.public_origin()
    );
    let mut socket = signed::person_link::dial(
        &client,
        &url,
        &signed::person_link::person_link_bearer(&auditor, now, 100, 140)?,
    )
    .await?;
    let correlation_id = "019f0000-0000-7000-8000-00000000cf99";
    let frame = json!({"kind":"callCentral","correlationId":correlation_id,"request":{
        "call":"readOrganizationChangeRecords","envelope":{"target":ORG,"body":{"limit":100}}
    }});
    socket.send(Message::Text(frame.to_string())).await?;
    let Message::Text(reply) = signed::person_link::read(&mut socket, "audit page").await? else {
        return Err("the audit page was not a text frame".into());
    };
    let reply: Value = serde_json::from_str(&reply)?;
    if reply.get("correlationId") != Some(&json!(correlation_id)) {
        return Err(format!("the audit page lost its correlation: {reply}").into());
    }
    Ok(reply.get("result").cloned().unwrap_or(Value::Null))
}

fn page_body(result: &Value) -> Result<&Value> {
    if result.get("kind") != Some(&json!("answered")) {
        return Err(format!("the audit page was not answered: {result}").into());
    }
    result
        .pointer("/reply/envelope/body")
        .ok_or_else(|| "the answered audit page has no body".into())
}

#[tokio::test]
async fn person_link_change_page_decodes_machine_allowances_and_rejects_corrupt_rows() -> Result<()>
{
    let fixture = MachineFixture::new().await?;
    let schema = fixture.rows("PRAGMA table_info(login_machines)").await?;
    if schema.is_empty()
        || schema
            .iter()
            .any(|row| row.get(1) == Some(&text("allowed_workspaces")))
    {
        return Err("fresh machine schema must exclude the retired live allowance column".into());
    }
    verify_change_page(fixture, None).await
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "The upgraded store must provision through the real private route."
)]
#[tokio::test]
async fn allowance_audit_upgrade_preserves_the_preexisting_record_and_uses_the_same_page_contract()
-> Result<()> {
    let fixture = MachineFixture {
        inner: super::super::support::Fixture::new_before_allowance_audit().await,
    };
    assert_eq!(fixture.inner.provision().await.0, 200);
    seed_workspaces(&fixture).await?;
    verify_change_page(fixture, Some("audit-before-upgrade")).await
}

async fn verify_change_page(fixture: MachineFixture, legacy_request: Option<&str>) -> Result<()> {
    fixture.inner.floors().await;
    let request = approval(
        0xcf41,
        INSTALLATION,
        "Allowance audit",
        &[WORKSPACE],
        fixture.now(),
    );
    let (status, approved) = fixture.post(DEVICE, &request).await?;
    assert_eq!(status, 200);
    assert_eq!(
        approved.get("result").and_then(Value::as_str),
        Some("approved")
    );

    let answered = change_page(&fixture).await?;
    let reply = page_body(&answered)?.clone();
    assert_eq!(reply.get("result"), Some(&json!("records")));
    let records = reply
        .get("records")
        .and_then(Value::as_array)
        .ok_or("records missing")?;
    let provisioning = records
        .iter()
        .find(|record| {
            record.get("kind").and_then(Value::as_str) == Some("organizationProvisioned")
        })
        .ok_or("flat provisioning record missing")?;
    assert_eq!(
        provisioning.get("targetId").and_then(Value::as_str),
        Some(ORG)
    );
    if let Some(request_id) = legacy_request {
        assert!(records.contains(&json!({
            "id":"01890f2e-7b4c-7cc0-98c4-000000000023",
            "requestId":request_id,"kind":"workspaceCreated",
            "origin":{"kind":"automatic"},"targetId":WORKSPACE,"createdAtMillis":1000
        })));
    }
    let allowance = records
        .iter()
        .find(|record| {
            record.get("kind").and_then(Value::as_str) == Some("machineAllowanceChanged")
        })
        .ok_or("typed allowance record missing")?;
    assert_eq!(
        allowance.get("machineId").and_then(Value::as_str),
        Some(INSTALLATION)
    );
    assert_eq!(
        allowance.get("workspaceId").and_then(Value::as_str),
        Some(WORKSPACE)
    );
    assert_eq!(
        allowance.get("state").and_then(Value::as_str),
        Some("active")
    );
    assert_eq!(
        allowance.get("requestId"),
        Some(&json!(format!(
            "{}:machineAllowanceChanged:{WORKSPACE}",
            id(0xcf41)
        )))
    );
    assert!(allowance.get("targetId").is_none());

    for (corrupt, restore, restored) in [
        (
            "UPDATE signin_change_records SET workspace_id=NULL WHERE kind='machineAllowanceChanged'",
            "UPDATE signin_change_records SET workspace_id=? WHERE kind='machineAllowanceChanged'",
            central_storage::SqlValue::Text(WORKSPACE.to_owned()),
        ),
        (
            "UPDATE signin_change_records SET allowance_state=NULL WHERE kind='machineAllowanceChanged'",
            "UPDATE signin_change_records SET allowance_state=? WHERE kind='machineAllowanceChanged'",
            central_storage::SqlValue::Text("active".to_owned()),
        ),
        (
            "UPDATE signin_change_records SET allowance_state='unknown' WHERE kind='machineAllowanceChanged'",
            "UPDATE signin_change_records SET allowance_state=? WHERE kind='machineAllowanceChanged'",
            central_storage::SqlValue::Text("active".to_owned()),
        ),
        (
            "UPDATE signin_change_records SET allowance_state='active' WHERE kind='organizationProvisioned'",
            "UPDATE signin_change_records SET allowance_state=? WHERE kind='organizationProvisioned'",
            central_storage::SqlValue::Null,
        ),
    ] {
        fixture.execute(corrupt, vec![]).await?;
        assert_eq!(
            change_page(&fixture).await?,
            json!({"kind":"refused","reason":{"kind":"centralFault"}}),
            "{corrupt}"
        );
        fixture.execute(restore, vec![restored]).await?;
    }
    assert_eq!(change_page(&fixture).await?, answered);
    fixture.close().await
}
