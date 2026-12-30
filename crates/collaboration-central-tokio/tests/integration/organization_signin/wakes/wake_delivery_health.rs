use super::*;

#[tokio::test]
async fn health_and_retired_pages_distinguish_wake_attempts_from_abandoned_deliveries() {
    let engine = EngineOrg::new().await;
    let (wakes, _, _) = retired_wakes(&engine, 3).await;
    for (kind, wake) in ["s4a_wake", "s4a_wake_delivery"].into_iter().zip(&wakes) {
        engine
            .raw(
                "UPDATE engine_work_attempts SET machine_kind=? WHERE subject_key=?",
                vec![text(kind), text(wake)],
            )
            .await;
    }
    let health = engine.health().await;
    assert!(health.get("hasRetiredWakeDeliveries").is_none());
    let page = engine.retired(None, 10).await;
    for kind in ["s4a_wake", "s4a_wake_delivery"] {
        assert_eq!(kind_health(&health, kind)["retired"], 1);
        assert!(
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["kind"] == kind)
        );
    }
    engine.raw("INSERT INTO automation_wake_deliveries(delivery_id,wake_id,occurrence_id,mail_message_id,covered_through_at,state,attempt_count,state_json,handoff_json,created_at,updated_at) VALUES (?,?,?,?,'2026-12-28T10:00:00Z','retired',2,'{}','{}','2026-12-28T10:00:00Z','2026-12-28T10:00:00Z')",vec![text(engine.fresh()),text(&wakes[0]),text(engine.fresh()),text(engine.fresh())]).await;
    assert_eq!(engine.health().await["hasRetiredWakeDeliveries"], true);
    engine.raw("UPDATE engine_work_attempts SET last_failure='invalid' WHERE machine_kind='wake_timer'",vec![]).await;
    let remaining = engine.retired(None, 10).await;
    assert_eq!(remaining["items"].as_array().unwrap().len(), 2);
    engine.close().await;
}
