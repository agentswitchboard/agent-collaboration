use super::*;

#[test]
fn all_reasons_keep_the_v2_wire_spelling() {
    for (reason, expected) in [
        (ForkFailure::ProviderFailed, "providerFailed"),
        (ForkFailure::EndedUnknown, "endedUnknown"),
    ] {
        assert_eq!(
            serde_json::to_value(fork_failure_to_wire(reason)).unwrap(),
            expected
        );
    }
    for (reason, expected) in [
        (ForkRejection::NotOfferedByAgent, "notOfferedByAgent"),
        (ForkRejection::ParentNotOpen, "parentNotOpen"),
        (ForkRejection::ParentIsEphemeral, "parentIsEphemeral"),
        (ForkRejection::ChatNotLoaded, "chatNotLoaded"),
        (ForkRejection::Busy, "busy"),
        (ForkRejection::NotPermitted, "notPermitted"),
    ] {
        assert_eq!(
            serde_json::to_value(fork_rejection_to_wire(reason)).unwrap(),
            expected
        );
        assert_eq!(status_fork_refusal_reason(reason), expected);
    }
    for (reason, expected) in [
        (KeepRejection::NotFound, "notFound"),
        (KeepRejection::WrongLease, "wrongLease"),
        (KeepRejection::AlreadyDisposed, "alreadyDisposed"),
        (KeepRejection::NotEphemeral, "notEphemeral"),
        (KeepRejection::RegistrationFailed, "registrationFailed"),
    ] {
        assert_eq!(
            serde_json::to_value(keep_rejection_to_wire(reason)).unwrap(),
            expected
        );
        assert_eq!(status_keep_refusal_reason(reason), expected);
    }
    for (reason, expected) in [
        (DisposeRejection::KeepInProgress, "keepInProgress"),
        (DisposeRejection::NotFound, "notFound"),
        (DisposeRejection::WrongLease, "wrongLease"),
        (DisposeRejection::Kept, "kept"),
        (DisposeRejection::NotEphemeral, "notEphemeral"),
    ] {
        assert_eq!(
            serde_json::to_value(dispose_rejection_to_wire(reason)).unwrap(),
            expected
        );
        assert_eq!(status_dispose_refusal_reason(reason), expected);
    }
}
