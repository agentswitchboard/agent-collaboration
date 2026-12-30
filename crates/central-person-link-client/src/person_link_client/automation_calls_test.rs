use super::*;
use central_link_protocol::LinkCallRefusal;

#[test]
fn automation_keeps_the_original_operation_id_when_a_written_call_loses_its_reply() {
    let operation_id =
        OperationId::try_from("019f0000-0000-7000-8000-00000000c990".to_owned()).unwrap();
    let refused = PersonLinkError::CallRefused(LinkCallRefusal::NotPermitted);
    let outcome = |reply| automation_outcome::<()>(operation_id.clone(), reply, |_| None);
    assert_eq!(
        outcome(Err(CallFailure::BeforeWrite(PersonLinkError::Socket))),
        Err(PersonLinkError::Socket)
    );
    assert_eq!(
        outcome(Err(CallFailure::AfterFirstWrite(refused.clone()))),
        Err(refused.clone())
    );
    for error in [
        CallFailure::AfterFirstWrite(PersonLinkError::Socket),
        CallFailure::AfterFirstWrite(PersonLinkError::Protocol),
        CallFailure::AfterReplay(refused),
    ] {
        assert_eq!(
            outcome(Err(error)),
            Err(PersonLinkError::AutomationAnswerLost {
                operation_id: operation_id.clone()
            })
        );
    }
}
