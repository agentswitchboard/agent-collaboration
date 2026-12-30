//! V24, reader half (R55, A18): search is filtered by the caller's scope before anything is
//! counted, kept to its cap, paged, expires on the injected clock, is bound to the scope it
//! was made under, and its hits reopen through a fresh pin.

use std::time::Duration;

use switchboard_session_calls::{
    HitMatch, PageRequest, PageSelector, ReadContractVersion, SearchBody, SearchHit,
    SearchMatchedField, SearchNext, SearchRequest, SearchResponse, SearchSelector,
    SessionCallResponse, SessionReadEnding, SessionTargetError,
};
use switchboard_session_log::SessionLogEventPayload;
use switchboard_session_ports::{SessionReadPort, VerifiedReadPrincipal};
use switchboard_session_read_service::{ReadConnection, ReadLimits};
use workspace_ids::MachineId;

use crate::support::{Rig, body_of, finished, limit, person, reply, ticket_reader, workspace};

fn small_limits() -> ReadLimits {
    ReadLimits {
        search_hit_cap: 3,
        search_page_hits: 2,
        ..ReadLimits::default()
    }
}

async fn search(
    connection: &ReadConnection,
    principal: &VerifiedReadPrincipal,
    machine_id: MachineId,
    selector: SearchSelector,
) -> SearchResponse {
    connection
        .search(
            principal,
            SearchRequest {
                side_lease_id: None,
                machine_id,
                selector,
                limit: limit(10),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await
}

fn words(text: &str) -> SearchSelector {
    SearchSelector::Words {
        words: text.parse().expect("words"),
    }
}

fn answered(response: SearchResponse) -> SearchBody {
    match response {
        SearchResponse::Ok { body } => body,
        other @ SearchResponse::Ending { .. } => panic!("expected hits, got {other:?}"),
    }
}

fn snippets(hits: &[SearchHit]) -> Vec<String> {
    hits.iter()
        .map(|hit| {
            hit.snippet
                .as_ref()
                .map(|text| text.text().to_owned())
                .unwrap_or_default()
        })
        .collect()
}

#[tokio::test]
async fn hidden_sessions_add_nothing_to_hits_counts_or_truncation() {
    let rig = Rig::open_with(small_limits()).await;
    let (a, b) = (workspace(1), workspace(2));
    let in_a = rig.add_session("in-a", Some(&a), true).await;
    let in_b = rig.add_session("in-b", Some(&b), true).await;
    let local = rig.add_session("local", None, true).await;
    rig.save(&in_a, finished("a1", 1, "heron visible one"))
        .await;
    rig.save(&in_a, finished("a2", 2, "heron visible two"))
        .await;
    for index in 1..=5 {
        rig.save(
            &in_b,
            finished(&format!("b{index}"), index, "heron hidden workspace"),
        )
        .await;
        rig.save(
            &local,
            finished(&format!("l{index}"), index, "heron hidden local"),
        )
        .await;
    }
    let reader = ticket_reader(person(2), &[&a]);

    let body = answered(search(&rig.connect(), &reader, rig.machine_id(), words("heron")).await);

    assert_eq!(body.hits.len(), 2);
    assert!(
        !body.truncated,
        "five hidden hits in each of two sessions must not set truncated"
    );
    assert_eq!(body.next, SearchNext::Exhausted);
    assert!(
        body.hits
            .iter()
            .all(|hit| hit.address.session_id == in_a.address.session_id)
    );
    assert!(
        snippets(&body.hits)
            .iter()
            .all(|snippet| snippet.contains("visible")),
        "{:?}",
        snippets(&body.hits)
    );
    assert!(
        body.hits
            .iter()
            .all(|hit| hit.matched_field == SearchMatchedField::AssistantText)
    );
}

#[tokio::test]
async fn a_result_set_keeps_its_cap_pages_and_expires_on_the_injected_clock() {
    let rig = Rig::open_with(small_limits()).await;
    let a = workspace(1);
    let in_a = rig.add_session("in-a", Some(&a), true).await;
    for index in 1..=4 {
        rig.save(&in_a, finished(&format!("a{index}"), index, "osprey"))
            .await;
    }
    let reader = ticket_reader(person(2), &[&a]);
    let connection = rig.connect();

    let first = answered(search(&connection, &reader, rig.machine_id(), words("osprey")).await);
    assert_eq!(first.hits.len(), 2, "a page holds at most the page size");
    assert!(first.truncated, "four hits against a cap of three");
    let SearchNext::More { from_hit } = first.next else {
        panic!("more hits");
    };
    let second = answered(
        search(
            &connection,
            &reader,
            rig.machine_id(),
            SearchSelector::Next {
                result_id: first.result_id.clone(),
                from_hit,
            },
        )
        .await,
    );
    assert_eq!(second.hits.len(), 1, "the set keeps only its cap");
    assert_eq!(second.next, SearchNext::Exhausted);

    rig.clock.advance(Duration::from_secs(30)).expect("advance");
    let expired = search(
        &connection,
        &reader,
        rig.machine_id(),
        SearchSelector::Next {
            result_id: first.result_id,
            from_hit: 0,
        },
    )
    .await;
    assert_eq!(
        serde_json::to_string(&expired).expect("encode"),
        r#"{"kind":"ending","ending":{"kind":"refused"}}"#
    );
}

#[tokio::test]
async fn a_continuation_under_a_renewed_narrower_ticket_is_refused_and_leaks_nothing() {
    let rig = Rig::open_with(small_limits()).await;
    let (a, b) = (workspace(1), workspace(2));
    let in_a = rig.add_session("in-a", Some(&a), true).await;
    let in_b = rig.add_session("in-b", Some(&b), true).await;
    rig.save(&in_a, finished("a1", 1, "plover from a")).await;
    for index in 1..=3 {
        rig.save(
            &in_b,
            finished(&format!("b{index}"), index, "plover from b"),
        )
        .await;
    }
    let wide = ticket_reader(person(2), &[&a, &b]);
    let narrower = ticket_reader(person(2), &[&a]);
    let connection = rig.connect();

    let first = answered(search(&connection, &wide, rig.machine_id(), words("plover")).await);
    assert!(first.truncated);
    let continued = search(
        &connection,
        &narrower,
        rig.machine_id(),
        SearchSelector::Next {
            result_id: first.result_id.clone(),
            from_hit: 2,
        },
    )
    .await;
    let encoded = serde_json::to_string(&continued).expect("encode");
    assert_eq!(encoded, r#"{"kind":"ending","ending":{"kind":"refused"}}"#);
    assert!(!encoded.contains("from b"));

    let fresh = answered(search(&connection, &narrower, rig.machine_id(), words("plover")).await);
    assert_eq!(fresh.hits.len(), 1);
    assert!(
        !fresh.truncated,
        "a fresh search recounts under the narrower scope"
    );
    let retried = search(
        &connection,
        &wide,
        rig.machine_id(),
        SearchSelector::Next {
            result_id: first.result_id,
            from_hit: 2,
        },
    )
    .await;
    assert!(
        matches!(retried, SearchResponse::Ending { .. }),
        "a set presented under another scope is dropped, not kept for its first scope"
    );
}

async fn around(
    connection: &ReadConnection,
    principal: &VerifiedReadPrincipal,
    hit: &SearchHit,
) -> switchboard_session_calls::PageResponse {
    connection
        .page(
            principal,
            PageRequest {
                side_lease_id: None,
                address: hit.address.clone(),
                selector: PageSelector::Around {
                    target: hit.hit.clone(),
                },
                limit: limit(3),
                max_bytes: limit(1 << 20),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await
}

#[tokio::test]
async fn a_hit_reopens_under_a_fresh_pin_and_reports_correction_replacement_and_revocation() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let session = rig.add_session("in-a", Some(&a), true).await;
    rig.save(&session, finished("before", 1, "earlier")).await;
    rig.save(&session, finished("hit", 2, "curlew sighting"))
        .await;
    rig.save(&session, finished("after", 3, "later")).await;
    let reader = ticket_reader(person(2), &[&a]);
    let connection = rig.connect();
    let hit = answered(search(&connection, &reader, rig.machine_id(), words("curlew")).await)
        .hits
        .remove(0);

    let unchanged = body_of(around(&connection, &reader, &hit).await);
    assert_eq!(unchanged.hit, Some(HitMatch::Unchanged));
    assert_eq!(
        unchanged
            .items
            .iter()
            .map(|item| item.order.get())
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );

    rig.save(
        &session,
        SessionLogEventPayload::ItemCorrected {
            item: reply("hit", 2, "curlew sighting, corrected"),
        },
    )
    .await;
    let changed = body_of(around(&connection, &reader, &hit).await);
    assert_eq!(changed.hit, Some(HitMatch::Changed));
    assert_ne!(
        changed.pin_id, unchanged.pin_id,
        "each reopen takes a fresh pin"
    );

    rig.writer
        .replace_history(&session.key, false)
        .await
        .expect("replace");
    assert_eq!(
        around(&connection, &reader, &hit).await,
        SessionCallResponse::TargetError {
            address: hit.address.clone(),
            error: SessionTargetError::HitExpired,
        }
    );

    rig.gate.advance_workspace_auth_epoch(&person(2), &a, 2);
    assert_eq!(
        around(&connection, &reader, &hit).await,
        SessionCallResponse::Ending {
            ending: SessionReadEnding::Refused,
        }
    );
}
