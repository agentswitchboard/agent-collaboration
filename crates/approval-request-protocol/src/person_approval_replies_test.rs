use super::{ApprovalListReply, ApprovalPageBudgetError, ApprovalRequestId, RequestView};
use hegel::generators as gs;
use serde_json::json;

fn request_id(serial: usize) -> ApprovalRequestId {
    format!("019a3dce-2000-7000-8000-{serial:012x}")
        .parse()
        .unwrap()
}

fn view(id: &ApprovalRequestId, description: &str) -> RequestView {
    serde_json::from_value(json!({
        "kind":"providerApproval", "requestId":id, "sessionId":request_id(100),
        "offer":{"description":description,"options":[{"effect":"allow","id":1,"label":"Allow",
            "lasts":{"kind":"thisRequest"}}],"subject":null,"title":"Run"},
        "state":{"kind":"waiting","status":"pending"},
        "window":{"deadline":"2026-11-23T13:00:00Z","raisedAt":"2026-11-23T12:00:00Z"}
    }))
    .unwrap()
}

fn bytes(value: &impl serde::Serialize) -> usize {
    serde_json::to_string(value).unwrap().len()
}

fn overhead() -> usize {
    bytes(&ApprovalListReply::Page {
        items: vec![],
        next: None,
    }) + bytes(&request_id(1))
}

#[test]
fn one_view_must_fit_with_the_empty_page_and_a_reserved_cursor() {
    let id = request_id(1);
    let exact = view(&id, "edge");
    let larger = view(&id, "edge!");
    let budget = overhead() + bytes(&exact);
    let max_single_item_bytes = budget - overhead();
    assert_eq!(bytes(&larger), max_single_item_bytes + 1);
    for more in [false, true] {
        let fill =
            |item| ApprovalListReply::fill_within(vec![(id.clone(), Some(item))], more, budget);
        assert_eq!(
            fill(exact.clone()),
            Ok(ApprovalListReply::Page {
                items: vec![exact.clone()],
                next: more.then(|| id.clone()),
            })
        );
        assert_eq!(
            fill(larger.clone()),
            Err(ApprovalPageBudgetError::RequestTooLarge {
                request_id: id.clone(),
                bytes: max_single_item_bytes + 1,
            })
        );
    }
}

#[test]
fn fill_within_walks_filtered_rows_once_in_order_under_the_byte_budget() {
    let mut cuts = 0;
    let mut holes = 0;
    let mut continuations = 0;
    let mut too_large = 0;
    hegel::Hegel::new(|case: hegel::TestCase| {
        let count = case.draw(gs::integers::<usize>().max_value(16));
        let entries: Vec<_> = (1..=count)
            .rev()
            .map(|serial| {
                let id = request_id(serial);
                let item = case.draw(gs::booleans()).then(|| {
                    let size = case.draw(gs::integers::<usize>().max_value(2000));
                    let character = case.draw(gs::sampled_from(vec!["x", "🦁", "\u{1}", "\""]));
                    view(&id, &character.repeat(size))
                });
                (id, item)
            })
            .collect();
        let expected: Vec<_> = entries
            .iter()
            .filter_map(|(_, item)| item.clone())
            .collect();
        let largest = expected.iter().map(bytes).max().unwrap_or(0);
        let extra = case.draw(gs::integers::<usize>().max_value(3000));
        let budget = overhead()
            + if case.draw(gs::booleans()) {
                largest + extra
            } else {
                extra
            };
        let mut seen = Vec::new();
        let mut rows = entries.as_slice();
        loop {
            let page_size = case.draw(gs::integers::<usize>().min_value(1).max_value(16));
            let (batch, tail) = rows.split_at(page_size.min(rows.len()));
            let result = ApprovalListReply::fill_within(batch.to_vec(), !tail.is_empty(), budget);
            // Re-encode whole candidate pages independently of the production byte counter.
            let mut accepted = Vec::new();
            let mut visited = 0;
            for (_, candidate) in batch {
                if let Some(candidate) = candidate {
                    let mut items = accepted.clone();
                    items.push(candidate.clone());
                    if bytes(&ApprovalListReply::Page { items, next: None })
                        + bytes(candidate.request_id())
                        > budget
                    {
                        if accepted.is_empty() {
                            assert_eq!(
                                result,
                                Err(ApprovalPageBudgetError::RequestTooLarge {
                                    request_id: candidate.request_id().clone(),
                                    bytes: bytes(candidate)
                                })
                            );
                            too_large += 1;
                            return;
                        }
                        break;
                    }
                    accepted.push(candidate.clone());
                }
                visited += 1;
            }
            let page = result.unwrap();
            assert!(bytes(&page) <= budget);
            let ApprovalListReply::Page { items, next } = page;
            assert_eq!(items, accepted);
            assert_eq!(next.is_none(), visited == rows.len());
            seen.extend(items);
            let Some(cursor) = next else { break };
            let consumed = rows.iter().position(|(id, _)| id == &cursor).unwrap() + 1;
            assert_eq!(consumed, visited);
            cuts += usize::from(consumed < batch.len());
            holes += usize::from(accepted.len() < consumed);
            continuations += usize::from(!tail.is_empty());
            rows = rows.split_at(consumed).1;
        }
        assert_eq!(seen, expected);
    })
    .settings(hegel::Settings::new().test_cases(2000).seed(Some(167)))
    .run();
    eprintln!("fill cuts={cuts} holes={holes} continuations={continuations} oversized={too_large}");
    assert!(cuts > 0 && holes > 0 && continuations > 0 && too_large > 0);
}
