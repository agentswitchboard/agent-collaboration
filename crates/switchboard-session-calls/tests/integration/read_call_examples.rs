//! The published examples for each read-call root, built from the Rust types. The literal
//! tests beside this file check the same shapes against JSON written by hand.

use serde_json::{Value, json};
use switchboard_session_calls::{
    AuthorityWaitingList, AuthorizedSessionEnding, FollowEnd, FollowFrame, FollowRequest,
    FollowStart, FrameOrdinal, HitMatch, InspectBody, InspectRequest, InspectResponse,
    LoadResponse, MachineReadEnding, ObservedWait, ObservedWaitRequest, PageBody, PageEdge,
    PageRequest, PageResponse, PageSelector, ReadContractVersion, SearchBody, SearchHit,
    SearchHitRef, SearchMatchedField, SearchNext, SearchRequest, SearchResponse, SearchSelector,
    SessionPosition, SessionReadEnding, SessionReadiness, SessionTargetError, StartAgainReason,
    UnavailableReason, WaitingApprovalsBody, WaitingApprovalsRequest, WaitingApprovalsResponse,
    WaitingPromptState, WaitingPromptSummary,
};
use switchboard_session_payloads::{Item, LoadBody, LoadState, SessionEventRecord};

use super::{HISTORY_ID, MACHINE_ID, PIN_ID, RUN_ID, address};

const RESULT_ID: &str = "01890f2e-7b4c-7cc0-98c4-000000000006";
const OPERATION_ID: &str = "01890f2e-7b4c-7cc0-98c4-000000000002";
const APPROVAL_ID: &str = "01890f2e-7b4c-7cc0-98c4-000000000007";
const ITEM: &str = r#"{"id":"item-a","turn":"turn-a","order":"7","firstSeenAtMs":1700000000000,"body":{"kind":"user","body":{"kind":"message","sender":"","text":{"cut":false,"text":"deploy failed"}}}}"#;

/// One published root: its name and its accepted examples, each written by the Rust type.
pub(super) struct RootExamples {
    pub root: &'static str,
    pub examples: Vec<(&'static str, Value)>,
}

/// A refused input. The published schema refuses it too, unless `schema_exception` names the
/// manifest's validator limitation that a plain JSON Schema validator cannot express.
pub(super) struct RootRefusal {
    pub root: &'static str,
    pub name: &'static str,
    pub input: Value,
    pub schema_exception: Option<&'static str>,
    pub path: &'static str,
    pub reason: &'static str,
}

/// The manifest rule for a page whose item places do not strictly increase.
pub(super) const PAGE_ITEM_PLACES_EXCEPTION: &str = "page-item-places-increase";
/// The manifest rule for an empty page with an edge that has more (R53).
pub(super) const EMPTY_PAGE_EDGES_EXCEPTION: &str = "empty-page-edges-exhausted";

fn item() -> Item {
    serde_json::from_str(ITEM).unwrap()
}

fn saved(event: u64) -> SessionPosition {
    SessionPosition::SavedHistory {
        history_id: HISTORY_ID.parse().unwrap(),
        event: event.into(),
    }
}

fn hit() -> SearchHitRef {
    SearchHitRef {
        history_id: HISTORY_ID.parse().unwrap(),
        item_id: "item-a".parse().unwrap(),
        place: 7.into(),
        revision: 40.into(),
    }
}

fn ordinal(value: u64) -> FrameOrdinal {
    FrameOrdinal::try_from(value).unwrap()
}

fn refused<Body>() -> switchboard_session_calls::SessionCallResponse<Body> {
    switchboard_session_calls::SessionCallResponse::Ending {
        ending: SessionReadEnding::Refused,
    }
}

fn examples<T: serde::Serialize>(rows: Vec<(&'static str, T)>) -> Vec<(&'static str, Value)> {
    rows.into_iter()
        .map(|(name, value)| (name, serde_json::to_value(value).unwrap()))
        .collect()
}

pub(super) fn inspect_examples() -> [RootExamples; 2] {
    let request = InspectRequest {
        address: address(),
        read_version: ReadContractVersion::FIRST,
    };
    let live = InspectResponse::Ok {
        address: address(),
        waiting_prompts: Vec::new(),
        body: InspectBody {
            readiness: SessionReadiness::Live {
                history_id: HISTORY_ID.parse().unwrap(),
                saved_head: 41.into(),
                router_run_id: RUN_ID.parse().unwrap(),
            },
        },
    };
    let live_with_waiting = InspectResponse::Ok {
        address: address(),
        waiting_prompts: vec![WaitingPromptSummary {
            request_id: "01890f2e-7b4c-7cc0-98c4-000000000009".parse().unwrap(),
            version: 1.try_into().unwrap(),
            order: 1.try_into().unwrap(),
            state: WaitingPromptState::Queued,
            preview: switchboard_session_payloads::BoundedText::whole("run the tests next"),
            display_alias: Some("row-7".into()),
        }],
        body: InspectBody {
            readiness: SessionReadiness::Live {
                history_id: HISTORY_ID.parse().unwrap(),
                saved_head: 41.into(),
                router_run_id: RUN_ID.parse().unwrap(),
            },
        },
    };
    let saved_not_loaded = InspectResponse::Ok {
        address: address(),
        waiting_prompts: Vec::new(),
        body: InspectBody {
            readiness: SessionReadiness::SavedNotLoaded {
                history_id: HISTORY_ID.parse().unwrap(),
                saved_head: 41.into(),
            },
        },
    };
    let moved = InspectResponse::Ending {
        ending: SessionReadEnding::Authorized {
            ending: AuthorizedSessionEnding::StartAgain {
                address: address(),
                reason: StartAgainReason::AttachmentChanged,
            },
        },
    };
    let pre_target = InspectResponse::PreTargetEnding {
        ending: MachineReadEnding::Unavailable {
            machine_id: MACHINE_ID.parse().unwrap(),
            reason: UnavailableReason::AuthorityUnavailable,
        },
    };
    [
        RootExamples {
            root: "InspectRequest",
            examples: examples(vec![("inspect", request)]),
        },
        RootExamples {
            root: "InspectResponse",
            examples: examples(vec![
                ("live", live),
                ("live-with-waiting-prompt", live_with_waiting),
                ("saved-not-loaded", saved_not_loaded),
                ("attachment-changed", moved),
                ("refused", refused()),
                ("pre-target-unavailable", pre_target),
            ]),
        },
    ]
}

pub(super) fn page_examples() -> [RootExamples; 2] {
    let request = |selector| PageRequest {
        address: address(),
        selector,
        limit: 64.try_into().unwrap(),
        max_bytes: 524_288.try_into().unwrap(),
        read_version: ReadContractVersion::FIRST,
    };
    let page = PageBody {
        pin_id: PIN_ID.parse().unwrap(),
        history_id: HISTORY_ID.parse().unwrap(),
        as_of: 41.into(),
        items: vec![item()],
        older: PageEdge::More { from: 7.into() },
        newer: PageEdge::Exhausted,
        hit: None,
    };
    let around = PageBody {
        hit: Some(HitMatch::Changed),
        newer: PageEdge::More { from: 7.into() },
        ..page.clone()
    };
    [
        RootExamples {
            root: "PageRequest",
            examples: examples(vec![
                ("newest", request(PageSelector::Newest)),
                (
                    "older-than",
                    request(PageSelector::OlderThan {
                        pin_id: PIN_ID.parse().unwrap(),
                        before: 7.into(),
                    }),
                ),
                (
                    "newer-than",
                    request(PageSelector::NewerThan {
                        pin_id: PIN_ID.parse().unwrap(),
                        after: 7.into(),
                    }),
                ),
                (
                    "around-hit",
                    request(PageSelector::Around { target: hit() }),
                ),
            ]),
        },
        RootExamples {
            root: "PageResponse",
            examples: examples(vec![
                (
                    "newest-page",
                    PageResponse::Ok {
                        address: address(),
                        waiting_prompts: Vec::new(),
                        body: page,
                    },
                ),
                (
                    "around-changed-hit",
                    PageResponse::Ok {
                        address: address(),
                        waiting_prompts: Vec::new(),
                        body: around,
                    },
                ),
                (
                    "item-too-large",
                    PageResponse::TargetError {
                        address: address(),
                        error: SessionTargetError::ItemTooLarge {
                            needed_bytes: 600_000.try_into().unwrap(),
                        },
                    },
                ),
                (
                    "hit-expired",
                    PageResponse::TargetError {
                        address: address(),
                        error: SessionTargetError::HitExpired,
                    },
                ),
                (
                    "pin-expired",
                    PageResponse::Ending {
                        ending: SessionReadEnding::Authorized {
                            ending: AuthorizedSessionEnding::StartAgain {
                                address: address(),
                                reason: StartAgainReason::PinExpired,
                            },
                        },
                    },
                ),
                ("refused", refused()),
            ]),
        },
    ]
}

pub(super) fn follow_examples() -> [RootExamples; 3] {
    let request = |start| FollowRequest {
        address: address(),
        start,
        max_bytes: 1_048_576.try_into().unwrap(),
        read_version: ReadContractVersion::FIRST,
    };
    let record: SessionEventRecord = serde_json::from_value(json!({
        "formatVersion": 1,
        "encoding": "plainJson",
        "requestId": "",
        "payload": {"kind": "item", "item": serde_json::from_str::<Value>(ITEM).unwrap()},
    }))
    .unwrap();
    let ended_success = FollowEnd::Ended {
        ending: AuthorizedSessionEnding::Success { address: address() },
        last_position: None,
    };
    let ended_replaced = FollowEnd::Ended {
        ending: AuthorizedSessionEnding::StartAgain {
            address: address(),
            reason: StartAgainReason::HistoryReplaced,
        },
        last_position: Some(saved(42)),
    };
    let cancelled = FollowEnd::Ended {
        ending: AuthorizedSessionEnding::CancelledOrTimedOut { address: address() },
        last_position: Some(SessionPosition::InMemoryRun {
            router_run_id: RUN_ID.parse().unwrap(),
            event: 9_007_199_254_740_993.into(),
        }),
    };
    [
        RootExamples {
            root: "FollowRequest",
            examples: examples(vec![
                (
                    "after-page",
                    request(FollowStart::AfterPage {
                        history_id: HISTORY_ID.parse().unwrap(),
                        as_of: 41.into(),
                    }),
                ),
                (
                    "after-saved-position",
                    request(FollowStart::AfterPosition {
                        position: saved(42),
                    }),
                ),
                (
                    "baseline-as-of",
                    request(FollowStart::BaselineAsOf {
                        as_of: Some(41.into()),
                    }),
                ),
                (
                    "baseline-at-saved-head",
                    request(FollowStart::BaselineAsOf { as_of: None }),
                ),
            ]),
        },
        RootExamples {
            root: "FollowFrame",
            examples: examples(vec![
                (
                    "saved-event",
                    FollowFrame::Event {
                        ordinal: ordinal(1),
                        position: saved(42),
                        record,
                    },
                ),
                (
                    "baseline",
                    FollowFrame::Baseline {
                        ordinal: ordinal(1),
                        history_id: HISTORY_ID.parse().unwrap(),
                        as_of: 41.into(),
                        items: vec![item()],
                    },
                ),
                (
                    "open-text",
                    FollowFrame::OpenText {
                        ordinal: ordinal(2),
                        item_id: "item-b".parse().unwrap(),
                        part_id: "part-1".parse().unwrap(),
                        part_revision: 3,
                        text: serde_json::from_value(json!({"cut": false, "text": "Hel"})).unwrap(),
                    },
                ),
                (
                    "text-addition",
                    FollowFrame::TextAddition {
                        ordinal: ordinal(3),
                        item_id: "item-b".parse().unwrap(),
                        part_id: "part-1".parse().unwrap(),
                        part_revision: 3,
                        from_byte: 3,
                        text: "lo".to_owned(),
                    },
                ),
                (
                    "end",
                    FollowFrame::End {
                        ordinal: ordinal(4),
                        end: ended_success.clone(),
                    },
                ),
            ]),
        },
        RootExamples {
            root: "FollowEnd",
            examples: examples(vec![
                ("ended-success-without-position", ended_success),
                ("ended-history-replaced", ended_replaced),
                ("ended-cancelled-in-memory-position-above-2-53", cancelled),
                ("refused", FollowEnd::Refused),
            ]),
        },
    ]
}

pub(super) fn search_examples() -> [RootExamples; 2] {
    let request = |selector| SearchRequest {
        machine_id: MACHINE_ID.parse().unwrap(),
        selector,
        limit: 50.try_into().unwrap(),
        read_version: ReadContractVersion::FIRST,
    };
    let body = SearchBody {
        result_id: RESULT_ID.parse().unwrap(),
        hits: vec![SearchHit {
            address: address(),
            hit: hit(),
            matched_field: SearchMatchedField::AssistantText,
            snippet: Some(
                serde_json::from_value(json!({"cut": false, "text": "deploy failed"})).unwrap(),
            ),
        }],
        next: SearchNext::More { from_hit: 1 },
        truncated: false,
    };
    // R55: the field that matched is named even when the caller may see no snippet.
    let without_snippet = SearchBody {
        result_id: RESULT_ID.parse().unwrap(),
        hits: vec![SearchHit {
            address: address(),
            hit: SearchHitRef {
                revision: 41.into(),
                ..hit()
            },
            matched_field: SearchMatchedField::ToolRequest,
            snippet: None,
        }],
        next: SearchNext::Exhausted,
        truncated: true,
    };
    [
        RootExamples {
            root: "SearchRequest",
            examples: examples(vec![
                (
                    "words",
                    request(SearchSelector::Words {
                        words: "deploy failed".parse().unwrap(),
                    }),
                ),
                (
                    "next-page",
                    request(SearchSelector::Next {
                        result_id: RESULT_ID.parse().unwrap(),
                        from_hit: 50,
                    }),
                ),
            ]),
        },
        RootExamples {
            root: "SearchResponse",
            examples: examples(vec![
                ("hits", SearchResponse::Ok { body }),
                (
                    "hit-without-snippet-truncated",
                    SearchResponse::Ok {
                        body: without_snippet,
                    },
                ),
                (
                    "machine-unavailable",
                    SearchResponse::Ending {
                        ending: MachineReadEnding::Unavailable {
                            machine_id: MACHINE_ID.parse().unwrap(),
                            reason: UnavailableReason::Recovering,
                        },
                    },
                ),
                (
                    "refused",
                    SearchResponse::Ending {
                        ending: MachineReadEnding::Refused,
                    },
                ),
            ]),
        },
    ]
}

pub(super) fn waiting_and_load_examples() -> [RootExamples; 3] {
    let body = WaitingApprovalsBody {
        pin_id: PIN_ID.parse().unwrap(),
        history_id: HISTORY_ID.parse().unwrap(),
        as_of: 41.into(),
        observed: vec![
            ObservedWait {
                opened_at: 39.into(),
                turn: Some("turn-a".parse().unwrap()),
                request: ObservedWaitRequest::Visible {
                    approval_request_id: APPROVAL_ID.parse().unwrap(),
                },
            },
            ObservedWait {
                opened_at: 40.into(),
                turn: None,
                request: ObservedWaitRequest::Redacted,
            },
        ],
        authority: AuthorityWaitingList::Unavailable,
    };
    let load = |state| LoadResponse::Ok {
        address: address(),
        waiting_prompts: Vec::new(),
        body: LoadBody {
            operation_id: OPERATION_ID.parse().unwrap(),
            state,
        },
    };
    [
        RootExamples {
            root: "WaitingApprovalsRequest",
            examples: examples(vec![(
                "at-pin",
                WaitingApprovalsRequest {
                    address: address(),
                    pin_id: PIN_ID.parse().unwrap(),
                    read_version: ReadContractVersion::FIRST,
                },
            )]),
        },
        RootExamples {
            root: "WaitingApprovalsResponse",
            examples: examples(vec![
                (
                    "observed-at-pin",
                    WaitingApprovalsResponse::Ok {
                        address: address(),
                        waiting_prompts: Vec::new(),
                        body,
                    },
                ),
                ("refused", refused()),
            ]),
        },
        RootExamples {
            root: "LoadResponse",
            examples: examples(vec![
                ("loading", load(LoadState::Loading)),
                ("loaded", load(LoadState::Loaded)),
                (
                    "unavailable",
                    LoadResponse::Ending {
                        ending: SessionReadEnding::Authorized {
                            ending: AuthorizedSessionEnding::Unavailable {
                                address: address(),
                                reason: UnavailableReason::StoreUnavailable,
                            },
                        },
                    },
                ),
                ("refused", refused()),
            ]),
        },
    ]
}

/// A published `newest-page` reply whose body is changed by `change` before it is written.
fn page_reply_with(change: impl FnOnce(&mut Value)) -> Value {
    let mut body = serde_json::to_value(PageBody {
        pin_id: PIN_ID.parse().unwrap(),
        history_id: HISTORY_ID.parse().unwrap(),
        as_of: 41.into(),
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
pub(super) fn refusals() -> Vec<RootRefusal> {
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
                "readVersion": 1,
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
                "readVersion": 1,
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
