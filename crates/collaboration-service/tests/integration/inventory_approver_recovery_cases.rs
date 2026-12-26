#[tokio::test]
async fn sessions_inventory_preserves_human_approver_after_restart() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("operations.sqlite");
    let mut store = ProviderOperationStore::open(&path).await?;
    let target = session()?;
    let stored_target: collaboration_protocol::SessionRef =
        serde_json::from_value(serde_json::to_value(&target)?)?;
    let human: collaboration_protocol::ProviderIdentity =
        serde_json::from_value(serde_json::json!({"humanId":"owner"}))?;
    store
        .record_session(&ProviderSessionRecord {
            account_profile_id: None,
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: stored_target,
            working_directory: ProviderWorkingDirectory::try_from(
                root.path().display().to_string(),
            )?,
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: human.clone(),
            approver: human,
            updated_at_ms: 3_000,
            resume: Default::default(),
        })
        .await?;
    store.close().await?;
    let reopened = ProviderOperationStore::open(&path).await?;
    let (_, joined) = collaboration_service::provider_hub_fixture(
        Arc::new(Mutex::new(reopened)),
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        256,
    );
    let rows = joined.sessions(target.endpoint).await?;
    ensure_eq!(rows.len(), 1);
    ensure!(matches!(&rows[0].approver,
        message_board::Identity::Human { human_id } if human_id.as_str() == "owner"));
    Ok(())
}

#[tokio::test]
async fn replay_reset_replaces_lost_history_and_resyncs_old_subscribers() -> TestResult {
    let (_root, hub, joined) = hub(8).await?;
    let target = session()?;
    hub.publish(
        target.clone(),
        SessionEvent::TurnStarted {
            turn_id: "old-turn".into(),
            input_id: session_event_model::InputId::new("old-input").expect("input ID"),
        },
    )
    .await?;
    let approval: PendingInteraction = serde_json::from_value(serde_json::json!({
        "kind":"approval", "approver":{"kind":"human","humanId":"owner"}, "request":{
            "requestId":"old-approval", "title":"Old approval", "options":[
                {"optionId":"allow-once","label":"Allow once","choice":{"effect":"allow","scope":"once"}}
            ]
        }
    }))?;
    hub.publish(
        target.clone(),
        SessionEvent::InteractionRequested {
            interaction: approval,
        },
    )
    .await?;
    hub.publish(
        target.clone(),
        SessionEvent::InteractionResolved {
            request_id: "old-approval".into(),
        },
    )
    .await?;
    hub.publish(
        target.clone(),
        SessionEvent::TurnEnded {
            turn_id: "old-turn".into(),
            outcome: TurnOutcome::Lost {
                reason: TurnLostReason::ProviderRetired,
            },
        },
    )
    .await?;
    let mut stale = joined.attach(target.clone()).await?;

    ensure_eq!(hub.begin_history_replay(target.clone()).await?, 2);
    ensure_eq!(
        receive_hub_event(&mut stale.receiver).await,
        Err(HubReceiveError::ResyncRequired)
    );
    hub.publish(
        target.clone(),
        SessionEvent::TurnStarted {
            turn_id: "historical-turn".into(),
            input_id: session_event_model::InputId::new("replayed-input").expect("input ID"),
        },
    )
    .await?;
    hub.publish(target.clone(), user_item("replayed-message"))
        .await?;
    hub.publish(
        target.clone(),
        SessionEvent::TurnEnded {
            turn_id: "historical-turn".into(),
            outcome: TurnOutcome::Ended {
                stop_reason: StopReason::Unknown("replayed".into()),
                local_cause: None,
            },
        },
    )
    .await?;
    let attached = joined.attach(target).await?;
    ensure_eq!(attached.snapshot.len(), 3);
    ensure!(
        attached
            .snapshot
            .iter()
            .all(|item| { !matches!(&item.event, SessionEvent::InteractionRequested { .. }) })
    );
    Ok(())
}
