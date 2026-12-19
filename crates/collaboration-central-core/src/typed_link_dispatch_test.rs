use super::*;

#[test]
fn machine_link_refuses_owner_keys_before_delegating() {
    let request: CentralCall = serde_json::from_value(serde_json::json!({
        "call":"organizationTicketSigningKeys",
        "envelope":{"target":"019f0000-0000-7000-8000-00000000f001","body":{"operation":"list"}}
    }))
    .unwrap();
    let Some(TypedCentralCallDispatch::Reply(reply)) = person_only_refusal(Some(&request)) else {
        panic!("machine request would reach the dispatcher")
    };
    assert!(matches!(
        *reply.result,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted
        }
    ));
}
