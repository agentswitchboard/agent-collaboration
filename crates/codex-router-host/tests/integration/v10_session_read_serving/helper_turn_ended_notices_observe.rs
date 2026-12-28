//! Notice formatting, target parsing, and served `events_observe` call helpers for the joined
//! Host helper-turn-ended notice tests.

use std::path::Path;

use collaboration_protocol::SessionRef as HubSessionRef;
use router_clock::RuntimeClock as _;
use serde_json::{Value, json};

use super::super::stack::V10Stack;
use super::support::assert_stack_alive;

pub(super) fn cut_off_notice(helper: &HubSessionRef) -> String {
    let target = serde_json::to_string(helper).expect("helper SessionRef serializes");
    format!(
        "Router notice: your helper was cut off because the Router stopped. \
         To go on, load it if it is not loaded, and send it the next prompt, target {target}."
    )
}

pub(super) fn finished_notice(helper: &HubSessionRef) -> String {
    let target = serde_json::to_string(helper).expect("helper SessionRef serializes");
    format!(
        "Router notice: your helper finished its turn. \
         Read what it said with events_observe, target {target} \
         (it also needs timeoutSeconds, maxEvents and maxBytes), or send it the next prompt."
    )
}

/// Extracts the real `Authorization: Bearer ...` header issued to a session on its
/// `router-session` MCP server from `behavior-agent`'s receipt (matching the first `session/new`
/// on initial start, or `session/load` / `session/resume` for `session_id` after restart).
pub(super) fn parent_session_authorization(receipt_path: &Path) -> String {
    let content = std::fs::read_to_string(receipt_path).expect("read live agent receipt");
    content
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|frame| {
            matches!(
                frame.get("method").and_then(Value::as_str),
                Some("session/new" | "session/load" | "session/resume")
            )
        })
        .and_then(|frame| {
            frame
                .pointer("/params/mcpServers")
                .and_then(Value::as_array)
                .and_then(|servers| {
                    servers.iter().find(|server| {
                        server.get("name").and_then(Value::as_str) == Some("router-session")
                    })
                })
                .and_then(|server| server.get("headers").and_then(Value::as_array))
                .and_then(|headers| {
                    headers.iter().find(|header| {
                        header.get("name").and_then(Value::as_str) == Some("Authorization")
                    })
                })
                .and_then(|header| header.get("value").and_then(Value::as_str))
                .map(str::to_owned)
        })
        .expect("parent session/new receipt carries router-session Authorization header")
}

/// Parses the tool name and exact JSON `target` argument straight out of a helper turn notice.
pub(super) fn parse_notice_observe_call(notice: &str) -> (&str, Value) {
    let after_with = notice
        .split_once("Read what it said with ")
        .expect("notice must instruct caller which tool to call")
        .1;
    let (tool, rest) = after_with
        .split_once(", target ")
        .expect("notice must include `, target <json>` arguments for the observe tool");
    let target_json = rest
        .split_once(
            " (it also needs timeoutSeconds, maxEvents and maxBytes), or send it the next prompt.",
        )
        .expect(
            "notice must end with ` (it also needs timeoutSeconds, maxEvents and maxBytes), or send it the next prompt.`",
        )
        .0;
    let target: Value = serde_json::from_str(target_json).unwrap_or_else(|error| {
        panic!("notice target must be valid JSON ({error}): {target_json}")
    });
    (tool, target)
}

/// Parses the exact `HubSessionRef` target out of a Router-stopped cut-off notice so the joined
/// Host test loads and prompts the helper using the exact target carried in the message.
pub(super) fn parse_cut_off_notice_target(notice: &str) -> HubSessionRef {
    let after_target = notice
        .split_once("To go on, load it if it is not loaded, and send it the next prompt, target ")
        .expect("cut-off notice must include load/prompt target")
        .1;
    let target_json = after_target
        .strip_suffix('.')
        .expect("cut-off notice must end with a period");
    serde_json::from_str(target_json).unwrap_or_else(|error| {
        panic!("cut-off notice target must deserialize as SessionRef ({error}): {target_json}")
    })
}

/// Calls the served MCP tool extracted from the notice as the parent's session and returns the
/// final JSON-RPC response payload, advancing the injected `ManualClock` only after
/// `events_observe` has finished `attach()` and parked on its live deadline wait (zero wall-clock
/// sleeps, zero race against `attach()` under CPU contention).
pub(super) async fn call_served_observe_as_parent(
    stack: &V10Stack,
    tool: &str,
    target: Value,
    parent_authorization: &str,
) -> Value {
    let timeout_seconds = 1_u64;
    let arguments = json!({
        "target": target,
        "timeoutSeconds": timeout_seconds,
        "maxEvents": 100,
        "maxBytes": 65_536,
    });
    let checkpoint = stack.clock.wait_checkpoint();
    let expected_deadline = stack
        .clock
        .monotonic_now()
        .checked_add(std::time::Duration::from_secs(timeout_seconds))
        .expect("observation deadline fits");
    let call = stack
        .reader
        .call(tool, &arguments, Some(parent_authorization));
    tokio::pin!(call);
    let mut advanced = false;
    let answer = loop {
        assert_stack_alive(stack, "waiting for served events_observe response");
        if !advanced {
            let matching = stack
                .clock
                .wait_registrations_since(checkpoint)
                .into_iter()
                .filter(|registration| registration.deadline == expected_deadline)
                .collect::<Vec<_>>();
            let attach_wait_done = matching.iter().any(|registration| registration.dropped);
            let live_wait_parked = matching.iter().any(|registration| {
                !registration.dropped && registration.first_polled_at.is_some()
            });
            if attach_wait_done && live_wait_parked {
                stack
                    .clock
                    .advance(std::time::Duration::from_secs(timeout_seconds))
                    .expect("manual clock advances for observation deadline");
                advanced = true;
            }
        }
        tokio::select! {
            biased;
            response = &mut call => break response.expect("served observe call answered"),
            () = tokio::task::yield_now() => {}
        }
    };
    assert_eq!(
        answer.status, 200,
        "served {tool} call as parent session must succeed: {}",
        answer.body
    );
    if answer.content_type.starts_with("text/event-stream") {
        answer
            .body
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .filter_map(|payload| serde_json::from_str::<Value>(payload).ok())
            .find(|message| message.get("result").is_some() || message.get("error").is_some())
            .unwrap_or_else(|| panic!("SSE stream contained no JSON-RPC response: {}", answer.body))
    } else {
        serde_json::from_str(&answer.body)
            .unwrap_or_else(|error| panic!("invalid JSON-RPC body ({error}): {}", answer.body))
    }
}
