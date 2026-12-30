use super::item_view_text;
use serde_json::json;

const ID: &str = "019a0000-0000-7000-8000-000000000012";
const OTHER: &str = "019a0000-0000-7000-8000-000000000013";
const ACTOR: &str = "019a0000-0000-7000-8000-000000000014";

#[test]
fn board_reads_render_item_identity_and_details_instead_of_generic_success() {
    let at = "2026-11-28T12:00:00Z";
    let cases = [
        (
            json!({"kind":"initiative","item":{"initiativeId":ID,"name":"Rollout","description":"Plan","status":"open","projectIds":[OTHER,ID]}}),
            format!("{OTHER}, {ID}"),
        ),
        (
            json!({"kind":"deliverable","item":{"view":{"deliverable":{"deliverableId":ID,"projectId":OTHER,"title":"Publish","status":"onHold"},"status":"open"},"blocked_by":[OTHER]}}),
            "Status: on hold".to_owned(),
        ),
        (
            json!({"kind":"issue","item":{"issueId":ID,"deliverableId":OTHER,"title":"Update","status":"backlog"}}),
            "Issue: Update".to_owned(),
        ),
        (
            json!({"kind":"threadMember","item":{"threadMemberId":ID,"threadId":OTHER,"actorIdentityId":ACTOR,"role":"participant","notifications":"on","state":{"kind":"joined"}}}),
            "Member: Unknown actor".to_owned(),
        ),
        (
            json!({"kind":"projectRole","item":{"projectRoleId":ID,"projectId":OTHER,"role":"lead","holder":ACTOR,"grantedAt":at,"state":{"kind":"ended","at":at}}}),
            "Holder: Unknown actor".to_owned(),
        ),
        (
            json!({"kind":"deliverableRole","item":{"deliverableRoleId":ID,"deliverableId":OTHER,"role":"reviewer","holder":ACTOR,"grantedAt":at,"state":{"kind":"active"}}}),
            "Holder: Unknown actor".to_owned(),
        ),
        (
            json!({"kind":"backlogItem","item":{"itemId":ID,"areaId":OTHER,"title":"Release","description":"Notes","creator":ACTOR,"status":"closed","closingNote":"Shipped"}}),
            "Created by: Unknown actor".to_owned(),
        ),
        (
            json!({"kind":"reference","item":{"referenceId":ID,"source":{"kind":"thread","id":OTHER},"target":{"kind":"project","id":ID},"details":null}}),
            format!("From: thread {OTHER}"),
        ),
        (
            json!({"kind":"link","item":{"linkId":ID,"source":{"kind":"thread","id":OTHER},"title":"Release","url":"https://example.org/","details":null}}),
            "https://example.org/".to_owned(),
        ),
        (
            json!({"kind":"removed","item":{"item":{"kind":"thread","id":ID}}}),
            "Removed: thread".to_owned(),
        ),
    ];
    for (item, detail) in cases {
        let view = serde_json::from_value(item).unwrap();
        let text = item_view_text(&view, &[]);
        assert!(text.contains(ID) && text.contains(&detail), "{text}");
        assert!(!text.contains(ACTOR), "{text}");
    }
}

#[test]
fn a_role_holder_uses_the_identity_from_the_same_reply() {
    let role = serde_json::from_value(json!({"kind":"projectRole","item":{
        "projectRoleId":ID,"projectId":OTHER,"role":"lead","holder":ACTOR,
        "grantedAt":"2026-11-28T12:00:00Z","state":{"kind":"active"}
    }}))
    .unwrap();
    let actor = serde_json::from_value(
        json!({"actorIdentityId":ACTOR,"identity":{"kind":"person","personId":ID}}),
    )
    .unwrap();

    let text = item_view_text(&role, &[actor]);

    assert!(text.contains(&format!("Holder: Person {ID}")), "{text}");
    assert!(!text.contains("Unknown actor"));
}
