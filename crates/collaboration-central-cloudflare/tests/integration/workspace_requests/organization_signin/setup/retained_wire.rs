//! A retained create answer replays only when it decodes as this create's decision.
use super::support::*;

#[expect(
    clippy::panic_in_result_fn,
    reason = "Corrupt retained answers must fail through the real person link without committing effects."
)]
#[tokio::test]
async fn corrupt_retained_answer_is_unavailable_without_any_replay_effect() -> Result<()> {
    let fixture = ready().await;
    let owner = signed::Person::owner(ORG, NOW_SECONDS)?;
    let operation = operation(0x7f3);
    assert_eq!(
        create(
            &fixture,
            &owner,
            &operation,
            "Validated retained",
            "description"
        )
        .await?,
        created(&operation, "Validated retained", "description")
    );
    let good = json!({"result":"applied","workspace":{
        "workspaceId":operation,"name":"Validated retained","description":"description","state":"active"
    }});
    let mut invalid = vec![
        "not JSON".to_owned(),
        json!({"result":"records","records":[]}).to_string(),
        json!({"result":"refused","reason":"notPermitted"}).to_string(),
    ];
    let mut unknown_top = good.clone();
    unknown_top["futureEnvelope"] = json!(true);
    invalid.push(unknown_top.to_string());
    invalid
        .push(json!({"result":"refused","reason":"nameInUse","futureEnvelope":true}).to_string());
    for (field, value) in [
        ("workspaceId", json!("019f0000-0000-7000-8000-00000000d7f4")),
        ("name", json!("Other name")),
        ("description", json!("Other description")),
        ("state", json!("archived")),
    ] {
        let mut changed = good.clone();
        changed["workspace"][field] = value;
        invalid.push(changed.to_string());
    }
    for encoded in invalid {
        fixture
            .execute(
                "UPDATE runtime_request_log SET answer=? WHERE request_id=?",
                vec![text(encoded), text(&operation)],
            )
            .await;
        let before = all_effects(&fixture).await;
        let reply = fixture
            .person_call(
                &owner,
                "createOrganizationWorkspace",
                json!({"operationId":operation,"name":"Validated retained","description":"description"}),
            )
            .await?;
        assert_eq!(reply, central_fault());
        assert!(
            all_effects(&fixture).await == before,
            "invalid retained answer committed an effect"
        );
    }
    fixture.close().await;
    Ok(())
}
