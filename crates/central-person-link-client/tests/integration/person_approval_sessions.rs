//! A person lists one session's approvals through the client and the running Central.
use super::*;

/// Calls the relay forwarded since `before`, as the session each list call asked for; any
/// other call is an error naming it.
fn listed_sessions(fixture: &ApprovalFixture, before: usize) -> Vec<Option<CentralSessionId>> {
    let evidence = fixture.signin.relay.evidence.lock().unwrap();
    evidence
        .approval_calls
        .iter()
        .skip(before)
        .map(|call| match &call.request {
            CentralCall::ListPersonApprovals(call) => Ok(call.body.session_id.clone()),
            other => Err(format!("expected only list calls, got {other:?}")),
        })
        .collect::<Result<_, _>>()
        .unwrap()
}

fn forwarded(fixture: &ApprovalFixture) -> usize {
    fixture
        .signin
        .relay
        .evidence
        .lock()
        .unwrap()
        .approval_calls
        .len()
}

/// The request ids and raising sessions of a full listing.
async fn listed(
    client: &mut central_person_link_client::PersonLinkClient,
    filter: ApprovalListFilter,
    session: Option<&CentralSessionId>,
) -> (Vec<ApprovalRequestId>, Vec<CentralSessionId>) {
    let ApprovalListReply::Page { items, next } = client
        .list_session_approvals(filter, session.cloned())
        .await
        .unwrap();
    assert_eq!(next, None);
    items
        .into_iter()
        .map(|item| (item.request_id().clone(), item.session_id().clone()))
        .unzip()
}

#[tokio::test]
async fn lists_one_sessions_approvals_across_pages_and_every_session_without_a_filter() {
    // Arrange: two provider sessions interleave their asks, so the first session's 101
    // requests span three pages only when the session filter applies before the page limit.
    let fixture = ApprovalFixture::start().await;
    let (target, mut holder) = fixture.holder().await;
    let (first, _) = create_bound(&mut holder, &target.organization_id, 1, None)
        .await
        .unwrap();
    let (second, _) = create_bound(&mut holder, &target.organization_id, 2, None)
        .await
        .unwrap();
    let (mut first_ids, mut second_ids) = (Vec::new(), Vec::new());
    for ordinal in (1..=202).rev() {
        let (session, ids) = if ordinal % 2 == 1 {
            (&first, &mut first_ids)
        } else if ordinal <= 40 {
            (&second, &mut second_ids)
        } else {
            continue;
        };
        let request = seed(&mut holder, &target, ask(&target, session, ordinal)).await;
        ids.push(request.request_id().clone());
    }
    let unknown: CentralSessionId = "019f0000-0000-7000-8000-0000000fffff".parse().unwrap();
    let mut client = fixture.signin.client();

    // Act and Assert: the first session alone, newest first, in three pages.
    let before = forwarded(&fixture);
    let (ids, sessions) = listed(&mut client, ApprovalListFilter::Waiting, Some(&first)).await;
    assert_eq!(ids, first_ids, "the first session's listing");
    assert!(sessions.iter().all(|session| session == &first));
    assert_eq!(
        listed_sessions(&fixture, before),
        vec![Some(first.clone()); 3],
        "all pages ask for the first session"
    );

    // The second session alone, under the All filter.
    let (ids, sessions) = listed(&mut client, ApprovalListFilter::All, Some(&second)).await;
    assert_eq!(ids, second_ids, "the second session's listing");
    assert!(sessions.iter().all(|session| session == &second));

    // No filter lists both sessions, each item naming the session that raised it.
    let before = forwarded(&fixture);
    let (ids, sessions) = listed(&mut client, ApprovalListFilter::Waiting, None).await;
    assert_eq!(ids.len(), first_ids.len() + second_ids.len());
    for (id, session) in ids.iter().zip(&sessions) {
        let expected = if first_ids.contains(id) {
            &first
        } else {
            &second
        };
        assert_eq!(session, expected, "{id:?} names the session that raised it");
    }
    assert!(
        listed_sessions(&fixture, before)
            .iter()
            .all(Option::is_none)
    );

    // A session that raised nothing lists an empty page, not an error.
    let (ids, _) = listed(&mut client, ApprovalListFilter::All, Some(&unknown)).await;
    assert!(ids.is_empty());

    drop(client);
    drop(holder);
    fixture.close().await;
}
