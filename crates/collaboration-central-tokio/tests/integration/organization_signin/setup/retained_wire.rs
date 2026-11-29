use super::support::*;
use serde_json::json;

#[expect(
    clippy::panic_in_result_fn,
    reason = "Corrupt retained answers must fail through the real person link without committing effects."
)]
#[tokio::test]
async fn corrupt_retained_answer_is_unavailable_without_any_replay_effect() -> Result {
    let fixture = Fixture::new().await?;
    fixture.ready().await?;
    let owner = signed::Person::owner(A, signed::NOW_SECONDS)?;
    let operation = "019f0000-0000-7000-8000-00000000d7f3";
    assert_eq!(
        create(
            &fixture,
            &owner,
            operation,
            "Validated retained",
            "description",
        )
        .await?,
        created(operation, "Validated retained", "description")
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
    let mut unknown_view = good.clone();
    unknown_view["workspace"]["futureViewField"] = json!({"revision":2});
    invalid.push(serde_json::to_string_pretty(&unknown_view)?);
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
            .apply(
                A,
                "UPDATE runtime_request_log SET answer=? WHERE request_id=?",
                vec![text(encoded), text(operation)],
            )
            .await?;
        let before = all_effects(&fixture).await?;
        let reply = fixture
            .person_call(
                &owner,
                "createOrganizationWorkspace",
                json!({"operationId":operation,"name":"Validated retained","description":"description"}),
            )
            .await?;
        assert_eq!(
            reply,
            json!({"kind":"refused","reason":{"kind":"centralFault"}})
        );
        assert!(
            all_effects(&fixture).await? == before,
            "invalid retained answer committed an effect"
        );
    }
    fixture.close().await
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Another valid representation of a real retained answer replays its decision."
)]
#[tokio::test]
async fn another_valid_retained_representation_replays_its_decision() -> Result {
    let fixture = Fixture::new().await?;
    fixture.ready().await?;
    let owner = signed::Person::owner(A, signed::NOW_SECONDS)?;
    let operation = "019f0000-0000-7000-8000-00000000d7f1";
    let first = create(&fixture, &owner, operation, "Stored wire", "Retained text").await?;
    assert_eq!(first, created(operation, "Stored wire", "Retained text"));
    let retained = format!(
        "\n {{ \"workspace\" : {{ \"state\":\"active\", \"description\":\"Retained text\", \"name\":\"Stored wire\", \"workspaceId\":\"{operation}\" }}, \"result\" : \"applied\" }} \t"
    );
    fixture
        .apply(
            A,
            "UPDATE runtime_request_log SET answer=? WHERE request_id=?",
            vec![text(&retained), text(operation)],
        )
        .await?;
    let before = durable_effects(&fixture).await?;
    assert_eq!(
        create(&fixture, &owner, operation, "Stored wire", "Retained text").await?,
        first
    );
    assert!(
        durable_effects(&fixture).await? == before,
        "replay rewrote a retained outcome or business row"
    );
    fixture.close().await
}
