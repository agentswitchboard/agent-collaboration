use super::*;
use crate::provider_callback_claims::ProviderCallbackClaims;
use switchboard_session_payloads::{SessionBody, UsageAmount, UsageMetric, UsageScope};

fn frame(amount: &str) -> String {
    r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"session","_routerRawUsage":"wrong","update":{"sessionUpdate":"usage_update","used":21430,"size":1000000,"cost":{"amount":AMOUNT,"currency":"USD"}}}}"#.replace("AMOUNT",amount)
}

#[test]
fn exact_cost_survives_the_sdk_boundary_and_repeated_readings_are_silent() {
    let claims = ProviderCallbackClaims::new(Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )));
    let reported = frame("0.001449060000000000300");
    let single = claims.incoming(reported.clone()).unwrap();
    let batch = claims
        .incoming(format!("[{reported},{}]", frame("1.2300e-5")))
        .unwrap();
    let sink = Arc::new(RecordingSink::default());
    let single: Value = serde_json::from_str(&single).unwrap();
    let batch: Vec<Value> = serde_json::from_str(&batch).unwrap();
    let (sender, mut updates) = tokio::sync::mpsc::unbounded_channel();
    for value in [&single, &batch[0], &batch[1]] {
        let message =
            agent_client_protocol::UntypedMessage::new("session/update", value["params"].clone())
                .unwrap();
        sender
            .send(agent_client_protocol::Dispatch::Notification(message))
            .unwrap();
    }
    drop(sender);
    let (mut projection, _) = crate::owner_session_replay::replay_queued_session_updates(
        "session".to_owned(),
        &mut updates,
        Arc::clone(&sink) as Arc<dyn SessionEventSink>,
        Arc::new(crate::test_behavior::TestProviderBehavior),
        &mut provider_session_machines::ProviderSettingsCatalog::default(),
    )
    .unwrap();
    // The first live reading after replay is still the same report.
    projection.observe_usage(&batch[1]["params"]).unwrap();
    let typed = sink.typed.lock().unwrap();
    let readings = typed
        .iter()
        .filter_map(|fact| match fact {
            TypedItemFact::Drafted {
                body: DraftItemBody::Session(SessionBody::Usage { reading }),
                ..
            } => Some(reading),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(readings.len(), 4);
    for (pair, expected) in readings
        .as_chunks::<2>()
        .0
        .iter()
        .zip(["0.001449060000000000300", "0.000012300"])
    {
        assert_eq!(pair[0].metric, UsageMetric::ContextUsed);
        assert_eq!(pair[0].scope, UsageScope::Session);
        assert_eq!(pair[1].metric, UsageMetric::Cost);
        assert_eq!(pair[1].scope, UsageScope::Session);
        assert!(
            matches!(&pair[1].amount,UsageAmount::Money{amount,currency} if amount.as_str()==expected && currency.as_str()=="USD")
        );
    }
}

#[test]
fn unreadable_usage_keeps_the_original_instead_of_partial_or_invented_readings() {
    for update in [
        json!({"used":1}),
        json!({"used":"invalid","size":4}),
        json!({"used":1,"size":4,"cost":{"amount":-2,"currency":"USD"}}),
        json!({"used":1,"size":4,"cost":{"amount":"2","currency":"USD"}}),
    ] {
        let (mut projection, sink) = projection();
        let params = json!({"update":update});
        projection.observe_usage(&params).unwrap();
        projection.observe_usage(&params).unwrap();
        assert!(matches!(sink.typed.lock().unwrap().as_slice(),[
            TypedItemFact::Drafted{body:DraftItemBody::Session(SessionBody::Other{source_kind,text:Some(raw)}),..},
            TypedItemFact::Completed{..}
        ] if source_kind=="usage" && raw==&update.to_string()));
    }
}

#[test]
fn a_new_rate_limit_with_unchanged_counts_reaches_the_flat_observer_without_a_second_log_item() {
    let (mut projection, sink) = projection();
    for status in ["allowed", "rejected"] {
        let update = json!({"sessionUpdate":"usage_update","used":1,"size":5,"_meta":{"_claude/rateLimit":{"status":status}}});
        projection.observe_usage(&json!({"update":update})).unwrap();
    }
    let typed = sink.typed.lock().unwrap();
    assert_eq!(typed.len(), 2);
    assert!(
        matches!(&typed[0],TypedItemFact::Drafted{body:DraftItemBody::Session(SessionBody::Usage{reading}),..} if reading.metric==UsageMetric::ContextUsed)
    );
    let flat = sink.flat.lock().unwrap();
    let states =
        flat.iter()
            .filter_map(|event| match event {
                SessionEvent::ItemStarted {
                    item:
                        SessionItem {
                            kind: SessionItemKind::Usage,
                            text: Some(text),
                            ..
                        },
                } => {
                    Some(
                        serde_json::from_str::<Value>(text).unwrap()["_meta"]["_claude/rateLimit"]
                            ["status"]
                            .clone(),
                    )
                }
                _ => None,
            })
            .collect::<Vec<_>>();
    assert_eq!(states, [json!("allowed"), json!("rejected")]);
}
