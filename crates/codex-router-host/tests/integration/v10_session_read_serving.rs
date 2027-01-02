//! `mac-cutover/V10` (`DEL-15`): an admitted direct `/mcp/session` caller reads a registered
//! session through the read tools the Host composes for its enrollment, over a real Tokio
//! Central, a real machine link and ticket authority feed, and real HTTP, on one injected clock
//! (Lead decisions G12, G13).
//!
//! V10 case 5 (types crates build for the host and `wasm32-unknown-unknown`) is owned by
//! `workspace-architecture-check/tests/integration/session_read_policy.rs`; case 6 (schema round
//! trips, a position above 2^53) by `switchboard-session-calls`' contract tests. Case 8's proof
//! over `host.sock` across a completed `RestartRouter` runs the whole Host in
//! `host_socket_owner_proof`. The live Haiku case is an explicit, ignored gate.

#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "a journey stops at the first broken fixture precondition"
)]
#![expect(
    clippy::indexing_slicing,
    reason = "replies are read by indexing serde_json values; a missing key reads as null and fails the assertion that names it"
)]

mod daily_commands;
mod harness_accounts_enrollment;
mod helper_turn_ended_notices;
mod host_socket_owner_proof;
mod live_claude_haiku;
mod live_session;
mod live_session_items;
mod managed_codex_admission;
mod read_client;
mod real_tailscale;
mod seeded_session;
mod session_command_serving;
mod stack;
mod v34_host_draft_kill;
pub(crate) mod whole_way;

use read_client::ticket_credential;
use seeded_session::SEEDED_REPLY;
use serde_json::{Value, json};
use stack::{Exposure, V10Stack};
use switchboard_session_calls::{
    FollowRequest, FollowStart, PageRequest, PageSelector, ReadContractVersion,
};

fn page_request(stack: &V10Stack) -> Value {
    serde_json::to_value(PageRequest {
        side_lease_id: None,
        address: stack.address(),
        selector: PageSelector::Newest,
        limit: 5.try_into().expect("limit"),
        max_bytes: (1_u32 << 20).try_into().expect("bytes"),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("page request")
}

fn follow_request(stack: &V10Stack, start: FollowStart) -> Value {
    serde_json::to_value(FollowRequest {
        side_lease_id: None,
        address: stack.address(),
        start,
        max_bytes: (1_u32 << 20).try_into().expect("bytes"),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("follow request")
}

/// The one refusal every refused read answers: nothing about the session.
fn refused() -> Value {
    json!({"kind": "ending", "ending": {"kind": "refused"}})
}

/// The seeded reply as a read delivers it.
fn seeded_item() -> Value {
    json!({
        "id": "i1", "turn": "turn-1", "order": "1", "firstSeenAtMs": 1000,
        "body": {"kind": "assistant", "group": {"id": "group-1", "order": "1"},
            "body": {"kind": "message", "text": {"text": SEEDED_REPLY, "cut": false}}},
    })
}

/// V10 cases 1 (kept history, deterministic part) and 3 (saved but not loaded): with a
/// Central-issued ticket admitted against the feed the Mac's real link synced, inspect reports
/// the session saved but not loaded, a page returns its kept history, and a baseline follow
/// sends that history once, as of the saved head, before any live event.
#[tokio::test]
async fn an_admitted_caller_reads_the_kept_history_of_a_saved_session() {
    let mut stack = V10Stack::start().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);

    let answer = stack.inspect_when_ready(&ticket).await;
    assert_eq!(
        (answer.status, answer.content_type.as_str()),
        (200, "application/json")
    );
    let inspected = answer.structured();
    assert_eq!(inspected["kind"], "ok", "{inspected}");
    assert_eq!(
        inspected["address"],
        serde_json::to_value(stack.address()).expect("address")
    );
    let readiness = &inspected["body"]["readiness"];
    assert_eq!(readiness["kind"], "savedNotLoaded", "{inspected}");
    assert_eq!(readiness["savedHead"], "1");

    let page = stack
        .reader
        .call("session_read_page", &page_request(&stack), Some(&ticket))
        .await
        .expect("page exchange")
        .structured();
    assert_eq!(page["kind"], "ok", "{page}");
    assert_eq!(page["body"]["items"], json!([seeded_item()]));
    assert_eq!(page["body"]["asOf"], "1");
    assert_eq!(page["body"]["historyId"], readiness["historyId"]);

    let follow = stack
        .reader
        .follow_events(
            &follow_request(&stack, FollowStart::BaselineAsOf { as_of: None }),
            &ticket,
            1,
        )
        .await
        .expect("follow exchange");
    assert_eq!(
        follow,
        vec![json!({
            "jsonrpc": "2.0",
            "method": "notifications/switchboard/session_follow_frame",
            "params": {"frame": {
                "kind": "baseline", "ordinal": 1, "historyId": readiness["historyId"],
                "asOf": "1", "items": [seeded_item()],
            }},
        })]
    );
    stack.stop().await;
}

/// V10 case 4 and the over-cap half of case 7: a caller with no credential, an admitted caller
/// naming a session it may not read, a three-part address at the top and nested in a follow
/// position, and a 16,385-byte ticket each get the same refusal, carrying nothing about the
/// session.
#[tokio::test]
async fn refused_callers_and_three_part_forms_learn_nothing() {
    let mut stack = V10Stack::start().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;

    let three_part = json!({
        "endpoint": {
            "serviceId": String::from(stack.session.endpoint.service_id.clone()),
            "endpointId": String::from(stack.session.endpoint.endpoint_id.clone()),
        },
        "sessionId": String::from(stack.session.session_id.clone()),
    });
    let mut top_level = page_request(&stack);
    top_level["address"] = three_part.clone();
    let mut nested = follow_request(&stack, FollowStart::BaselineAsOf { as_of: None });
    nested["start"] = json!({"kind": "afterPosition", "position": three_part});
    let over_cap = ticket_credential(&"A".repeat(16_385));
    let mut other_session = page_request(&stack);
    other_session["address"] =
        serde_json::to_value(stack.address_of("not-this-mac")).expect("address");

    let cases: [(&str, Value, Option<&str>); 4] = [
        ("no credential", page_request(&stack), None),
        ("unknown session", other_session, Some(&ticket)),
        ("three-part address", top_level, Some(&ticket)),
        ("16,385-byte ticket", page_request(&stack), Some(&over_cap)),
    ];
    let mut bodies = Vec::new();
    for (case, arguments, credential) in cases {
        let answer = stack
            .reader
            .call("session_read_page", &arguments, credential)
            .await
            .expect("read exchange");
        assert_eq!(answer.status, 200, "{case}: {}", answer.body);
        assert_eq!(answer.structured(), refused(), "{case}: {}", answer.body);
        bodies.push(answer.body);
    }
    assert!(
        bodies.windows(2).all(|pair| pair[0] == pair[1]),
        "every refusal is the same bytes: {bodies:?}"
    );

    // A follow's refusal is its own end frame, which can carry no position.
    let follow = stack
        .reader
        .follow_events(&nested, &ticket, 1)
        .await
        .expect("follow exchange");
    assert_eq!(
        follow
            .iter()
            .map(|message| message["result"]["structuredContent"].clone())
            .collect::<Vec<_>>(),
        vec![json!({"kind": "end", "ordinal": 1, "end": {"kind": "refused"}})]
    );
    stack.stop().await;
}

/// V10 case 2, at the Host: the kept history and its id survive a Host restart, a position in a
/// Router run that is not this one (a run before the restart) and a position in another
/// session's history are each answered with one start-again and no session record, and no
/// session is created.
#[tokio::test]
async fn positions_from_another_run_or_history_start_again_after_a_restart() {
    let mut stack = V10Stack::start().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    let before = stack
        .reader
        .call("session_read_page", &page_request(&stack), Some(&ticket))
        .await
        .expect("page before restart")
        .structured();

    stack.restart().await;
    stack.inspect_when_ready(&ticket).await;
    let after = stack
        .reader
        .call("session_read_page", &page_request(&stack), Some(&ticket))
        .await
        .expect("page after restart")
        .structured();
    assert_eq!(after["body"]["historyId"], before["body"]["historyId"]);
    assert_eq!(after["body"]["items"], before["body"]["items"]);

    let other_run = json!({"kind": "afterPosition", "position": {
        "kind": "inMemoryRun",
        "routerRunId": "019f0000-0000-7000-8000-00000000a001",
        "event": "1",
    }});
    let other_history = json!({"kind": "afterPosition", "position": {
        "kind": "savedHistory",
        "historyId": "019f0000-0000-7000-8000-00000000a002",
        "event": "1",
    }});
    let address = serde_json::to_value(stack.address()).expect("address");
    for (start, reason) in [
        (other_run, "runRestarted"),
        (other_history, "positionUnknown"),
    ] {
        let mut request = follow_request(&stack, FollowStart::BaselineAsOf { as_of: None });
        request["start"] = start;
        let answered = stack
            .reader
            .follow_events(&request, &ticket, 1)
            .await
            .expect("follow exchange");
        assert_eq!(
            answered
                .iter()
                .map(|message| message["result"]["structuredContent"].clone())
                .collect::<Vec<_>>(),
            vec![json!({"kind": "end", "ordinal": 1, "end": {
                "kind": "ended",
                "ending": {"kind": "startAgain", "address": address, "reason": reason},
                "lastPosition": null,
            }})],
            "{reason}"
        );
    }
    let inspected = stack.inspect(Some(&ticket)).await.structured();
    assert_eq!(inspected["body"]["readiness"]["kind"], "savedNotLoaded");
    stack.stop().await;
}

/// V10 case 7 (`pq-cryptography/R3`, V2): Central's canonical ticket for the owner's 160
/// served workspaces reads the session on loopback and on the Tailscale route the runtime
/// serves through Tailscale Serve, with normal MCP headers; a 16,385-byte token gets the one
/// refusal on loopback and HTTP 401 before the MCP layer on the proxied Tailscale listener,
/// before any decode or signature check could tell it apart.
#[tokio::test]
async fn a_160_workspace_ticket_reads_on_loopback_and_through_tailscale() {
    let mut stack = V10Stack::start_with(Exposure::Tailscale).await;
    stack.give_owner_workspaces(159).await;
    let issued = stack.owner_issued_ticket().await;
    assert_eq!(
        issued.workspace_ids.len(),
        160,
        "the ticket names 160 workspaces"
    );
    assert!(issued.token.len() <= 16_384, "{} bytes", issued.token.len());
    let ticket = ticket_credential(&issued.token);
    let over_cap = ticket_credential(&"A".repeat(16_385));

    let loopback = stack.inspect_when_ready(&ticket).await.structured();
    assert_eq!(loopback["kind"], "ok", "{loopback}");
    let tailnet = stack.tailnet_reader();
    for (route, reader, proxied) in [
        ("loopback", &stack.reader, false),
        ("tailscale", &tailnet, true),
    ] {
        let page = reader
            .call("session_read_page", &page_request(&stack), Some(&ticket))
            .await
            .expect("page exchange");
        assert_eq!(page.status, 200, "{route}: {}", page.body);
        assert_eq!(
            page.structured()["body"]["items"],
            json!([seeded_item()]),
            "{route}: {}",
            page.body
        );
        let refused_page = reader
            .call("session_read_page", &page_request(&stack), Some(&over_cap))
            .await
            .expect("over-cap exchange");
        if proxied {
            assert_eq!(refused_page.status, 401, "{route}: {}", refused_page.body);
        } else {
            assert_eq!(
                refused_page.structured(),
                refused(),
                "{route}: {}",
                refused_page.body
            );
        }
    }
    stack.stop().await;
}

/// V10 case 7's real-route freeze gate (`pq-cryptography/R3`, V2; Reviewer A1): the same
/// 160-workspace ticket and over-cap token, on loopback and over HTTPS through this machine's
/// real Tailscale Serve with normal certificate checks. Serve runs on an isolated port the
/// caller allocates, never the production Router's, and its configuration is left as found:
/// `V10_REAL_TAILSCALE_HTTPS_PORT=<port> cargo nextest run -p codex-router-host --all-features
/// --test integration --run-ignored only a_160_workspace_ticket_reads_over_real_tailscale_serve`.
#[tokio::test]
#[ignore = "real Tailscale Serve HTTPS freeze gate (PQ V2 / V10.7); requires V10_REAL_TAILSCALE_HTTPS_PORT"]
async fn a_160_workspace_ticket_reads_over_real_tailscale_serve() {
    let https_port = real_tailscale::allocated_https_port();
    switchboard_outbound_tls::install_post_quantum_tls_provider().expect("TLS provider");
    let serve_before = real_tailscale::tailscale_json(&["serve", "status", "--json"]);
    let mut stack = V10Stack::start_with(Exposure::RealTailscale { https_port }).await;
    stack.give_owner_workspaces(159).await;
    let issued = stack.owner_issued_ticket().await;
    assert_eq!(
        issued.workspace_ids.len(),
        160,
        "the ticket names 160 workspaces"
    );
    assert!(issued.token.len() <= 16_384, "{} bytes", issued.token.len());
    let ticket = ticket_credential(&issued.token);
    let over_cap = ticket_credential(&"A".repeat(16_385));

    let loopback = stack.inspect_when_ready(&ticket).await.structured();
    assert_eq!(loopback["kind"], "ok", "{loopback}");
    let tailnet = real_tailscale::tailnet_https_reader(https_port);
    for (route, reader, proxied) in [
        ("loopback", &stack.reader, false),
        ("tailscale https", &tailnet, true),
    ] {
        let page = reader
            .call("session_read_page", &page_request(&stack), Some(&ticket))
            .await
            .unwrap_or_else(|error| panic!("{route} page exchange: {error}"));
        assert_eq!(page.status, 200, "{route}: {}", page.body);
        assert_eq!(
            page.structured()["body"]["items"],
            json!([seeded_item()]),
            "{route}: {}",
            page.body
        );
        let refused_page = reader
            .call("session_read_page", &page_request(&stack), Some(&over_cap))
            .await
            .unwrap_or_else(|error| panic!("{route} over-cap exchange: {error}"));
        if proxied {
            assert_eq!(refused_page.status, 401, "{route}: {}", refused_page.body);
        } else {
            assert_eq!(
                refused_page.structured(),
                refused(),
                "{route}: {}",
                refused_page.body
            );
        }
    }
    stack.stop().await;
    assert_eq!(
        real_tailscale::serve_status_after_stop(&serve_before),
        serve_before,
        "the stopped Host left Tailscale Serve as it found it"
    );
}
