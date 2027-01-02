use super::*;
use serde_json::{Value, json};

const REQUEST: &str = "019abcde-f001-7a23-8b45-6789abcdef21";
const LEASE: &str = "019abcde-f001-7a23-8b45-6789abcdef22";

fn address(session: &str) -> Value {
    json!({"machineId":"019abcde-f001-7a23-8b45-6789abcdef20","sessionId":session,"attachmentGeneration":1})
}

fn roundtrip<T: serde::de::DeserializeOwned + serde::Serialize>(value: Value) {
    let parsed = serde_json::from_value::<T>(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), value);
}

#[test]
fn v2_side_messages_keep_the_private_binding_and_reject_ambiguous_fields() {
    let parent = address("parent");
    let child = address("child");
    let request = json!({"address":parent,"requestId":REQUEST,"readVersion":2});
    roundtrip::<SideForkRequest>(request.clone());
    roundtrip::<SideStatusRequest>(request);
    let mut opened = json!({"outcome":"opened","parent":parent,"child":child,"leaseId":LEASE,"expiresInSeconds":600});
    roundtrip::<SideForkReply>(opened.clone());
    opened["workspaceId"] = json!("019abcde-f001-7a23-8b45-6789abcdef23");
    roundtrip::<SideForkReply>(opened.clone());
    opened["outcome"] = json!("forkOpened");
    opened["state"] = json!("active");
    roundtrip::<SideStatusReply>(opened.clone());
    opened["state"] = json!("unrecognized");
    assert!(serde_json::from_value::<SideStatusReply>(opened).is_err());
    let mut mutation = json!({"readVersion":2,"child":child,"leaseId":LEASE,"requestId":REQUEST});
    roundtrip::<SideDisposeRequest>(mutation.clone());
    roundtrip::<SideKeepRequest>(mutation.clone());
    mutation["ownerPersonId"] = json!(REQUEST);
    assert!(serde_json::from_value::<SideKeepRequest>(mutation.clone()).is_err());
    mutation.as_object_mut().unwrap().remove("ownerPersonId");
    mutation["leaseId"] = json!("019abcde-f001-4a23-8b45-6789abcdef22");
    assert!(serde_json::from_value::<SideDisposeRequest>(mutation).is_err());
    roundtrip::<SideDisposeReply>(json!({"outcome":"disposed"}));
    roundtrip::<SideKeepReply>(json!({"outcome":"kept","session":child}));
    roundtrip::<SideStatusReply>(json!({"outcome":"unknown"}));
    roundtrip::<SideForkReply>(json!({"outcome":"failed","reason":"endedUnknown"}));
    roundtrip::<SideForkReply>(json!({"outcome":"refused","reason":"parentIsEphemeral"}));
}
