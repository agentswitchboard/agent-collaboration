use super::*;
use central_storage::SqlValue;
use fleet_runtime_ports::SkippedStoredRows;
use serde_json::json;

const ID: &str = "019f0000-0000-7000-8000-000000000001";
const OTHER: &str = "019f0000-0000-7000-8000-000000000002";

#[test]
fn only_member_lists_can_omit_an_unreadable_seat() {
    let input = || ReadOutcome {
        columns: vec!["row_kind".into(), "payload".into()],
        rows: vec![
            vec![SqlValue::Text("member".into()), SqlValue::Text("{".into())],
            vec![
                SqlValue::Text("member".into()),
                SqlValue::Text(
                    json!({
                        "threadMemberId":ID,"threadId":OTHER,"actorIdentityId":ID,
                        "role":"participant","notifications":"on","state":{"kind":"joined"}
                    })
                    .to_string(),
                ),
            ],
        ],
    };
    let mut skipped = SkippedStoredRows::default();
    assert!(WorkspaceRows::decode(input()).is_err());
    assert!(WorkspaceRows::decode_display(input(), &mut skipped).is_err());
    let page = WorkspaceRows::decode_member_list(input(), &mut skipped).unwrap();
    assert_eq!(skipped.count(), 1);
    assert_eq!(page.members.len(), 1);
    assert_eq!(page.members[0].thread_member_id.as_str(), ID);
}

#[test]
fn each_board_list_keeps_healthy_items_while_mutations_refuse_damage() {
    for (kind, payload) in [
        (
            "area",
            json!({"areaId":ID,"workspaceId":OTHER,"name":"Eng","description":"Help","state":"open"}),
        ),
        (
            "project",
            json!({"projectId":ID,"areaId":OTHER,"title":"Eng","description":"Help","status":"open","lead":ID}),
        ),
        (
            "initiative",
            json!({"initiativeId":ID,"name":"Eng","description":"Help","status":"open","projectIds":[OTHER]}),
        ),
        (
            "deliverable",
            json!({"deliverableId":ID,"projectId":OTHER,"title":"Ship","status":"onHold"}),
        ),
        (
            "issue",
            json!({"issueId":ID,"deliverableId":OTHER,"title":"Fix","status":"open"}),
        ),
        (
            "thread",
            json!({"threadId":ID,"areaId":OTHER,"title":"Hello","creator":ID,"state":"open"}),
        ),
        (
            "post",
            json!({"postId":ID,"threadId":OTHER,"author":ID,"body":"News","addressees":"[]"}),
        ),
        (
            "entry",
            json!({"entryId":ID,"projectId":OTHER,"author":ID,"body":"News","tags":[],"category":"log","standing":{"state":"current"},"deliverableId":null}),
        ),
    ] {
        let input = || ReadOutcome {
            columns: vec!["row_kind".into(), "payload".into()],
            rows: ["{".to_owned(), payload.to_string()]
                .into_iter()
                .map(|body| vec![SqlValue::Text(kind.to_owned()), SqlValue::Text(body)])
                .collect(),
        };
        assert!(matches!(
            WorkspaceRows::decode(input()),
            Err(StoreFailure::Corrupt { .. })
        ));
        let mut skipped = SkippedStoredRows::default();
        let page = WorkspaceRows::decode_display(input(), &mut skipped).unwrap();
        assert_eq!(skipped.count(), 1, "{kind}");
        assert_eq!(
            page.areas.len()
                + page.projects.len()
                + page.initiatives.len()
                + page.deliverables.len()
                + page.issues.len()
                + page.threads.len()
                + page.posts.len()
                + page.entries.len(),
            1,
            "{kind}"
        );
    }
}
