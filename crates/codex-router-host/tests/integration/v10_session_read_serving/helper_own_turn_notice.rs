//! The Advisor's case of 28 December: a helper leaves a command in the background, its
//! turn ends, the command ends, and Claude answers by itself. The answer is saved and shown
//! like any other, and the Lead hears of it once.

use serde_json::Value;
use switchboard_session_calls::{PageRequest, PageSelector, ReadContractVersion};

use super::super::live_session::prompt;
use super::super::read_client::ticket_credential;
use super::super::stack::V10Stack;
use super::observe::finished_notice;
use super::support::{
    assert_stack_alive, read_direct_inbox_bodies, start_stack_with_parent_and_helper,
    step_mark_expecting_flush, step_minute_marks, wait_for_direct_inbox_nonempty,
};

/// The helper's newest items, as a reader gets them.
async fn newest_items(stack: &V10Stack, ticket: &str, helper_id: &str) -> Vec<Value> {
    let request = serde_json::to_value(PageRequest {
        side_lease_id: None,
        address: stack.address_of(helper_id),
        selector: PageSelector::Newest,
        limit: std::num::NonZeroU32::new(50).expect("positive"),
        max_bytes: std::num::NonZeroU32::new(1 << 20).expect("positive"),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("page request");
    let page = stack
        .reader
        .call("session_read_page", &request, Some(ticket))
        .await
        .expect("page exchange")
        .structured();
    page["body"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("a page of items: {page}"))
        .clone()
}

#[tokio::test]
async fn an_answer_after_the_turn_is_saved_and_shown_and_told_to_the_lead_once() {
    // Arrange: the helper's prompted turn ends, and its Lead has the notice of it.
    let (mut stack, parent, helper, helper_id) = start_stack_with_parent_and_helper(
        "019f0000-0000-7000-8000-00000000e901",
        "019f0000-0000-7000-8000-00000000e902",
    )
    .await;
    prompt(
        &stack,
        &helper,
        "019f0000-0000-7000-8000-00000000e903",
        "leave a command in the background",
    )
    .await;
    step_mark_expecting_flush(&mut stack).await;
    let first = wait_for_direct_inbox_nonempty(&stack, &parent).await;

    // Act: the command ends, and the helper answers by itself.
    node_test_fixture::release_fixture(stack.live_agent_receipt(), ".command-ends")
        .expect("end the command");
    let ticket = ticket_credential(&stack.owner_ticket().await);
    let answer = loop {
        assert_stack_alive(&stack, "waiting for the helper's own answer");
        stack.runtime().until_session_log_idle_for_test().await;
        let items = newest_items(&stack, &ticket, &helper_id).await;
        if let Some(item) = items
            .into_iter()
            .find(|item| item["body"]["body"]["text"]["text"] == "FERTIG")
        {
            break item;
        }
        tokio::task::yield_now().await;
    };
    step_mark_expecting_flush(&mut stack).await;
    let _ = step_minute_marks(&mut stack, 3).await;
    let told = read_direct_inbox_bodies(&stack, &parent).await;

    // Assert
    assert_eq!(first, [finished_notice(&helper)]);
    assert!(
        answer["turn"].is_string(),
        "the answer stands in a turn of its own: {answer}"
    );
    assert_eq!(
        told,
        [finished_notice(&helper), finished_notice(&helper)],
        "one notice for the prompted turn and one for the helper's own"
    );
    stack.stop().await;
}
