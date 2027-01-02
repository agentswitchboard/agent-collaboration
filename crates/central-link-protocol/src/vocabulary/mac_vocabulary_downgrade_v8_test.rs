use crate::{
    DataFrame, EgressReader, LinkFrame, MacVocabulary, ReplyPayload, RequestStatusAnswer,
    encode_central_egress,
};
use workspace_model::{
    Deliverable, DeliverableStatus, DeliverableView, Initiative, ItemView, WorkStatus,
    WorkspaceAnswer, WorkspaceReply, WorkspaceResult,
};

#[test]
fn older_readers_keep_board_items_without_new_fields() {
    let id = "019a0000-0000-7000-8000-000000000006";
    let payload = ReplyPayload::Workspace(WorkspaceReply {
        actors: vec![],
        result: WorkspaceResult::Done(WorkspaceAnswer::Page {
            next_cursor: None,
            items: vec![
                ItemView::Initiative(Initiative {
                    initiative_id: id.parse().unwrap(),
                    name: "Roadmap".to_owned().try_into().unwrap(),
                    description: "Work".to_owned().try_into().unwrap(),
                    status: WorkStatus::Open,
                    project_ids: vec![id.parse().unwrap()],
                }),
                ItemView::Deliverable {
                    view: DeliverableView {
                        deliverable: Deliverable {
                            deliverable_id: id.parse().unwrap(),
                            project_id: id.parse().unwrap(),
                            title: "Delivery".to_owned().try_into().unwrap(),
                            status: WorkStatus::OnHold,
                        },
                        status: DeliverableStatus::Open,
                    },
                    blocked_by: vec![],
                },
            ],
        }),
    });
    for frame in [
        DataFrame::Reply {
            correlation_id: id.parse().unwrap(),
            result: Box::new(payload.clone()),
        },
        DataFrame::RequestStatusReply {
            correlation_id: id.parse().unwrap(),
            result: Box::new(RequestStatusAnswer::Answered(payload)),
        },
    ] {
        let frame = LinkFrame::Data(frame);
        for number in 0..=8 {
            let (text, oversize) =
                encode_central_egress(&frame, EgressReader::Mac(MacVocabulary::new(number)))
                    .unwrap()
                    .into_parts();
            assert!(oversize.is_none());
            assert!(text.contains("Roadmap") && text.contains("Delivery"));
            assert_eq!(text.contains("projectIds"), number >= 8);
            assert_eq!(text.contains("onHold"), number >= 8);
            let document: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert!(
                crate::mac_vocabulary::schema_tests::load_validator(number).is_valid(&document),
                "{number}: {text}"
            );
        }
    }
}
