//! Acceptance R2/R3 on the native host: the recorded start order of one due
//! batch's units across wakes, automations, probe items and the workspace drain
//! unit, each machine kind earliest first. Writes the visit-order receipt.
use super::super::engine_evidence::append_receipt;
use super::super::engine_v2_support::*;
use super::super::support::*;
use super::engine_alarm::due_batch_at;
use super::engine_probe_support::{probe_id, seed_probe};
use router_clock::RuntimeClock;

#[tokio::test]
async fn one_due_batch_starts_each_kind_earliest_first_then_the_notice_units() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    let (five, ten) = (start + minutes(5), start + minutes(10));
    // Created latest-first, so start order cannot follow insertion order.
    let late_wake = set_wake(&fixture, 16000, ten, "late wake").await;
    let early_wake = set_wake(&fixture, 16001, five, "early wake").await;
    let late_automation = set_automation_at(&fixture, 16002, ten, "late automation").await;
    let early_automation = set_automation_at(&fixture, 16003, five, "early automation").await;
    let created = call(
        &fixture.host,
        &fixture.caller,
        None,
        16004,
        workspace_model::WorkspaceOperation::CreateWorkspace {
            name: name("Early drain"),
        },
    )
    .await;
    let workspace_model::WorkspaceResult::Done(
        workspace_model::WorkspaceAnswer::WorkspaceCreated { workspace },
    ) = created.result
    else {
        panic!("second workspace")
    };
    let early = workspace.workspace_id;
    seed_workspace_drain(&runtime, &fixture.workspace, ten).await;
    seed_workspace_drain(&runtime, &early, five).await;
    let group = probe_id(16010);
    let (late_probe, early_probe) = (probe_id(16011), probe_id(16012));
    seed_probe(&runtime, late_probe, group, Some(ten), "late probe").await;
    seed_probe(&runtime, early_probe, group, Some(five), "early probe").await;

    due_batch_at(&fixture, &runtime, ten).await;

    let visited: Vec<_> = runtime
        .runtime()
        .due_unit_starts()
        .into_iter()
        .filter(|unit| unit.batch_start_unix_millis == ten.timestamp_millis())
        .collect();
    // Each drain starts in sequence, while probes can start during the first drain's I/O.
    let drains: Vec<_> = visited
        .iter()
        .filter(|unit| unit.machine_kind == "workspace_drain")
        .map(|unit| unit.subject_key.as_str())
        .collect();
    assert_eq!(drains, [early.as_str(), fixture.workspace.as_str()]);
    assert_eq!(visited[4].machine_kind, "workspace_drain");
    let order: Vec<(String, String)> = visited
        .iter()
        .filter(|unit| unit.machine_kind != "workspace_drain")
        .map(|unit| (unit.machine_kind.clone(), unit.subject_key.clone()))
        .collect();
    let expected: Vec<(String, String)> = [
        ("wake_timer", early_wake),
        ("wake_timer", late_wake),
        ("automation_timer", early_automation),
        ("automation_timer", late_automation),
        ("engine_probe", early_probe.to_string()),
        ("engine_probe", late_probe.to_string()),
    ]
    .into_iter()
    .map(|(kind, key)| (kind.to_owned(), key))
    .collect();
    append_receipt(
        "r2-r3-visit-order.json",
        &serde_json::json!({
            "test": "one_due_batch_starts_each_kind_earliest_first_then_the_notice_units",
            "batchStartUnixMillis": ten.timestamp_millis(),
            "dueTimes": {"early": five.to_rfc3339(), "late": ten.to_rfc3339()},
            "unitStarts": visited,
        })
        .to_string(),
    );
    assert_eq!(order, expected);
    assert_eq!(
        count(
            &runtime,
            "SELECT COUNT(*) FROM mail_messages WHERE message_kind IN ('wake','automation')",
            vec![]
        )
        .await,
        4,
        "every visited timer fired once"
    );
    let later = ten + minutes(5);
    seed_probe(&runtime, probe_id(16013), group, Some(later), "no drains").await;
    due_batch_at(&fixture, &runtime, later).await;
    let later_starts = runtime.runtime().due_unit_starts();
    assert!(later_starts.iter().any(|unit| unit.batch_start_unix_millis
        == later.timestamp_millis()
        && unit.machine_kind == "engine_probe"));
    assert!(!later_starts.iter().any(|unit| unit.batch_start_unix_millis
        == later.timestamp_millis()
        && unit.machine_kind == "workspace_drain"));
    fixture.host.close().await;
}
