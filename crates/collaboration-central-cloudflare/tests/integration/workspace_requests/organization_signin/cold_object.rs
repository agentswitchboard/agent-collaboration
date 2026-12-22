//! Cold organization requests on the real Worker, with no setup fetch on Central.
use super::person_link_edges::{WorkerdEdgeHost, run_on};
use super::support::{DIGEST, FIXTURE_MACHINE, Fixture, ORG};
use super::ticket_authority_edges::{dial_machine, ticket_keks};
use crate::workspace_requests::workerd_host::{AlarmReceipt, AlarmReceiptResult, RemoteRuntime};
use central_link_protocol::{
    DataFrame, FrameDirection, LinkFrame, decode_text, encode_text,
    ticket_authority_feed::{SubscribeTicketAuthority, TicketAuthorityRefusal},
};
use central_storage::{BatchOutcome, StoreFailure};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    signin_fixtures::{self as signed, NOW_SECONDS, Person, fresh_request_id, person_link::read},
};
use collaboration_central_core::org_kek_fence::{OrgFloorState, OrgKekFenceError};
use futures_util::SinkExt;
use reqwest_websocket::{Message, WebSocket};
use serde_json::{Value, json};

fn persistence() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir()
        .unwrap()
}

async fn drive_alarm(fixture: &Fixture) {
    let runtime = fixture.host.cold_runtime(&fixture.org);
    runtime.after_event().await.unwrap();
    let receipt: AlarmReceipt = runtime.control("raw-alarm-status", &()).await.unwrap();
    assert_eq!(receipt.organization.as_ref(), Some(&fixture.org));
    assert!(matches!(receipt.result, AlarmReceiptResult::Applied { .. }));
}

async fn create_and_list_workspace(fixture: &Fixture) -> Result<()> {
    let owner = Person::owner(ORG, NOW_SECONDS)?;
    let operation = fresh_request_id(NOW_SECONDS)?;
    let created = fixture
        .person_answer(
            &owner,
            "createOrganizationWorkspace",
            json!({"operationId":operation,"name":"Ledger outage","description":""}),
        )
        .await?;
    let page = fixture
        .person_answer(
            &owner,
            "listOrganizationWorkspaces",
            json!({"operationId":fresh_request_id(NOW_SECONDS)?,"after":null,"limit":10}),
        )
        .await?;
    let expected =
        json!({"workspaceId":operation,"name":"Ledger outage","description":"","state":"active"});
    if created != json!({"result":"created","workspace":expected})
        || page
            != json!({"workspaces":[{"workspace":expected,"callerMembership":"activeManager"}],"next":null})
    {
        return Err("workspace creation and listing disagreed during the ledger outage".into());
    }
    Ok(())
}

async fn read_feed_frame(socket: &mut WebSocket) -> Result<LinkFrame> {
    let Message::Text(text) = read(socket, "ticket authority feed").await? else {
        return Err("ticket authority link closed".into());
    };
    Ok(decode_text(&text, FrameDirection::ToRouter)?)
}

async fn read_floor(host: &WorkerdEdgeHost) -> Result<reqwest::Response> {
    Ok(host
        .public_client
        .post(format!(
            "{}/test-support/ticket-custody/org/{ORG}/read-floor",
            host.inner.host.public_origin(),
        ))
        .json(&())
        .send()
        .await?)
}

#[tokio::test]
async fn p0_2_cold_org_non_custody_survives_kek_ledger_outage_while_custody_and_ticket_port_fail_closed()
 {
    let directory = persistence();
    let fixture = Fixture::cold_persistent(directory.path(), &ticket_keks()).await;
    run_on(fixture, async |host| {
        // Toggle before even the first clock or provisioning request. The KEK
        // comes from the host binding, so no custody setup can warm the gate.
        assert_eq!(host.custody("ledger", "set-ledger-unavailable", &json!(true)).await?, true);
        let fixture = &host.inner;
        assert_eq!(fixture.provision().await, (200, json!({"result":"provisioned"})));
        fixture.floors().await;
        create_and_list_workspace(fixture).await?;
        drive_alarm(fixture).await;

        let token = signed::enroll_another_machine(
            &host.public_client, &fixture.host.signin_origin(), ORG, FIXTURE_MACHINE,
            &fresh_request_id(NOW_SECONDS)?, NOW_SECONDS,
        ).await?;
        let url = format!("{}/v1/organizations/{ORG}/link", fixture.host.public_origin());
        let mut socket = dial_machine(host, &url, &token).await?;
        let sync_id = fresh_request_id(NOW_SECONDS)?.parse::<workspace_ids::TicketAuthoritySyncId>()?;
        let subscribe = Message::Text(encode_text(
            &LinkFrame::Data(DataFrame::SubscribeTicketAuthority(SubscribeTicketAuthority {
                sync_id: sync_id.clone(),
                target_machine_id: FIXTURE_MACHINE.parse()?,
            })),
            FrameDirection::ToCentral,
        )?);

        let denied = read_floor(host).await?;
        assert_eq!(denied.status(), 503);
        assert_eq!(denied.text().await?, "kek floor sync unavailable");
        socket.send(subscribe.clone()).await?;
        assert!(matches!(read_feed_frame(&mut socket).await?,
            LinkFrame::Data(DataFrame::TicketAuthorityRefused(refused))
            if refused.sync_id == sync_id && matches!(refused.reason, TicketAuthorityRefusal::Unavailable {})
        ));

        assert_eq!(host.custody("ledger", "set-ledger-unavailable", &json!(false)).await?, true);
        let recovered = read_floor(host).await?;
        assert_eq!(recovered.status(), 200);
        let floor = recovered.json::<std::result::Result<Option<OrgFloorState>, OrgKekFenceError>>().await?;
        assert_eq!(floor, Ok(Some(OrgFloorState {
            kek_commit_floor_generation: 0, needs_resweep: false,
        })));
        socket.send(subscribe).await?;
        assert!(matches!(read_feed_frame(&mut socket).await?,
            LinkFrame::Data(DataFrame::RevocationSyncChunk(chunk))
            if chunk.sync_id == sync_id && chunk.is_last_chunk && !chunk.floors.is_empty()
        ));
        assert!(matches!(read_feed_frame(&mut socket).await?,
            LinkFrame::Data(DataFrame::RevocationSyncReady(ready)) if ready.sync_id == sync_id
        ));
        Ok(())
    }).await.unwrap();
}

async fn assert_counts(runtime: &RemoteRuntime, migrations: usize, reads: usize) {
    let counters: Value = runtime
        .control("raw-cold-cache-counters", &())
        .await
        .unwrap();
    assert_eq!(
        counters,
        json!({"migrateRuns":migrations,"orgIdentityReads":reads})
    );
}

async fn set_stamp(runtime: &RemoteRuntime, org: &str, statement: &str) {
    let result: std::result::Result<BatchOutcome, StoreFailure> = runtime
        .control("raw-set-stamps", &[(org, statement)])
        .await
        .unwrap();
    assert!(matches!(result, Ok(BatchOutcome::Applied { .. })));
}

async fn assert_digest(fixture: &Fixture, statement: &str) {
    let (status, body) = fixture.post(DIGEST, &json!({"organizationId":ORG})).await;
    assert_eq!(status, 200);
    assert_eq!(body["digest"], signed::digest(statement));
}

#[tokio::test]
async fn p1_1_central_object_caches_migrate_and_stamped_org_identity_across_hot_requests() {
    let directory = persistence();
    let fixture = Fixture::cold_persistent(directory.path(), &ticket_keks()).await;
    let runtime = fixture.host.cold_runtime(&fixture.org);
    let stamp = signed::stamp(ORG, NOW_SECONDS).unwrap();

    assert_eq!(
        fixture.provision_statement(&stamp).await,
        (200, json!({"result":"provisioned"}))
    );
    assert_counts(&runtime, 1, 1).await;
    assert_digest(&fixture, &stamp).await;
    assert_counts(&runtime, 1, 2).await;
    for _ in 0..3 {
        assert_digest(&fixture, &stamp).await;
    }
    drive_alarm(&fixture).await;
    assert_counts(&runtime, 1, 2).await;

    let other = "019f0000-0000-7000-8000-00000000d299";
    set_stamp(&runtime, other, &signed::stamp(other, NOW_SECONDS).unwrap()).await;
    assert_eq!(
        fixture.post(DIGEST, &json!({"organizationId":ORG})).await,
        (503, Value::Null)
    );
    assert_counts(&runtime, 1, 3).await;
    set_stamp(&runtime, ORG, &stamp).await;
    drop(runtime);
    fixture.close().await;

    let reopened = Fixture::cold_persistent(directory.path(), &ticket_keks()).await;
    let runtime = reopened.host.cold_runtime(&reopened.org);
    assert_counts(&runtime, 0, 0).await;
    assert_digest(&reopened, &stamp).await;
    assert_digest(&reopened, &stamp).await;
    assert_counts(&runtime, 1, 1).await;
    reopened.close().await;
}
