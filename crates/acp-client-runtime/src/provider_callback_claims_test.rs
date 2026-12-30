use super::ProviderCallbackClaims;
use agent_client_protocol::schema::v1::RequestId;
use hegel::generators as gs;
use router_clock::ManualClock;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Callback {
    id: u8,
    method: &'static str,
}

fn test_claims() -> ProviderCallbackClaims {
    ProviderCallbackClaims::new(Arc::new(ManualClock::new(
        "2026-12-03T12:00:00Z".parse().expect("utc"),
    )))
}

struct ClaimScenario {
    claims: ProviderCallbackClaims,
    in_flight: BTreeMap<Callback, RequestId>,
    written: Vec<RequestId>,
}

impl Default for ClaimScenario {
    fn default() -> Self {
        Self {
            claims: test_claims(),
            in_flight: BTreeMap::new(),
            written: Vec::new(),
        }
    }
}

impl ClaimScenario {
    fn arrive(&mut self, callbacks: &[Callback], batch: bool) {
        let mut newly_claimed = BTreeSet::new();
        let expected: Vec<_> = callbacks
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, callback)| {
                !self.in_flight.contains_key(callback) && newly_claimed.insert(*callback)
            })
            .collect();
        let incoming = encode_frame(
            callbacks
                .iter()
                .enumerate()
                .map(|(arrival, callback)| {
                    json!({
                        "jsonrpc": "2.0", "id": callback.id, "method": callback.method,
                        "params": {"arrival": arrival}
                    })
                })
                .collect(),
            batch,
        );
        let dispatched = self.claims.incoming(incoming.to_string());
        if expected.is_empty() {
            assert_eq!(
                dispatched, None,
                "an in-flight callback dispatched a second time"
            );
            return;
        }
        let actual: Value =
            serde_json::from_str(&dispatched.expect("a new callback must dispatch"))
                .expect("valid dispatched frame");
        let actual = if batch {
            actual.as_array().expect("preserved batch").clone()
        } else {
            vec![actual]
        };
        assert_eq!(
            actual.len(),
            expected.len(),
            "one SDK request per new claim"
        );
        for (message, (arrival, callback)) in actual.into_iter().zip(expected) {
            assert_eq!(message["method"], callback.method);
            assert_eq!(message["params"], json!({"arrival": arrival}));
            let sdk_id: RequestId =
                serde_json::from_value(message["id"].clone()).expect("typed SDK correlation ID");
            assert!(
                !self.in_flight.values().any(|active| active == &sdk_id),
                "separate in-flight callbacks need separate SDK slots"
            );
            self.in_flight.insert(callback, sdk_id);
        }
    }

    fn write_replies(&mut self, limit: usize, batch: bool) {
        let pending: Vec<_> = self
            .in_flight
            .iter()
            .filter(|(_, sdk_id)| !self.written.contains(sdk_id))
            .take(limit)
            .collect();
        if pending.is_empty() {
            return;
        }
        let reply =
            |id: Value, method| json!({"jsonrpc":"2.0", "id":id, "result":{"method":method}});
        let sdk_replies = encode_frame(
            pending
                .iter()
                .map(|(peer, sdk_id)| reply(json!(sdk_id), peer.method))
                .collect(),
            batch,
        );
        let expected = encode_frame(
            pending
                .iter()
                .map(|(peer, _)| reply(json!(peer.id), peer.method))
                .collect(),
            batch,
        );
        let (wire_replies, tokens) = self.claims.outgoing(sdk_replies.to_string());
        let wire_replies: Value =
            serde_json::from_str(&wire_replies.expect("unsuppressed replies must remain on wire"))
                .expect("valid wire replies");
        assert_eq!(
            wire_replies, expected,
            "one reply with the original ID for each SDK request"
        );
        assert_eq!(
            tokens,
            pending
                .into_iter()
                .map(|(_, sdk_id)| sdk_id.clone())
                .collect::<Vec<_>>()
        );
        self.written.extend(tokens);
    }

    fn flush(&mut self) {
        let written = std::mem::take(&mut self.written);
        self.claims.flushed(written.clone());
        self.in_flight.retain(|_, sdk_id| !written.contains(sdk_id));
    }
}

fn encode_frame(messages: Vec<Value>, batch: bool) -> Value {
    if batch {
        Value::Array(messages)
    } else {
        messages.into_iter().next().expect("one message")
    }
}

fn callback(case: &hegel::TestCase) -> Callback {
    Callback {
        id: case.draw(gs::integers::<u8>().max_value(4)),
        method: match case.draw(gs::integers::<u8>().max_value(2)) {
            0 => "session/request_permission",
            1 => "cursor/ask_question",
            _ => "elicitation/create",
        },
    }
}

#[hegel::test]
fn generated_requests_and_flushes_claim_each_in_flight_callback_once(case: hegel::TestCase) {
    let mut scenario = ClaimScenario::default();
    let first = Callback {
        method: "session/request_permission",
        ..callback(&case)
    };
    let sibling = Callback {
        method: "cursor/ask_question",
        ..first
    };
    scenario.arrive(&[first, first, sibling], true);
    scenario.write_replies(2, true);
    scenario.arrive(&[first], false);
    scenario.flush();
    scenario.arrive(&[first], false);

    for _ in 0..case.draw(gs::integers::<u8>().min_value(5).max_value(75)) {
        match case.draw(gs::integers::<u8>().max_value(4)) {
            0 => scenario.arrive(&[callback(&case)], false),
            1 => {
                let batch: Vec<_> = (0..case.draw(gs::integers::<u8>().min_value(2).max_value(5)))
                    .map(|_| callback(&case))
                    .collect();
                scenario.arrive(&batch, true);
            }
            2 => scenario.write_replies(1, false),
            3 => scenario.write_replies(
                usize::from(case.draw(gs::integers::<u8>().min_value(2).max_value(5))),
                true,
            ),
            _ => scenario.flush(),
        }
    }
    scenario.write_replies(usize::MAX, true);
    scenario.flush();
    assert!(scenario.in_flight.is_empty());
}

#[test]
fn cancel_request_refuses_reused_ids_and_renumbers_unique_clock_backed_ids() {
    let clock = Arc::new(ManualClock::new(
        "2026-12-03T12:00:00Z".parse().expect("utc"),
    ));
    let claims = ProviderCallbackClaims::new(clock);

    // 0 open requests -> cancel dropped (selects none).
    let unmatched = json!({
        "jsonrpc": "2.0",
        "method": "$/cancel_request",
        "params": {"requestId": 7}
    });
    assert_eq!(claims.incoming(unmatched.to_string()), None);

    // First request with peer_id = 7 keeps sdk_id = 7 (single request -> is_batch == false).
    let req1 = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "session/request_permission",
        "params": {}
    });
    let out1: Value =
        serde_json::from_str(&claims.incoming(req1.to_string()).expect("req1 admitted"))
            .expect("json");
    assert_eq!(out1["id"], json!(7));
    assert!(!claims.is_batch_request(&RequestId::Number(7)));

    // Unique never-reused match -> forwarded unchanged.
    let cancel7 = json!({
        "jsonrpc": "2.0",
        "method": "$/cancel_request",
        "params": {"requestId": 7}
    });
    let forwarded: Value =
        serde_json::from_str(&claims.incoming(cancel7.to_string()).expect("unique cancel"))
            .expect("json");
    assert_eq!(forwarded["params"]["requestId"], json!(7));

    // Finish req1 cleanly, then reuse bare peer_id = 7 for a successor request.
    let (_, tokens) = claims.outgoing(json!({"jsonrpc": "2.0", "id": 7, "result": {}}).to_string());
    claims.flushed(tokens);
    let req2 = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "cursor/ask_question",
        "params": {}
    });
    assert!(claims.incoming(req2.to_string()).is_some());

    // A late bare $/cancel_request for a sequentially REUSED peer_id = 7 MUST be dropped (never hit successor!).
    assert_eq!(claims.incoming(cancel7.to_string()), None);

    // Unique peer_id = null is renumbered via injected clock (deterministic UUIDv7 timestamp prefix)
    // and $/cancel_request(requestId: null) rewrites to that exact sdk_id.
    let null_req = json!({
        "jsonrpc": "2.0",
        "id": null,
        "method": "session/request_permission",
        "params": {}
    });
    let out_null: Value = serde_json::from_str(
        &claims
            .incoming(null_req.to_string())
            .expect("null req admitted"),
    )
    .expect("json");
    let sdk_null: RequestId = serde_json::from_value(out_null["id"].clone()).expect("sdk null");
    assert_ne!(sdk_null, RequestId::Null);
    if let RequestId::Str(ref raw) = sdk_null {
        let parsed = uuid::Uuid::parse_str(raw).expect("valid uuid");
        let (ts_secs, _) = parsed.get_timestamp().expect("uuidv7 timestamp").to_unix();
        let expected_secs = u64::try_from(
            "2026-12-03T12:00:00Z"
                .parse::<chrono::DateTime<chrono::Utc>>()
                .expect("utc")
                .timestamp(),
        )
        .expect("u64");
        assert_eq!(
            ts_secs, expected_secs,
            "renumbered ID must use injected clock"
        );
    } else {
        panic!("expected string renumbered SDK ID");
    }
    let cancel_null = json!({
        "jsonrpc": "2.0",
        "method": "$/cancel_request",
        "params": {"requestId": null}
    });
    let renumbered: Value = serde_json::from_str(
        &claims
            .incoming(cancel_null.to_string())
            .expect("unique renumbered cancel forwarded"),
    )
    .expect("json");
    assert_eq!(
        renumbered["params"]["requestId"],
        serde_json::to_value(&sdk_null).expect("sdk_null json")
    );
}

#[test]
fn silent_release_clears_single_claim_and_strips_suppressed_batch_members() {
    let claims = test_claims();

    // 1. Single request silently released clears (peer_id, method) so a later request is admitted.
    let single = json!({
        "jsonrpc": "2.0",
        "id": 90,
        "method": "session/request_permission",
        "params": {}
    });
    assert!(claims.incoming(single.to_string()).is_some());
    assert_eq!(
        claims.incoming(single.to_string()),
        None,
        "in-flight duplicate must still be suppressed"
    );
    claims.retire_silent(&RequestId::Number(90));
    assert!(
        claims.incoming(single.to_string()).is_some(),
        "silent release must free (peer_id, method) for a later request"
    );
    // And because 90 was reused, a late bare cancel for 90 is still refused!
    assert_eq!(
        claims.incoming(
            json!({"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":90}})
                .to_string()
        ),
        None
    );

    // 2. Batch [41, 42]: suppressing 41 strips ONLY 41's SDK error and preserves 42's reply intact!
    let batch = json!([
        {"jsonrpc": "2.0", "id": 41, "method": "session/request_permission", "params": {}},
        {"jsonrpc": "2.0", "id": 42, "method": "session/request_permission", "params": {}}
    ]);
    assert!(claims.incoming(batch.to_string()).is_some());
    assert!(claims.is_batch_request(&RequestId::Number(41)));
    assert!(claims.is_batch_request(&RequestId::Number(42)));
    claims.suppress_batch_member(&RequestId::Number(41));

    let sdk_batch_reply = json!([
        {"jsonrpc": "2.0", "id": 41, "error": {"code": -32603, "message": "dropped"}},
        {"jsonrpc": "2.0", "id": 42, "result": {"outcome": {"outcome": "selected", "optionId": "allow"}}}
    ]);
    let (wire, replies) = claims.outgoing(sdk_batch_reply.to_string());
    let wire_val: Value = serde_json::from_str(&wire.expect("sibling reply kept")).expect("json");
    assert_eq!(
        wire_val,
        json!([
            {"jsonrpc": "2.0", "id": 42, "result": {"outcome": {"outcome": "selected", "optionId": "allow"}}}
        ])
    );
    assert_eq!(replies, vec![RequestId::Number(41), RequestId::Number(42)]);
    claims.flushed(replies);

    // 3. Batch [43] where ALL members are suppressed returns (None, [43]) -> zero wire frame!
    let single_member_batch = json!([
        {"jsonrpc": "2.0", "id": 43, "method": "session/request_permission", "params": {}}
    ]);
    assert!(claims.incoming(single_member_batch.to_string()).is_some());
    claims.suppress_batch_member(&RequestId::Number(43));
    let (wire_none, replies_43) = claims.outgoing(
        json!([{"jsonrpc": "2.0", "id": 43, "error": {"code": -32603, "message": "dropped"}}])
            .to_string(),
    );
    assert_eq!(wire_none, None);
    assert_eq!(replies_43, vec![RequestId::Number(43)]);
    claims.flushed(replies_43);
}

#[test]
fn tracked_unique_id_cancel_still_matches_after_seen_history_overflow() {
    let claims = test_claims();

    // Keep early tracked unique id = 1 and renumbered id = null open across history overflow.
    assert!(
        claims
            .incoming(
                json!({"jsonrpc":"2.0","id":1,"method":"session/request_permission","params":{}})
                    .to_string()
            )
            .is_some()
    );
    let out_null: Value = serde_json::from_str(
        &claims
            .incoming(
                json!({"jsonrpc":"2.0","id":null,"method":"cursor/ask_question","params":{}})
                    .to_string(),
            )
            .expect("null req admitted"),
    )
    .expect("json");
    let sdk_null: RequestId = serde_json::from_value(out_null["id"].clone()).expect("sdk null");

    // Fill seen_peer_ids to its 16,384 cap (2 already tracked: 1 and null; add 16,382 more).
    for id in 2..=16_383_i64 {
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/request_permission",
            "params": {}
        });
        assert!(claims.incoming(req.to_string()).is_some());
        claims.retire_silent(&RequestId::Number(id));
    }

    // Overflow seen_peer_ids with a fresh post-overflow id = 99_999.
    assert!(
        claims
            .incoming(
                json!({"jsonrpc":"2.0","id":99_999,"method":"session/request_permission","params":{}})
                    .to_string()
            )
            .is_some()
    );

    // 1. Bare cancel for untracked post-overflow id = 99_999 MUST be refused (None).
    assert_eq!(
        claims.incoming(
            json!({"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":99_999}})
                .to_string()
        ),
        None
    );

    // 2. Bare cancel for still-open tracked unique id = 1 STILL MATCHES!
    let cancel_1: Value = serde_json::from_str(
        &claims
            .incoming(
                json!({"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":1}})
                    .to_string(),
            )
            .expect("tracked unique id = 1 must still match after overflow"),
    )
    .expect("json");
    assert_eq!(cancel_1["params"]["requestId"], json!(1));

    // And tracked unique renumbered id = null STILL MATCHES and renumbers to exact sdk_null!
    let cancel_null: Value = serde_json::from_str(
        &claims
            .incoming(
                json!({"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":null}})
                    .to_string(),
            )
            .expect("tracked unique id = null must still match after overflow"),
    )
    .expect("json");
    assert_eq!(
        cancel_null["params"]["requestId"],
        serde_json::to_value(&sdk_null).expect("sdk_null json")
    );

    // 3. Reusing tracked id = 1 post-overflow marks it reused -> bare cancel is now refused!
    claims.retire_silent(&RequestId::Number(1));
    assert!(
        claims
            .incoming(
                json!({"jsonrpc":"2.0","id":1,"method":"session/request_permission","params":{}})
                    .to_string()
            )
            .is_some()
    );
    assert_eq!(
        claims.incoming(
            json!({"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":1}})
                .to_string()
        ),
        None
    );
}

#[test]
fn selected_rejection_and_cancelled_permission_belong_to_the_exact_run() {
    use crate::{
        acp_transport::TransportRun, owner_wire::OwnerAcpWire, test_behavior::TestProviderBehavior,
    };
    use provider_session_machines::{SessionGeneration, session_owner::OwnerIncarnation};
    let (wire, _out) =
        OwnerAcpWire::new(std::num::NonZeroUsize::MIN, Arc::new(TestProviderBehavior));
    let wire = Arc::new(wire);
    let run = TransportRun {
        incarnation: OwnerIncarnation("019f0000-0000-7000-8000-000000000001".parse().unwrap()),
        generation: SessionGeneration::from_number(1),
    };
    wire.open_route(run, "session".into());
    assert!(wire.activate_route(run));
    let claims = test_claims().with_wire(Arc::downgrade(&wire));
    for (id, tool, outcome) in [
        (1, "allowed", json!({"outcome":"selected","optionId":"yes"})),
        (2, "rejected", json!({"outcome":"selected","optionId":"no"})),
        (3, "cancelled", json!({"outcome":"cancelled"})),
    ] {
        let incoming = json!({"id":id,"jsonrpc":"2.0","method":"session/request_permission","params":{
"sessionId":"session","toolCall":{"toolCallId":tool},
"options":[{"kind":"allow_once","optionId":"yes"},{"kind":"reject_once","optionId":"no"}]}});
        assert!(claims.incoming(incoming.to_string()).is_some());
        let (frame, ids) = claims
            .outgoing(json!({"jsonrpc":"2.0","id":id,"result":{"outcome":outcome}}).to_string());
        assert!(frame.is_some());
        claims.flushed(ids);
    }
    assert_eq!(
        wire.declined_tools.lock().unwrap().remove(&run),
        Some(BTreeSet::from([
            "rejected".to_owned(),
            "cancelled".to_owned()
        ]))
    );
}

#[test]
fn a_batched_setting_reply_only_orders_the_matching_sessions_reports() {
    use crate::provider_settings_ingress::FRAME;
    use provider_session_machines::{ProviderSettingKind, ProviderSettingsCatalog};
    let claims = test_claims();
    let id = RequestId::Number(45);
    claims
        .settings
        .lock()
        .unwrap()
        .register(id.clone(), "ours".into());
    let mode = |session: &str, mode: &str| json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"_routerSettingsFrame":999,"update":{"sessionUpdate":"current_mode_update","currentModeId":mode}}});
    let batch = json!([mode("ours","before"),{"jsonrpc":"2.0","id":45,"result":{}},mode("ours","after"),mode("other","unrelated")]);
    let accepted = claims.incoming(batch.to_string()).unwrap();
    let entries: Vec<Value> = serde_json::from_str(&accepted).unwrap();
    assert_eq!(entries[0]["params"][FRAME], 1);
    assert_eq!(entries[2]["params"][FRAME], 3);
    let mut catalogue = ProviderSettingsCatalog::default();
    catalogue.current_mode = Some("answer".into());
    let reports = claims.settings.lock().unwrap().take(&id).unwrap();
    reports.apply(
        &mut catalogue,
        ProviderSettingKind::Mode,
        &crate::test_behavior::TestProviderBehavior,
    );
    assert_eq!(catalogue.current_mode.as_deref(), Some("after"));
    assert_eq!(catalogue.reported_at[&ProviderSettingKind::Mode], 3);
}

#[test]
fn dropping_either_setting_guard_retires_only_its_request() {
    use crate::provider_settings_ingress::PendingSetting;
    let claims = test_claims();
    let register = |number, session: &str| {
        let id = RequestId::Number(number);
        claims
            .settings
            .lock()
            .unwrap()
            .register(id.clone(), session.into());
        PendingSetting::new(&claims.settings, id)
    };
    let task = register(1, "a");
    let owner = task.clone();
    let other = register(2, "b");
    let other_owner = other.clone();
    let count = || claims.settings.lock().unwrap().pending_count();
    assert_eq!(count(), 2);
    drop(task);
    assert_eq!(count(), 1);
    drop(other_owner);
    assert_eq!(count(), 0);
    assert!(owner.take().is_none() && other.take().is_none());
}
