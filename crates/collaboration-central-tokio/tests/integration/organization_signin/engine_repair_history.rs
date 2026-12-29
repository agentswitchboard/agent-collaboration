//! Generated histories at the admitted-frame boundary with the actual SQLite runtime.
//! The model tracks one retired wake and a small pool of operation IDs so replay
//! and conflicting uses occur even in short histories.
#![cfg(test)]

use super::support::{A, Fixture, REVISIONS, person_floor, signed, text};
use collaboration_central_core::{PersonLinkReply, PersonSocketAttachment};
use hegel::{TestCase, generators as gs};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

const ATTEMPT: &str = "019f0000-0000-7000-8000-00000000a101";
type Reach = Arc<Mutex<BTreeMap<&'static str, usize>>>;

struct RepairModel {
    runtime: tokio::runtime::Runtime,
    fixture: Option<Fixture>,
    reach: Reach,
    revision: i64,
    current: bool,
    permitted: bool,
    fresh: bool,
    retired: bool,
    disabled: bool,
    receipts: BTreeMap<u8, (&'static str, Value)>,
}

fn operation_id(slot: u8) -> String {
    format!("019f0000-0000-7000-8000-00000000b{slot:03x}")
}
fn refused(reason: &str) -> Value {
    json!({"result":"refused","reason":{"kind":reason}})
}

impl RepairModel {
    fn start(reach: Reach) -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let fixture=runtime.block_on(async{
            let f=Fixture::new().await.unwrap();
            f.ready().await.unwrap();
            f.apply(A,"INSERT INTO engine_work_attempts VALUES (?1,'wake_timer',?1,'retired',2,NULL,'statement_rejected',NULL,?2,?2,?2,?2,?2)",vec![text(ATTEMPT),text("2026-01-01T00:00:00.000Z")]).await.unwrap();
            f.apply(A,"INSERT INTO automation_wakes(wake_id,target,due_at,text,state,created_at,updated_at) VALUES (?1,'broken','2026-01-01T00:05:00.000Z','wake','active',?2,?2)",vec![text(ATTEMPT),text("2026-01-01T00:00:00.000Z")]).await.unwrap();
            f
        });
        Self {
            runtime,
            fixture: Some(fixture),
            reach,
            revision: 4,
            current: true,
            permitted: true,
            fresh: true,
            retired: true,
            disabled: false,
            receipts: BTreeMap::new(),
        }
    }

    fn fixture(&self) -> &Fixture {
        self.fixture.as_ref().unwrap()
    }

    fn count(&self, label: &'static str) {
        *self.reach.lock().unwrap().entry(label).or_default() += 1;
    }

    fn invoke(&self, body: Value, observer: bool) -> Value {
        let f = self.fixture();
        let now = f.clock_time();
        let permission = if self.permitted || observer {
            vec!["organization:repairWork"]
        } else {
            Vec::new()
        };
        let revision = if self.current || observer {
            self.revision
        } else {
            self.revision - 1
        };
        let age = if self.fresh { 3600 } else { 3601 };
        let attachment:PersonSocketAttachment=serde_json::from_value(json!({
            "connectionId":signed::fresh_request_id(now).unwrap(),"clientType":"cli","personId":signed::OWNER,
            "sessionId":signed::SESSION,"organizationId":A,"permissions":permission,
            "authorizationSnapshotAtMs":now*1000,"authorizationSnapshotValidUntilMs":now*1000+250000,
            "personRevision":revision,"organizationRevision":3,"sessionExpiresAtMs":now*1000+300000,
            "secondFactor":{"at":now-age,"method":"totp"}
        })).unwrap();
        let frame = json!({"kind":"callCentral","correlationId":signed::fresh_request_id(now).unwrap(),
            "request":{"call":"engineRepair","envelope":{"target":A,"body":body}}});
        let reply = self.runtime.block_on(async {
            f.runtime(A)
                .await
                .unwrap()
                .handle_person_link_text(&attachment, &frame.to_string())
                .await
                .answer
                .unwrap()
        });
        match reply {
            PersonLinkReply::Reconnect => json!("reconnect"),
            PersonLinkReply::Frames(frames) => {
                let [frame] = frames.as_slice() else {
                    panic!("expected one repair reply")
                };
                let wire = central_link_protocol::encode_text(
                    frame,
                    central_link_protocol::FrameDirection::ToRouter,
                )
                .unwrap();
                let decoded: Value = serde_json::from_str(&wire).unwrap();
                decoded
                    .pointer("/result/reply/envelope/body")
                    .unwrap()
                    .clone()
            }
            _ => panic!("unexpected engine response"),
        }
    }

    fn check_storage(&self) {
        let f = self.fixture();
        self.runtime.block_on(async {
            let attempts = f
                .rows(A, "SELECT attempt_id FROM engine_work_attempts", vec![])
                .await
                .unwrap();
            let expected: Vec<_> = self
                .retired
                .then(|| vec![text(ATTEMPT)])
                .into_iter()
                .collect();
            assert_eq!(attempts, expected);
            assert_eq!(
                f.rows(A, "SELECT state FROM automation_wakes", vec![])
                    .await
                    .unwrap(),
                vec![vec![text(if self.disabled {
                    "disabled"
                } else {
                    "active"
                })]]
            );
            let rows = f
                .rows(
                    A,
                    "SELECT request_id,answer FROM runtime_request_log ORDER BY request_id",
                    vec![],
                )
                .await
                .unwrap();
            let expected: Vec<_> = self
                .receipts
                .iter()
                .map(|(slot, (_, result))| {
                    let stored = match result["result"].as_str().unwrap() {
                        "retried" => r#"{"result":"engineRetried"}"#,
                        "discarded" => r#"{"result":"engineDiscarded"}"#,
                        "refused" => r#"{"result":"refused","reason":"notFound"}"#,
                        _ => panic!("invalid model receipt"),
                    };
                    vec![text(operation_id(*slot)), text(stored)]
                })
                .collect();
            assert_eq!(rows, expected);
        });
    }

    fn check_read(&self, health: bool, observer: bool) {
        let body = if health {
            json!({"operation":"health"})
        } else {
            json!({"operation":"listRetired","limit":100})
        };
        let answer = self.invoke(body, observer);
        if !observer && !self.current {
            assert_eq!(answer, "reconnect");
        } else if !observer && !self.permitted {
            assert_eq!(answer, refused("notPermitted"));
        } else if health {
            assert_eq!(answer["result"], "health");
            let kinds = answer["kinds"].as_array().unwrap();
            assert_eq!(kinds.len(), 11);
            for kind in kinds {
                assert_eq!(
                    kind["retired"],
                    u32::from(self.retired && kind["kind"] == "wakeTimer")
                );
            }
        } else {
            assert_eq!(answer["result"], "retired");
            let items = answer["items"].as_array().unwrap();
            assert_eq!(items.len(), usize::from(self.retired));
            if self.retired {
                assert_eq!(items[0]["attemptId"], ATTEMPT);
            }
        }
    }

    fn write(&mut self, action: &'static str, slot: u8) {
        let actual = self.invoke(
            json!({"operation":action,"attemptId":ATTEMPT,"operationId":operation_id(slot)}),
            false,
        );
        let (expected, label) = if !self.current {
            (json!("reconnect"), "reconnect")
        } else if !self.permitted {
            (refused("notPermitted"), "denied")
        } else if let Some((prior, answer)) = self.receipts.get(&slot) {
            if *prior == action {
                (answer.clone(), "replay")
            } else {
                (refused("conflict"), "conflict")
            }
        } else if !self.fresh {
            (
                json!({"result":"refused","reason":{"kind":"secondFactorRequired","withinSeconds":3600}}),
                "step_up",
            )
        } else {
            let (answer, label) = if self.retired {
                self.retired = false;
                self.disabled = action == "discard";
                (
                    json!({"result":if self.disabled {"discarded"}else{"retried"}}),
                    action,
                )
            } else {
                (refused("notFound"), "missing")
            };
            self.receipts.insert(slot, (action, answer.clone()));
            (answer, label)
        };
        assert_eq!(actual, expected, "{action} slot {slot}");
        self.check_storage();
        self.count(label);
    }
}

#[hegel::state_machine]
impl RepairModel {
    #[rule]
    fn repair(&mut self, tc: TestCase) {
        let action = if tc.draw(gs::booleans()) {
            "retry"
        } else {
            "discard"
        };
        let slot = tc.draw(gs::integers::<u8>().max_value(3));
        self.write(action, slot);
    }

    #[rule]
    fn repeat_or_conflict(&mut self, tc: TestCase) {
        tc.assume(!self.receipts.is_empty());
        let keys: Vec<_> = self.receipts.keys().copied().collect();
        let slot = keys[tc.draw(gs::integers::<usize>().max_value(keys.len() - 1))];
        let prior = self.receipts[&slot].0;
        let action = if tc.draw(gs::booleans()) {
            prior
        } else if prior == "retry" {
            "discard"
        } else {
            "retry"
        };
        self.write(action, slot);
    }

    #[rule]
    fn read(&mut self, tc: TestCase) {
        let health = tc.draw(gs::booleans());
        self.check_read(health, false);
        self.check_storage();
        self.count(if health { "health" } else { "retired" });
    }

    #[rule]
    fn change_authority(&mut self, tc: TestCase) {
        match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => self.fresh = !self.fresh,
            1 => self.permitted = !self.permitted,
            _ => {
                if self.current {
                    self.revision += 1;
                    let floor = person_floor(
                        A,
                        signed::OWNER,
                        signed::OWNER_SUBJECT,
                        self.revision,
                        "active",
                    );
                    assert_eq!(
                        self.runtime
                            .block_on(self.fixture().post(REVISIONS, &floor))
                            .unwrap()
                            .status,
                        200
                    );
                }
                self.current = !self.current;
            }
        }
    }

    #[invariant(always_run)]
    fn visible_counts_match_storage(&self, _: TestCase) {
        self.check_storage();
        self.check_read(true, true);
        self.check_read(false, true);
    }
}

impl Drop for RepairModel {
    fn drop(&mut self) {
        if let Some(f) = self.fixture.take() {
            let result = self.runtime.block_on(f.close());
            if !std::thread::panicking() {
                result.unwrap();
            }
        }
    }
}

#[test]
fn engine_repair_generated_histories() {
    let reach = Reach::default();
    hegel::Hegel::new(|tc| {
        hegel::stateful::machine(RepairModel::start(reach.clone()))
            .steps(32)
            .run(tc);
    })
    .settings(
        hegel::Settings::new()
            .test_cases(100)
            .suppress_health_check([hegel::HealthCheck::TooSlow]),
    )
    .run();
    let counts = reach.lock().unwrap();
    eprintln!("engine repair generated reach (100 cases, max 32 steps): {counts:?}");
    for name in [
        "health",
        "retired",
        "retry",
        "discard",
        "denied",
        "step_up",
        "reconnect",
        "replay",
        "conflict",
        "missing",
    ] {
        assert!(
            counts.get(name).copied().unwrap_or_default() > 0,
            "unreached {name}"
        );
    }
}
