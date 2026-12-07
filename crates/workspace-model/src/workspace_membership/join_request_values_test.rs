use super::{
    JOIN_NOTE_MAX_CHARACTERS, JoinNote, JoinRequestOutcomeError, JoinRequestResolution,
    JoinRequestState,
};

#[test]
fn a_join_note_counts_characters_not_bytes_and_refuses_controls() {
    let widest = "é".repeat(JOIN_NOTE_MAX_CHARACTERS);
    assert!(widest.len() > JOIN_NOTE_MAX_CHARACTERS);
    assert!(JoinNote::try_from(widest.clone()).is_ok());
    assert!(JoinNote::try_from(format!("{widest}é")).is_err());
    assert!(JoinNote::try_from(String::new()).is_err());
    assert!(JoinNote::try_from("line one\n\tline two".to_owned()).is_ok());
    for control in ['\u{0}', '\r', '\u{1b}', '\u{7f}', '\u{85}'] {
        assert!(
            JoinNote::try_from(format!("a{control}b")).is_err(),
            "{control:?}"
        );
    }
    assert!(serde_json::from_value::<JoinNote>(serde_json::json!("")).is_err());
    assert_eq!(
        serde_json::to_value(JoinNote::try_from("please".to_owned()).unwrap()).unwrap(),
        serde_json::json!("please")
    );
}

/// The designed outcome table: pending carries nothing; manager decisions carry
/// their reason, decider and time; the other terminal states carry their reason
/// and time without a decider.
#[test]
fn each_state_accepts_exactly_its_designed_reasons() {
    use JoinRequestResolution as Reason;
    use JoinRequestState as State;
    let accepted: Vec<(State, Option<Reason>)> = State::ALL
        .iter()
        .flat_map(|state| {
            std::iter::once(None)
                .chain(Reason::ALL.iter().copied().map(Some))
                .filter(move |reason| state.check_resolution(*reason).is_ok())
                .map(move |reason| (*state, reason))
        })
        .collect();
    assert_eq!(
        accepted,
        [
            (State::Pending, None),
            (State::Approved, Some(Reason::ManagerApproved)),
            (State::Declined, Some(Reason::ManagerDeclined)),
            (State::Declined, Some(Reason::RequesterStandingChanged)),
            (State::Withdrawn, Some(Reason::RequesterWithdrew)),
            (State::Expired, Some(Reason::Expired)),
            (State::Superseded, Some(Reason::DirectEnrollment)),
            (State::Superseded, Some(Reason::WorkspaceArchived)),
        ]
    );
    assert_eq!(
        State::Pending.check_resolution(Some(Reason::Expired)),
        Err(JoinRequestOutcomeError::ResolutionMismatch {
            state: State::Pending,
            resolution: Some(Reason::Expired)
        })
    );
}

#[test]
fn decision_metadata_follows_who_ended_the_request() {
    use JoinRequestState as State;
    let accepted: Vec<(State, bool, bool)> = State::ALL
        .iter()
        .flat_map(|state| {
            [(false, false), (false, true), (true, false), (true, true)]
                .into_iter()
                .filter(move |(decider, at)| state.check_decision(*decider, *at).is_ok())
                .map(move |(decider, at)| (*state, decider, at))
        })
        .collect();
    assert_eq!(
        accepted,
        [
            (State::Pending, false, false),
            (State::Approved, true, true),
            (State::Declined, true, true),
            (State::Withdrawn, false, true),
            (State::Expired, false, true),
            (State::Superseded, false, true),
        ]
    );
}
