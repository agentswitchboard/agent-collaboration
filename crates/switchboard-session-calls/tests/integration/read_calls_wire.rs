//! Inspect, page, search and waiting-approvals requests and bodies against hand-written literals.

use super::{
    ADDRESS, HISTORY_ID, MACHINE_ID, PIN_ID, RUN_ID, address, assert_literal, assert_wire_refused,
};
use switchboard_session_calls::{
    AuthorityWaitingList, HitMatch, InspectBody, InspectRequest, MachineReadEnding, ObservedWait,
    ObservedWaitRequest, PageBody, PageBodyError, PageEdge, PageRequest, PageSelector,
    ReadContractVersion, ReadContractVersionError, SearchBody, SearchHit, SearchHitRef,
    SearchMatchedField, SearchNext, SearchRequest, SearchResponse, SearchSelector, SearchWords,
    SearchWordsError, SessionReadiness, UnavailableReason, WaitingApprovalsBody,
    WaitingApprovalsRequest,
};

const HIT: &str = r#"{"historyId":"01890f2e-7b4c-7cc0-98c4-000000000004","itemId":"item-a","place":"7","revision":"40"}"#;
const RESULT_ID: &str = "01890f2e-7b4c-7cc0-98c4-000000000006";
const APPROVAL_ID: &str = "01890f2e-7b4c-7cc0-98c4-000000000007";

fn hit() -> SearchHitRef {
    SearchHitRef {
        history_id: HISTORY_ID.parse().unwrap(),
        item_id: "item-a".parse().unwrap(),
        place: 7.into(),
        revision: 40.into(),
    }
}

#[test]
fn inspect_names_the_address_and_reports_live_or_saved() {
    let inspect_with_version =
        |version: &str| format!(r#"{{"address":{ADDRESS},"readVersion":{version}}}"#);
    let request = inspect_with_version("2");
    assert_literal(
        &request,
        &InspectRequest {
            side_lease_id: None,
            address: address(),
            read_version: ReadContractVersion::SERVED,
        },
    );
    assert_wire_refused::<InspectRequest>(&inspect_with_version("0"), "readVersion", "positive");
    assert_wire_refused::<InspectRequest>(
        &inspect_with_version("4294967296"),
        "readVersion",
        &ReadContractVersionError::OutOfRange.to_string(),
    );
    assert_wire_refused::<InspectRequest>(
        &inspect_with_version(r#""1""#),
        "readVersion",
        "invalid type",
    );
    assert_wire_refused::<InspectRequest>(
        &format!(r#"{{"address":{ADDRESS}}}"#),
        "readVersion",
        "missing field",
    );

    let live = format!(
        r#"{{"readiness":{{"kind":"live","historyId":"{HISTORY_ID}","savedHead":"0","routerRunId":"{RUN_ID}"}}}}"#
    );
    assert_literal(
        &live,
        &InspectBody {
            readiness: SessionReadiness::Live {
                history_id: HISTORY_ID.parse().unwrap(),
                saved_head: 0.into(),
                router_run_id: RUN_ID.parse().unwrap(),
            },
        },
    );
    assert_wire_refused::<InspectBody>(
        &live.replace(r#""kind":"live""#, r#""kind":"savedNotLoaded""#),
        "routerRunId",
        "unknown field",
    );
    assert_wire_refused::<InspectBody>(
        &live.replace(r#""kind":"live""#, r#""kind":"unavailable""#),
        "unavailable",
        "unknown variant",
    );
}

#[test]
fn page_selectors_are_closed_and_cursors_are_places() {
    for (selector, expected) in [
        (r#"{"kind":"newest"}"#.to_owned(), PageSelector::Newest),
        (
            format!(r#"{{"kind":"olderThan","pinId":"{PIN_ID}","before":"7"}}"#),
            PageSelector::OlderThan {
                pin_id: PIN_ID.parse().unwrap(),
                before: 7.into(),
            },
        ),
        (
            format!(r#"{{"kind":"newerThan","pinId":"{PIN_ID}","after":"7"}}"#),
            PageSelector::NewerThan {
                pin_id: PIN_ID.parse().unwrap(),
                after: 7.into(),
            },
        ),
        (
            format!(r#"{{"kind":"around","target":{HIT}}}"#),
            PageSelector::Around { target: hit() },
        ),
    ] {
        let request = format!(
            r#"{{"address":{ADDRESS},"selector":{selector},"limit":64,"maxBytes":524288,"readVersion":2}}"#
        );
        assert_literal(
            &request,
            &PageRequest {
                side_lease_id: None,
                address: address(),
                selector: expected,
                limit: 64.try_into().unwrap(),
                max_bytes: 524_288.try_into().unwrap(),
                read_version: ReadContractVersion::SERVED,
            },
        );
        assert_wire_refused::<PageRequest>(
            &request.replace(r#""limit":64"#, r#""limit":0"#),
            "limit",
            "nonzero",
        );
    }

    assert_wire_refused::<PageSelector>(
        r#"{"kind":"newest","pinId":"x"}"#,
        "pinId",
        "unknown field",
    );
    // A place travels as decimal text; a JSON number is refused with the reader's error.
    assert_wire_refused::<PageSelector>(
        &format!(r#"{{"kind":"olderThan","pinId":"{PIN_ID}","before":7}}"#),
        "expected a string",
        "invalid type",
    );
    assert_wire_refused::<PageSelector>(
        &format!(r#"{{"kind":"olderThan","pinId":"{PIN_ID}","before":"07"}}"#),
        "decimal text",
        "leading zero",
    );
    assert_wire_refused::<PageSelector>(
        r#"{"kind":"olderThan","before":"7"}"#,
        "pinId",
        "missing field",
    );
    assert_wire_refused::<PageSelector>(
        &format!(
            r#"{{"kind":"around","target":{}}}"#,
            HIT.replace(r#","place":"7""#, "")
        ),
        "place",
        "missing field",
    );
}

#[test]
fn a_page_body_is_pinned_at_one_event_with_both_edges_named() {
    let page = format!(
        r#"{{"pinId":"{PIN_ID}","historyId":"{HISTORY_ID}","asOf":"41","items":[],"older":{{"kind":"exhausted"}},"newer":{{"kind":"exhausted"}}}}"#
    );
    let expected = PageBody {
        pin_id: PIN_ID.parse().unwrap(),
        history_id: HISTORY_ID.parse().unwrap(),
        as_of: 41.into(),
        open_turn_id: None,
        items: Vec::new(),
        older: PageEdge::Exhausted,
        newer: PageEdge::Exhausted,
        hit: None,
    };
    assert_literal(&page, &expected);

    // R53: an empty page says there is nothing in either direction.
    for edge in ["older", "newer"] {
        let with_more = page.replace(
            &format!(r#""{edge}":{{"kind":"exhausted"}}"#),
            &format!(r#""{edge}":{{"kind":"more","from":"3"}}"#),
        );
        assert_wire_refused::<PageBody>(
            &with_more,
            "both edges exhausted",
            &PageBodyError::EmptyPageWithMore.to_string(),
        );
        let mut built = expected.clone();
        if edge == "older" {
            built.older = PageEdge::More { from: 3.into() };
        } else {
            built.newer = PageEdge::More { from: 3.into() };
        }
        assert_eq!(
            built.check(),
            Err(PageBodyError::EmptyPageWithMore),
            "{edge}"
        );
    }

    let around = page.replace(
        r#"{"kind":"exhausted"}}"#,
        r#"{"kind":"exhausted"},"hit":"changed"}"#,
    );
    assert_literal(
        &around,
        &PageBody {
            hit: Some(HitMatch::Changed),
            ..expected
        },
    );
    assert_wire_refused::<PageBody>(
        &page.replace(r#""asOf":"41","#, ""),
        "asOf",
        "missing field",
    );
    assert_wire_refused::<PageBody>(
        &page.replace(
            r#"{"kind":"exhausted"}"#,
            r#"{"kind":"exhausted","from":"9"}"#,
        ),
        "from",
        "unknown field",
    );
}

/// The published `newest-page` body, read from the contract file this crate exports.
fn published_newest_page() -> serde_json::Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../switchboard-session-payloads/contracts/PageResponse.fixtures.json");
    let fixtures: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    fixtures
        .get("examples")
        .and_then(serde_json::Value::as_array)
        .unwrap()
        .iter()
        .find(|row| row.get("name").and_then(serde_json::Value::as_str) == Some("newest-page"))
        .and_then(|row| row.pointer("/value/body"))
        .unwrap()
        .clone()
}

fn with_second_item(body: &serde_json::Value, order: &str) -> String {
    let mut body = body.clone();
    let items = body
        .get_mut("items")
        .and_then(serde_json::Value::as_array_mut)
        .unwrap();
    assert_eq!(items.len(), 1, "the published page holds item-a alone");
    let mut second = items.first().unwrap().clone();
    let fields = second.as_object_mut().unwrap();
    fields.insert("id".into(), "item-b".into());
    fields.insert("order".into(), order.into());
    items.push(second);
    serde_json::to_string(&body).unwrap()
}

#[test]
fn a_page_refuses_a_reused_or_out_of_order_item_place() {
    let published = published_newest_page();
    assert_eq!(published.pointer("/items/0/order"), Some(&"7".into()));
    assert!(serde_json::from_value::<PageBody>(published.clone()).is_ok());

    let following: PageBody = serde_json::from_str(&with_second_item(&published, "8")).unwrap();
    assert_eq!(
        following
            .items
            .iter()
            .map(|item| (item.id.as_str(), item.order.get()))
            .collect::<Vec<_>>(),
        [("item-a", 7), ("item-b", 8)],
    );

    for (order, case) in [("7", "reused"), ("6", "out of order")] {
        let error = PageBodyError::ItemPlaceNotIncreasing {
            index: 1,
            place: order.parse().unwrap(),
        };
        assert_wire_refused::<PageBody>(
            &with_second_item(&published, order),
            "does not follow",
            &error.to_string(),
        );
        let mut built = following.clone();
        built.items[1].order = order.parse().unwrap();
        assert_eq!(built.check(), Err(error), "{case} place");
    }
}

#[test]
fn search_spans_one_machine_and_ends_without_naming_a_session() {
    let first = format!(
        r#"{{"machineId":"{MACHINE_ID}","selector":{{"kind":"words","words":"deploy failed"}},"limit":50,"readVersion":2}}"#
    );
    assert_literal(
        &first,
        &SearchRequest {
            side_lease_id: None,
            machine_id: MACHINE_ID.parse().unwrap(),
            selector: SearchSelector::Words {
                words: "deploy failed".parse().unwrap(),
            },
            limit: 50.try_into().unwrap(),
            read_version: ReadContractVersion::SERVED,
        },
    );
    let next = format!(
        r#"{{"machineId":"{MACHINE_ID}","selector":{{"kind":"next","resultId":"{RESULT_ID}","fromHit":50}},"limit":50,"readVersion":2}}"#
    );
    let decoded: SearchRequest = serde_json::from_str(&next).unwrap();
    assert_eq!(serde_json::to_string(&decoded).unwrap(), next);

    assert_eq!("".parse::<SearchWords>(), Err(SearchWordsError::Empty));
    assert_eq!("a\0b".parse::<SearchWords>(), Err(SearchWordsError::Nul));
    assert_eq!(
        "é".repeat(2049).parse::<SearchWords>(),
        Err(SearchWordsError::TooLong)
    );
    assert!("é".repeat(2048).parse::<SearchWords>().is_ok());
    assert_wire_refused::<SearchRequest>(
        &first.replace("deploy failed", ""),
        "words",
        &SearchWordsError::Empty.to_string(),
    );
    assert_wire_refused::<SearchRequest>(
        &first.replace(
            r#""machineId""#,
            &format!(r#""address":{ADDRESS},"machineId""#),
        ),
        "address",
        "unknown field",
    );

    let ok = format!(
        r#"{{"kind":"ok","body":{{"resultId":"{RESULT_ID}","hits":[{{"address":{ADDRESS},"hit":{HIT},"matchedField":"assistantText","snippet":{{"text":"deploy failed","cut":false}}}}],"next":{{"kind":"more","fromHit":1}},"truncated":false}}}}"#
    );
    let decoded: SearchResponse = serde_json::from_str(&ok).unwrap();
    assert_eq!(serde_json::to_string(&decoded).unwrap(), ok);
    let SearchResponse::Ok { body } = &decoded else {
        panic!("search must read as ok: {decoded:?}")
    };
    assert_eq!(body.next, SearchNext::More { from_hit: 1 });
    assert_eq!(
        body.hits,
        [SearchHit {
            address: address(),
            hit: hit(),
            matched_field: SearchMatchedField::AssistantText,
            snippet: Some(serde_json::from_str(r#"{"cut":false,"text":"deploy failed"}"#).unwrap()),
        }]
    );
    let _: &SearchBody = body;

    // Required example (d): a machine-wide search ending carries the machine, never a session.
    let unavailable = format!(
        r#"{{"kind":"ending","ending":{{"kind":"unavailable","machineId":"{MACHINE_ID}","reason":"recovering"}}}}"#
    );
    assert_literal(
        &unavailable,
        &SearchResponse::Ending {
            ending: MachineReadEnding::Unavailable {
                machine_id: MACHINE_ID.parse().unwrap(),
                reason: UnavailableReason::Recovering,
            },
        },
    );
    assert_wire_refused::<SearchResponse>(
        &format!(
            r#"{{"kind":"ending","ending":{{"kind":"startAgain","address":{ADDRESS},"reason":"pinExpired"}}}}"#
        ),
        "startAgain",
        "unknown variant",
    );
}

/// R55: a hit names its session, history, item, place, revision and the field that matched,
/// with an optional line of text.
#[test]
fn a_search_hit_names_its_revision_and_matched_field_with_or_without_a_snippet() {
    let without_snippet = format!(
        r#"{{"address":{ADDRESS},"hit":{HIT},"matchedField":"toolRequest","snippet":null}}"#
    );
    assert_literal(
        &without_snippet,
        &SearchHit {
            address: address(),
            hit: hit(),
            matched_field: SearchMatchedField::ToolRequest,
            snippet: None,
        },
    );
    for (literal, field) in [
        ("userMessage", SearchMatchedField::UserMessage),
        ("assistantText", SearchMatchedField::AssistantText),
        ("toolRequest", SearchMatchedField::ToolRequest),
    ] {
        assert_literal(&format!(r#""{literal}""#), &field);
    }

    // A tool's output is never searched, so it is never a matched field.
    assert_wire_refused::<SearchHit>(
        &without_snippet.replace("toolRequest", "toolOutput"),
        "toolOutput",
        "unknown variant",
    );
    assert_wire_refused::<SearchHit>(
        &without_snippet.replace(r#","matchedField":"toolRequest""#, ""),
        "matchedField",
        "missing field",
    );
    // The revision lives in the hit reference, once.
    assert_wire_refused::<SearchHit>(
        &without_snippet.replace(r#""snippet":null"#, r#""revision":"40","snippet":null"#),
        "revision",
        "unknown field",
    );
    assert_wire_refused::<SearchHit>(
        &without_snippet.replace(r#","revision":"40""#, ""),
        "revision",
        "missing field",
    );
}

/// Choosing a hit carries the revision it matched at, so two selections of the same item at
/// different revisions stay distinct on the wire and the page can say whether the item changed.
#[test]
fn page_around_carries_the_exact_revision_of_the_chosen_hit() {
    let around = |revision: u64| PageRequest {
        side_lease_id: None,
        address: address(),
        selector: PageSelector::Around {
            target: SearchHitRef {
                revision: revision.into(),
                ..hit()
            },
        },
        limit: 64.try_into().unwrap(),
        max_bytes: 524_288.try_into().unwrap(),
        read_version: ReadContractVersion::SERVED,
    };
    let at_40 = serde_json::to_string(&around(40)).unwrap();
    let at_41 = serde_json::to_string(&around(41)).unwrap();
    assert_ne!(at_40, at_41, "the two selections must differ on the wire");
    assert_eq!(
        at_40,
        format!(
            r#"{{"address":{ADDRESS},"selector":{{"kind":"around","target":{HIT}}},"limit":64,"maxBytes":524288,"readVersion":2}}"#
        )
    );
    assert_eq!(
        at_41,
        at_40.replace(r#""revision":"40""#, r#""revision":"41""#)
    );

    for (wire, revision) in [(&at_40, 40), (&at_41, 41)] {
        let decoded: PageRequest = serde_json::from_str(wire).unwrap();
        let PageSelector::Around { target } = &decoded.selector else {
            panic!("an around selection must read as around: {decoded:?}")
        };
        assert_eq!(target.revision.get(), revision);
        assert_eq!(decoded, around(revision));
    }
}

#[test]
fn waiting_approvals_keep_the_log_apart_from_the_authority() {
    let request = format!(r#"{{"address":{ADDRESS},"pinId":"{PIN_ID}","readVersion":2}}"#);
    assert_literal(
        &request,
        &WaitingApprovalsRequest {
            side_lease_id: None,
            address: address(),
            pin_id: PIN_ID.parse().unwrap(),
            read_version: ReadContractVersion::SERVED,
        },
    );

    let body = format!(
        r#"{{"pinId":"{PIN_ID}","historyId":"{HISTORY_ID}","asOf":"41","observed":[{{"openedAt":"39","turn":"turn-a","request":{{"kind":"visible","approvalRequestId":"{APPROVAL_ID}"}}}},{{"openedAt":"40","turn":null,"request":{{"kind":"redacted"}}}}],"authority":{{"kind":"unavailable"}}}}"#
    );
    assert_literal(
        &body,
        &WaitingApprovalsBody {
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
        },
    );
    assert_wire_refused::<WaitingApprovalsBody>(
        &body.replace(
            r#"{"kind":"redacted"}"#,
            &format!(r#"{{"kind":"redacted","approvalRequestId":"{APPROVAL_ID}"}}"#),
        ),
        "approvalRequestId",
        "unknown field",
    );
    assert_wire_refused::<WaitingApprovalsBody>(
        &body.replace(
            r#"{"kind":"unavailable"}"#,
            r#"{"kind":"listed","requests":[]}"#,
        ),
        "listed",
        "unknown variant",
    );
}
