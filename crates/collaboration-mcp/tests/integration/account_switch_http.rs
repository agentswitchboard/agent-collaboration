use super::{CommandRig, OWNER, ReadTicketFixture, WorkspacePermissions, json, ticket, v7};
use codex_router_core::{ids::AccountId, provider::Provider};
use codex_router_state::{
    account::{AccountRecord, AccountStatus},
    sqlite::AsyncSqliteStateStore,
};
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess, SessionRef};
use std::sync::Arc;
use switchboard_session_command_service::AccountSwitchRuntime;
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderSessionRecord;

#[tokio::test]
async fn claude_manual_pin_crosses_http_and_two_sqlite_stores_once()
-> Result<(), Box<dyn std::error::Error>> {
    exercise_switch(None).await
}
#[tokio::test]
async fn pending_switch_outlives_ticket_but_not_revocation()
-> Result<(), Box<dyn std::error::Error>> {
    for revoked in [false, true] {
        exercise_switch(Some(revoked)).await?;
    }
    Ok(())
}

async fn exercise_switch(long_turn: Option<bool>) -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let service = "00000000-0000-4000-8000-000000000001";
    let target: SessionRef = serde_json::from_value(
        json!({"endpoint":{"serviceId":service,"endpointId":"claude-local"},"sessionId":"in-workspace"}),
    )?;
    let owner = ProviderIdentity::try_human("fixture-owner".to_string())?;
    let mut store =
        ProviderOperationStore::open(&root.path().join("provider-operations.sqlite")).await?;
    store
        .record_session(&ProviderSessionRecord {
            target,
            desired_state: Default::default(),
            antigravity_account_id: None,
            working_directory: "/private/fixture-path".to_owned().try_into()?,
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: owner.clone(),
            approver: owner,
            updated_at_ms: 1,
            resume: Default::default(),
        })
        .await?;
    let proxy = AsyncSqliteStateStore::open(&codex_router_state::provider_proxy_database_path(
        root.path(),
    ))
    .await?;
    for name in ["alpha", "beta"] {
        proxy
            .upsert_account(
                &AccountRecord::new(
                    Provider::Claude,
                    AccountId::new(name)?,
                    name,
                    AccountStatus::Enabled,
                )
                .with_active_credential_generation(1),
            )
            .await?;
    }
    proxy
        .force_rebind_session_account_affinity(
            Provider::Claude,
            "in-workspace",
            &AccountId::new("alpha")?,
            1,
        )
        .await?;
    let feed = ReadTicketFixture::synced(1);
    let clock = feed.clock.clone();
    let gate = feed.gate.clone();
    proxy
        .mark_route_band_quota_exhausted(&AccountId::new("beta")?, "claude_messages", 1_800_000_000)
        .await?;
    let store = Arc::new(tokio::sync::Mutex::new(store));
    let hub = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
        feed.clock.clone(),
        Arc::new(collaboration_service::StoreRegistrationScopeLookup::new(
            Arc::new(switchboard_session_store::SharedSessionStore::new(
                store.clone(),
            )),
        )),
    ));
    let runtime =
        AccountSwitchRuntime::new(root.path().into(), root.path().into(), true, store.clone())
            .with_hub(hub.clone());
    let rig = CommandRig::configured(feed, Some(1), None, None, Some(runtime)).await;
    let auth = [ticket(&ReadTicketFixture::ticket_granting(
        OWNER,
        1,
        WorkspacePermissions::ReadWrite,
    ))];
    let args = json!({"address":rig.session.address(),"readVersion":3});
    let follow = async |version: u32| {
        let body = json!({"address":rig.session.address(),"start":{"kind":"baselineAsOf"},"maxBytes":1048576,"readVersion":version});
        let mut response = rig
            .tool_request("session_read_follow", &body, &auth)
            .send()
            .await
            .expect("follow");
        let mut bytes = Vec::new();
        assert_eq!(frame(&mut response, &mut bytes).await["kind"], "baseline");
        (response, bytes)
    };
    let (mut legacy, mut old_bytes) = follow(2).await;
    let (mut current, mut new_bytes) = follow(3).await;
    let options = rig.call("session_account_options", &args, &auth).await.2;
    assert_eq!(options["currentProfileId"], "alpha", "{options}");
    assert_eq!(options["routingMode"], "proxyV1Affinity");
    assert!(!options.to_string().contains("fixture-path"));
    let mut switch = json!({"address":rig.session.address(),"readVersion":3,"requestId":v7(0xa04),"targetProfileId":"beta","timing":"atTurnEnd"});
    let reply = rig.call("session_account_switch", &switch, &auth).await.2;
    assert_eq!(reply["phase"], "pendingAtTurnEnd", "{reply}");
    assert_eq!(reply["warnings"][0]["kind"], "quotaReadingStale");
    assert_eq!(
        reply["warnings"][1],
        json!({"kind":"accountInCooldown","untilMs":1_800_000_300_000_i64})
    );
    let key = switchboard_session_events::SessionLogKey::for_hub_session(
        service,
        "claude-local",
        "in-workspace",
    );
    rig.commands
        .turn_ended(&key, &"earlier-turn".parse()?)
        .await;
    assert_eq!(
        rig.call("session_account_switch", &switch, &auth).await.2["phase"],
        "pendingAtTurnEnd"
    );
    if let Some(revoked) = long_turn {
        clock.advance(std::time::Duration::from_secs(600))?;
        if revoked {
            gate.gate().record_person(&OWNER.parse()?, 2, Some(false));
        }
        rig.commands
            .turn_ended(&key, &"turn-running".parse()?)
            .await;
        let result = store
            .lock()
            .await
            .account_switch_receipt(
                key.as_str(),
                &v7(0xa04).parse()?,
                Some("beta"),
                switchboard_session_payloads::session_account::AccountSwitchTiming::AtTurnEnd,
            )
            .await?
            .expect("terminal receipt");
        let value = serde_json::to_value(result)?;
        if revoked {
            assert_eq!(value["code"], "permissionDenied");
        } else {
            assert_eq!(value["kind"], "switched");
        }
        return Ok(());
    }
    rig.commands
        .turn_ended(&key, &"turn-running".parse()?)
        .await;
    let result = rig.call("session_account_switch", &switch, &auth).await.2;
    assert_eq!(result["kind"], "switched", "{result}");
    assert_eq!(result["switchId"], reply["switchId"]);
    assert_eq!(
        rig.call("session_account_switch", &switch, &auth).await.2,
        result
    );
    switch["targetProfileId"] = json!("alpha");
    assert_eq!(
        rig.call("session_account_switch", &switch, &auth).await.2["code"],
        "requestIdConflict"
    );
    let pin = proxy
        .load_session_account_affinity(Provider::Claude, "in-workspace")
        .await?
        .expect("pin");
    assert_eq!(pin.account_id(), Some(&AccountId::new("beta")?));
    assert_eq!(pin.pin_version(), 2);
    for phase in ["pendingAtTurnEnd", "rebindingAffinity", "idle"] {
        let event = frame(&mut current, &mut new_bytes).await;
        let payload = &event["record"]["payload"];
        assert_eq!(payload["kind"], "accountStateChanged", "{event}");
        if phase == "idle" {
            assert_eq!(payload["payload"]["terminalOutcome"], result);
            assert_eq!(payload["payload"]["switchState"]["kind"], phase);
        } else {
            assert_eq!(payload["payload"]["switchState"]["phase"], phase);
        }
    }
    let notice = frame(&mut legacy, &mut old_bytes).await;
    assert_eq!(notice["record"]["payload"]["kind"], "item", "{notice}");
    assert!(!notice.to_string().contains("accountStateChanged"));
    assert!(notice.to_string().contains("Switched this session"));
    assert!(pin.manual_pin_set_at_unix_seconds().is_some());

    use session_event_model::{
        InputId, SessionEvent, SessionItem, SessionItemKind, StopReason, TurnOutcome,
    };
    let session = switchboard_session_events::hub_session_for_log_key(&key).expect("hub key");
    hub.publish(
        session.clone(),
        SessionEvent::TurnStarted {
            turn_id: "turn-running".into(),
            input_id: InputId::generate(),
        },
    )
    .await
    .expect("start");
    let publish = async |status: &str| {
        hub.publish(
            session.clone(),
            SessionEvent::ItemStarted {
                item: SessionItem {
                    item_id: status.into(),
                    kind: SessionItemKind::Usage,
                    text: Some(
                        json!({"_meta":{"_claude/rateLimit":{"status":status}}}).to_string(),
                    ),
                },
            },
        )
        .await
        .expect("rate limit notification");
    };
    publish("allowed_warning").await;
    assert_eq!(
        rig.call("session_account_options", &args, &auth).await.2["turnStalledOnQuota"],
        false
    );
    switch["requestId"] = json!(v7(0xa05));
    assert_eq!(
        rig.call("session_account_switch", &switch, &auth).await.2["phase"],
        "pendingAtTurnEnd"
    );
    // The previous success notice precedes the newly accepted phase.
    let _notice = frame(&mut current, &mut new_bytes).await;
    let pending = frame(&mut current, &mut new_bytes).await;
    assert_eq!(
        pending["record"]["payload"]["payload"]["switchState"]["phase"],
        "pendingAtTurnEnd"
    );
    publish("rejected").await;
    let refusal = frame(&mut current, &mut new_bytes).await;
    assert_eq!(
        refusal["record"]["payload"]["payload"]["terminalOutcome"]["code"],
        "turnStalledUseCancelAndContinue"
    );
    assert_eq!(
        rig.call("session_account_options", &args, &auth).await.2["turnStalledOnQuota"],
        true
    );
    assert_eq!(
        rig.call("session_account_switch", &switch, &auth).await.2["code"],
        "turnStalledUseCancelAndContinue"
    );
    switch["requestId"] = json!(v7(0xa06));
    assert_eq!(
        rig.call("session_account_switch", &switch, &auth).await.2["code"],
        "turnStalledUseCancelAndContinue"
    );
    hub.publish(
        session,
        SessionEvent::TurnEnded {
            turn_id: "turn-running".into(),
            outcome: TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None,
            },
        },
    )
    .await
    .expect("end");
    assert_eq!(
        rig.call("session_account_options", &args, &auth).await.2["turnStalledOnQuota"],
        false
    );
    assert_eq!(
        proxy
            .load_session_account_affinity(Provider::Claude, "in-workspace")
            .await?
            .expect("pin")
            .pin_version(),
        2
    );
    Ok(())
}

async fn frame(response: &mut reqwest::Response, bytes: &mut Vec<u8>) -> serde_json::Value {
    loop {
        if let Some(end) = bytes.windows(2).position(|p| p == b"\n\n") {
            let data = bytes.drain(..end + 2).collect::<Vec<_>>();
            let Some(value) = data.strip_prefix(b"data: ") else {
                continue;
            };
            let notification: serde_json::Value =
                serde_json::from_slice(value).expect("SSE notification");
            return notification["params"]["frame"].clone();
        }
        bytes.extend_from_slice(
            &response
                .chunk()
                .await
                .expect("follow chunk")
                .expect("frame before stream end"),
        );
    }
}
