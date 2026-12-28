use super::{ConversationPromptToolRequest, ToolTarget};
use serde_json::json;

#[test]
fn a_plain_address_routes_without_a_service_and_disagreement_never_falls_back() {
    let machine = "019f0000-0000-7000-8000-000000000001";
    let actor = json!({"endpoint":{"serviceId":"019f0000-0000-7000-8000-000000000002","endpointId":"codex-local"},"sessionId":"caller"});
    let mut args = json!({"requestedBy":actor,"message":{"kind":"humanUser","text":"go"},"targetSessionId":"remote","targetMachineId":machine});
    let resolve = |args| {
        serde_json::from_value::<ConversationPromptToolRequest>(args)
            .unwrap()
            .address
            .resolve()
    };
    assert!(
        matches!(resolve(args.clone()),Ok(ToolTarget::Remote(target)) if target.machine_id.as_str()==machine&&target.session_id.as_str()=="remote")
    );
    args["target"] = actor;
    assert!(resolve(args.clone()).is_err());
    args["target"]["sessionId"] = json!("remote");
    assert!(matches!(resolve(args.clone()), Ok(ToolTarget::Remote(_))));
    args.as_object_mut().unwrap().remove("targetMachineId");
    assert!(resolve(args.clone()).is_err());
    args.as_object_mut().unwrap().remove("targetSessionId");
    assert!(matches!(resolve(args), Ok(ToolTarget::Local(_))));
}
