use super::*;
#[tokio::test]
async fn reattaching_at_the_last_saved_position_resumes_without_repeat_or_loss() {
    use switchboard_session_payloads::{AssistantBody, ItemBody};
    let mut stack = V10Stack::start_live().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    let target = create_live_session(&stack, "019f0000-0000-7000-8000-00000000f031").await;
    let address = stack.address_of(&String::from(target.session_id.clone()));
    let registered = async || {
        stack
            .central
            .host
            .list_registered_sessions_for_test(&stack.central.organization_id)
            .await
            .expect("registered sessions")
            .len()
    };
    let session_count = registered().await;
    let follow = |start| {
        serde_json::to_value(FollowRequest {
            side_lease_id: None,
            address: address.clone(),
            start,
            max_bytes: limit(1 << 20),
            read_version: ReadContractVersion::SERVED,
        })
        .expect("follow request")
    };

    prompt(
        &stack,
        &target,
        "019f0000-0000-7000-8000-00000000f032",
        "the earlier exchange",
    )
    .await;
    let mut stream = stack
        .reader
        .open_follow(&follow(FollowStart::BaselineAsOf { as_of: None }), &ticket)
        .await
        .expect("first follow");
    let FollowFrame::Baseline {
        history_id,
        as_of,
        items,
        ..
    } = next_checked_frame(&mut stream).await
    else {
        panic!("missing first baseline")
    };
    let mut earlier: BTreeMap<_, _> = items
        .into_iter()
        .map(|item| (item.id.clone(), item))
        .collect();
    let mut last_event = as_of;
    while !earlier
        .values()
        .any(|item| assistant_reply(item, "beforeafter"))
    {
        match next_checked_frame(&mut stream).await {
            FollowFrame::Event {
                position:
                    SessionPosition::SavedHistory {
                        history_id: current,
                        event,
                    },
                record,
                ..
            } => {
                assert_eq!(current, history_id);
                assert!(event > last_event);
                last_event = event;
                if let SessionEventPayload::Item { item } = record.payload {
                    earlier.insert(item.id.clone(), *item);
                }
            }
            FollowFrame::OpenText { .. } | FollowFrame::TextAddition { .. } => {}
            other => panic!("unexpected first follow frame {other:?}"),
        }
    }
    drop(stream);

    prompt(
        &stack,
        &target,
        "019f0000-0000-7000-8000-00000000f033",
        TOOL_TURN_PROMPT,
    )
    .await;
    prompt(
        &stack,
        &target,
        "019f0000-0000-7000-8000-00000000f034",
        "the third exchange",
    )
    .await;
    // Prompt settlement can precede publication. The third reply follows every
    // second-turn save, including a tool finish that may trail the second reply.
    let after_position = FollowStart::AfterPosition {
        position: SessionPosition::SavedHistory {
            history_id: history_id.clone(),
            event: last_event,
        },
    };
    let mut signal = stack
        .reader
        .open_follow(&follow(after_position.clone()), &ticket)
        .await
        .expect("wait for the third reply");
    let third = follow_through_plain_reply(&mut signal, &history_id, last_event, &earlier).await;
    drop(signal);
    let saved = detached_events(&stack, &history_id, last_event, third).await;
    let page_request = serde_json::to_value(PageRequest {
        side_lease_id: None,
        address: address.clone(),
        selector: PageSelector::Newest,
        limit: limit(64),
        max_bytes: limit(1 << 20),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("page request");
    let answer = stack
        .reader
        .call("session_read_page", &page_request, Some(&ticket))
        .await
        .expect("page while detached");
    let page = super::super::live_claude_haiku::checked_page(answer.structured());
    assert_eq!(page.history_id, history_id);
    assert!(page.as_of >= third);
    let later: Vec<_> = page
        .items
        .iter()
        .filter(|item| !earlier.contains_key(&item.id))
        .collect();
    assert!(later.iter().any(|item| assistant_reply(item, "before")));
    assert!(later.iter().any(|item| matches!(
        item.body,
        ItemBody::Assistant {
            body: AssistantBody::ToolCall { .. },
            ..
        }
    )));
    assert!(later.iter().any(|item| assistant_reply(item, "after")));
    assert_eq!(
        later
            .iter()
            .filter(|item| assistant_reply(item, "beforeafter"))
            .count(),
        1,
        "the detached page includes the third reply once"
    );

    let mut streams = Vec::new();
    for start in [
        after_position,
        FollowStart::AfterPage {
            history_id: history_id.clone(),
            as_of: last_event,
        },
    ] {
        let mut resumed = stack
            .reader
            .open_follow(&follow(start.clone()), &ticket)
            .await
            .expect("reattach");
        let mut previous = last_event;
        let mut replayed = BTreeMap::new();
        let mut numbers = Vec::new();
        for (expected_number, expected_payload) in &saved {
            let FollowFrame::Event {
                position:
                    SessionPosition::SavedHistory {
                        history_id: current,
                        event,
                    },
                record,
                ..
            } = next_checked_frame(&mut resumed).await
            else {
                panic!("expected a saved event without a new baseline");
            };
            assert_eq!(current, history_id);
            assert!(event > previous && event <= page.as_of);
            assert_eq!(event.get(), *expected_number);
            assert_eq!(&record.payload, expected_payload);
            if let SessionEventPayload::Item { item } = record.payload {
                assert!(!earlier.contains_key(&item.id), "first exchange repeated");
                replayed.insert(item.id.clone(), *item);
            }
            numbers.push(event.get());
            previous = event;
        }
        assert_eq!(replayed.len(), later.len());
        for item in &later {
            assert_eq!(replayed.get(&item.id), Some(*item), "final body and place");
        }
        eprintln!(
            "V10 resume {start:?}: event numbers {numbers:?}, {} final items",
            later.len()
        );
        streams.push(resumed);
    }
    // Keep both follows open past the last expected replay record, so a trailing
    // duplicate or a second baseline fails at the transition to live delivery.
    let mut known = earlier;
    for (_, payload) in saved {
        if let SessionEventPayload::Item { item } = payload {
            known.insert(item.id.clone(), *item);
        }
    }
    prompt(
        &stack,
        &target,
        "019f0000-0000-7000-8000-00000000f035",
        "the fourth exchange",
    )
    .await;
    let mut fourth_replies = Vec::new();
    for mut stream in streams {
        let fourth = follow_through_plain_reply(&mut stream, &history_id, third, &known).await;
        fourth_replies.push(fourth);
    }
    assert!(matches!(fourth_replies.as_slice(), [by_position, by_page] if by_position == by_page));
    eprintln!("V10 live fourth reply at {fourth_replies:?}");
    assert_eq!(
        registered().await,
        session_count,
        "reads created no session"
    );
    stack.stop().await;
}
