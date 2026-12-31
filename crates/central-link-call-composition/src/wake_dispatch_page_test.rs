//! A session's wake list over the link stays inside one outbound frame however wide its
//! wakes are: each page is answered as itself, never swapped for a fault, and its
//! continuation walks every wake once.
use std::sync::Arc;

use central_link_protocol::{
    CentralCallReply, CorrelationId, DataFrame, LinkFrame, TypedCallResult,
    check_central_egress_length, encode_central_egress,
    wake_rpc::{WakeCommandRpc, WakeSessionCall},
};
use fleet_rpc::CorrelatedRpc;
use serde_json::{Value, json};
use workspace_ids::WakeId;
use workspace_model::s4a_wake_wire::{WakeAnswer, WakeResult};

use super::{WakeApplied, WakeLinkCall, apply_wake_call};
use crate::composition_test_store::{CompositionStore, CountingIds, FixedClock};

const REGISTERED_MS: i64 = 1_000;
const CALLED_MS: i64 = 60_000;
const DUE: &str = "1970-01-01T00:05:00Z";
const WAKES: u8 = 50;

/// A 4,096-byte agent session name of control characters, which JSON writes six bytes each.
fn widest_agent(number: u8) -> String {
    let mut name = "\u{1}".repeat(4_090);
    name.push_str(&format!("{number:06}"));
    name
}

#[tokio::test]
async fn every_page_of_a_wide_wake_list_fits_one_link_frame_and_walks_every_wake() {
    // Arrange: one session sends a wake to each of fifty sessions whose names each take about
    // 24 KiB of JSON, so fifty listed wakes are far more than one frame.
    let store = CompositionStore::open().await;
    let machine = store.machine().await;
    let ids = Arc::new(CountingIds::default());
    let (creator, secret) = store
        .register_session(&machine, "creator", 1, REGISTERED_MS)
        .await;
    let call = |input: Value| {
        WakeLinkCall::Command(WakeSessionCall {
            session_id: creator.clone(),
            secret: secret.clone(),
            input: serde_json::from_value(input).unwrap(),
        })
    };
    let apply = async |call: WakeLinkCall| {
        let mut loan = store.loan().await;
        let applied = apply_wake_call(
            &mut loan,
            machine.clone(),
            call,
            Arc::new(FixedClock(CALLED_MS)),
            ids.clone(),
        )
        .await
        .unwrap();
        loan.commit().await;
        let WakeApplied::Answered(reply, _) = applied else {
            panic!("expected an answer, got {applied:?}");
        };
        *reply
    };
    let mut sent = Vec::new();
    for number in 0..WAKES {
        let agent = widest_agent(number);
        store
            .register_session(&machine, &agent, number + 2, REGISTERED_MS)
            .await;
        let reply = apply(call(json!({
            "kind": "send", "operationId": format!("019ac19f-aa00-7000-8000-0000000c{number:04x}"),
            "target": {"machineId": machine.machine_id(), "sessionId": agent},
            "timing": {"kind": "at", "at": DUE}, "expiry": {"kind": "none"},
            "text": "check the build", "deliveryMode": "auto", "onExisting": "refuse",
        })))
        .await;
        let CentralCallReply::WakeCommand(envelope) = reply else {
            panic!("expected a wake reply, got {reply:?}");
        };
        let WakeResult::Answered(WakeAnswer::Created { wake_id, .. }) = envelope.body.result else {
            panic!("expected a created wake, got {envelope:?}");
        };
        sent.push(wake_id);
    }
    sent.sort();

    // Act: follow the creator's default-limit pages from the start.
    let (mut listed, mut pages) = (Vec::<WakeId>::new(), Vec::new());
    let mut after: Option<WakeId> = None;
    loop {
        let request = json!({"kind": "list", "afterWakeId": after});
        let reply = apply(call(request.clone())).await;
        let frame = LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id: "019ac19f-aa00-7000-8000-00000000c0de"
                .parse::<CorrelationId>()
                .unwrap(),
            result: Box::new(TypedCallResult::Answered {
                reply: reply.clone(),
            }),
        });
        let (text, substituted) = encode_central_egress(
            &frame,
            central_link_protocol::EgressReader::Mac(central_link_protocol::MacVocabulary::CURRENT),
        )
        .unwrap()
        .into_parts();
        let CentralCallReply::WakeCommand(envelope) = reply else {
            panic!("expected a wake reply, got {reply:?}");
        };
        let expected = WakeCommandRpc::reply_context(&WakeSessionCall {
            session_id: creator.clone(),
            secret: secret.clone(),
            input: serde_json::from_value(request).unwrap(),
        });
        let checked = WakeCommandRpc::check_reply(expected, envelope.body).unwrap();
        let WakeResult::Answered(WakeAnswer::Listed {
            wakes,
            next_after_wake_id,
            ..
        }) = checked.into_result()
        else {
            panic!("expected a page");
        };
        pages.push((
            wakes.len(),
            text.len(),
            substituted,
            check_central_egress_length(text.len()),
        ));
        listed.extend(wakes.into_iter().map(|wake| wake.wake_id));
        match next_after_wake_id {
            Some(next) => after = Some(next),
            None => break,
        }
    }

    // Assert: more than one page, each answered as itself inside one frame, together listing
    // every wake once in ascending order.
    assert!(
        pages.len() > 1 && pages[0].0 < usize::from(WAKES),
        "{pages:?}"
    );
    assert!(
        pages
            .iter()
            .all(|(_, _, substituted, fits)| substituted.is_none() && fits.is_ok()),
        "{pages:?}"
    );
    assert_eq!(listed, sent);
}
