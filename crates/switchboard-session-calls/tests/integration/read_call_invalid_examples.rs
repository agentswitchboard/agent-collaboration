use super::*;

/// A published `newest-page` reply whose body is changed by `change` before it is written.
fn page_reply_with(change: impl FnOnce(&mut Value)) -> Value {
    let mut body = serde_json::to_value(PageBody {
        pin_id: PIN_ID.parse().unwrap(),
        history_id: HISTORY_ID.parse().unwrap(),
        as_of: 41.into(),
        open_turn_id: None,
        items: vec![item()],
        older: PageEdge::More { from: 7.into() },
        newer: PageEdge::Exhausted,
        hit: None,
    })
    .unwrap();
    change(&mut body);
    json!({
        "kind": "ok",
        "address": serde_json::to_value(address()).unwrap(),
        "waitingPrompts": [],
        "body": body,
    })
}

/// Inputs the strict readers refuse. The published schema refuses each too, except where a
/// named validator limitation says a plain validator cannot.
pub(in super::super) fn refusals() -> Vec<RootRefusal> {
    let address = serde_json::to_value(address()).unwrap();
    let saved = serde_json::to_value(saved(42)).unwrap();
    let reused_place = page_reply_with(|body| {
        let items = body.get_mut("items").and_then(Value::as_array_mut).unwrap();
        let mut second = items.first().unwrap().clone();
        if let Some(fields) = second.as_object_mut() {
            fields.insert("id".into(), "item-b".into());
        }
        items.push(second);
    });
    let empty_with_more = page_reply_with(|body| {
        if let Some(fields) = body.as_object_mut() {
            fields.insert("items".into(), json!([]));
        }
    });
    vec![
        RootRefusal {
            root: "PageResponse",
            name: "reused-item-place",
            input: reused_place,
            schema_exception: Some(PAGE_ITEM_PLACES_EXCEPTION),
            path: ".",
            reason: "page item 1 is at place 7, which does not follow the place before it",
        },
        RootRefusal {
            root: "PageResponse",
            name: "empty-page-with-older-items",
            input: empty_with_more,
            schema_exception: Some(EMPTY_PAGE_EDGES_EXCEPTION),
            path: ".",
            reason: "an empty page must have both edges exhausted",
        },
        RootRefusal {
            root: "FollowEnd",
            name: "refused-with-last-position",
            input: json!({"kind": "refused", "lastPosition": saved}),
            schema_exception: None,
            path: ".",
            reason: "unknown field `lastPosition`",
        },
        RootRefusal {
            root: "FollowEnd",
            name: "ended-with-refused-ending",
            input: json!({"kind": "ended", "ending": {"kind": "refused"}, "lastPosition": null}),
            schema_exception: None,
            path: ".",
            reason: "unknown variant `refused`",
        },
        RootRefusal {
            root: "InspectResponse",
            name: "refused-with-address",
            input: json!({"kind": "ending", "ending": {"kind": "refused", "address": address}}),
            schema_exception: None,
            path: ".",
            reason: "unknown field `address`",
        },
        RootRefusal {
            root: "InspectResponse",
            name: "waiting-prompt-without-its-id",
            input: json!({
                "kind": "ok",
                "address": address,
                "waitingPrompts": [{"version": 1, "order": 1, "state": "queued", "preview": {"cut": false, "text": "next"}}],
                "body": {"readiness": {"kind": "savedNotLoaded", "historyId": HISTORY_ID, "savedHead": "1"}},
            }),
            schema_exception: None,
            path: ".",
            reason: "missing field `requestId`",
        },
        RootRefusal {
            root: "PageRequest",
            name: "two-part-address",
            input: json!({
                "address": {"machineId": MACHINE_ID, "sessionId": "native/thread"},
                "selector": {"kind": "newest"},
                "limit": 64,
                "maxBytes": 524_288,
                "readVersion": 2,
            }),
            schema_exception: None,
            path: "address",
            reason: "missing field `attachmentGeneration`",
        },
        RootRefusal {
            root: "PageRequest",
            name: "zero-limit",
            input: json!({
                "address": address,
                "selector": {"kind": "newest"},
                "limit": 0,
                "maxBytes": 524_288,
                "readVersion": 2,
            }),
            schema_exception: None,
            path: "limit",
            reason: "nonzero",
        },
        RootRefusal {
            root: "SearchResponse",
            name: "machine-ending-with-session-address",
            input: json!({"kind": "ending", "ending": {"kind": "success", "address": address}}),
            schema_exception: None,
            path: ".",
            reason: "unknown field `address`",
        },
    ]
}
