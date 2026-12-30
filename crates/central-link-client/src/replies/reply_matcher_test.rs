use super::*;
use workspace_model::{ResourceName, WorkStatus, WorkspaceReply};

const TARGET: &str = "01890f2e-7b4c-7cc0-98c4-000000000021";
const OTHER: &str = "01890f2e-7b4c-7cc0-98c4-000000000022";

fn expected(operation: WorkspaceOperation) -> ReplyExpectation {
    ReplyExpectation::from_request(&RequestPayload::Workspace(WorkspaceRequest {
        request_id: Some("01890f2e-7b4c-7cc0-98c4-000000000020".parse().unwrap()),
        workspace_id: Some("01890f2e-7b4c-7cc0-98c4-000000000010".parse().unwrap()),
        operation,
    }))
}

fn done(answer: WorkspaceAnswer) -> ReplyPayload {
    ReplyPayload::Workspace(WorkspaceReply {
        result: WorkspaceResult::Done(answer),
        actors: Vec::new(),
    })
}

#[test]
fn board_writes_match_only_the_requested_item_and_permitted_result_shapes() {
    use WorkspaceOperation as Op;
    let deliverable = ItemRef::Deliverable(TARGET.parse().unwrap());
    let thread = ItemRef::Thread(TARGET.parse().unwrap());
    let initiative = ItemRef::Initiative(TARGET.parse().unwrap());
    let cases = [
        (
            Op::UpdateDeliverable {
                deliverable_id: TARGET.parse().unwrap(),
                title: ResourceName::try_from("Tests".to_owned()).unwrap(),
            },
            deliverable.clone(),
            ItemRef::Deliverable(OTHER.parse().unwrap()),
            false,
        ),
        (
            Op::SetDeliverableStatus {
                deliverable_id: TARGET.parse().unwrap(),
                status: WorkStatus::OnHold,
            },
            deliverable,
            ItemRef::Deliverable(OTHER.parse().unwrap()),
            true,
        ),
        (
            Op::ReopenThread {
                thread_id: TARGET.parse().unwrap(),
            },
            thread,
            ItemRef::Thread(OTHER.parse().unwrap()),
            true,
        ),
        (
            Op::SetInitiativeProjects {
                initiative_id: TARGET.parse().unwrap(),
                project_ids: vec![],
            },
            initiative,
            ItemRef::Initiative(OTHER.parse().unwrap()),
            true,
        ),
    ];
    let updated = |item| {
        done(WorkspaceAnswer::Updated {
            item,
            position: 9_u64.try_into().unwrap(),
        })
    };
    let unchanged = |item| done(WorkspaceAnswer::Unchanged { item });
    for (operation, target, wrong, idempotent) in cases {
        let reply = expected(operation);
        assert!(reply.accepts(&updated(target.clone())));
        assert_eq!(reply.accepts(&unchanged(target)), idempotent);
        assert!(!reply.accepts(&updated(wrong.clone())));
        assert!(!reply.accepts(&unchanged(wrong)));
    }
}
