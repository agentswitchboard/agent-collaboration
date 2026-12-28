use super::*;

#[test]
fn a_verified_session_can_control_only_its_own_children() {
    let parent: CentralSessionId = "019ac1b0-0000-7000-8000-000000000002".parse().unwrap();
    let peer: CentralSessionId = "019ac1b0-0000-7000-8000-000000000003".parse().unwrap();
    let owner: PersonId = "019ac1b0-0000-7000-8000-000000000005".parse().unwrap();
    let callers = [
        SessionCloseAuthority::Person {
            person_id: owner.clone(),
        },
        SessionCloseAuthority::RouterOperator,
        SessionCloseAuthority::Session {
            actor_id: parent.clone(),
        },
        SessionCloseAuthority::Session { actor_id: peer },
    ];
    for (creator, expected) in [
        (RecordedSessionCreator::Operator, [true, true, false, false]),
        (
            RecordedSessionCreator::Person(owner),
            [true, true, false, false],
        ),
        (
            RecordedSessionCreator::Session(parent),
            [true, true, true, false],
        ),
    ] {
        assert_eq!(
            callers.each_ref().map(|caller| caller.permits(&creator)),
            expected
        );
    }
}
