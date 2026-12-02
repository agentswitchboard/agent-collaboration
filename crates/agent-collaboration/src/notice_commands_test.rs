use clap::Parser;

use super::{NoticeArguments, NoticeCadence, NoticeCommand, parse_cadence};

#[test]
fn the_three_cadence_names_parse_and_nothing_else_does() {
    for (name, cadence) in [
        ("m15", NoticeCadence::M15),
        ("m25", NoticeCadence::M25),
        ("m55", NoticeCadence::M55),
    ] {
        assert_eq!(parse_cadence(name), Ok(cadence));
    }
    for refused in ["", "M15", "m30", "15", "m15 ", "every-15"] {
        let error = parse_cadence(refused).unwrap_err();
        assert!(error.contains("m15, m25 or m55"), "{refused:?}: {error}");
    }
}

#[test]
fn cadence_set_requires_a_cadence_and_keeps_the_request_id() {
    let parsed = NoticeArguments::try_parse_from([
        "notice",
        "cadence-set",
        "--cadence",
        "m55",
        "--request-id",
        "019a0000-0000-7000-8000-000000000191",
    ])
    .unwrap();
    let NoticeCommand::CadenceSet(set) = parsed.operation;
    assert_eq!(set.cadence, NoticeCadence::M55);
    assert_eq!(
        set.request_id.map(|id| id.to_string()).as_deref(),
        Some("019a0000-0000-7000-8000-000000000191")
    );
    assert!(NoticeArguments::try_parse_from(["notice", "cadence-set"]).is_err());
    assert!(
        NoticeArguments::try_parse_from(["notice", "cadence-set", "--cadence", "m30"]).is_err()
    );
}
