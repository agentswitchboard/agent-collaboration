use crate::{
    PLAIN_JSON_ENCODING, SESSION_LOG_FORMAT_VERSION, SessionLogCodec, SessionLogDecodeError,
    SessionLogEventPayload, TurnEndOutcome,
};

fn turn_ended() -> SessionLogEventPayload {
    SessionLogEventPayload::TurnEnded {
        turn_id: "turn-7".parse().expect("turn id"),
        outcome: TurnEndOutcome::Ended,
    }
}

#[test]
fn an_event_saved_today_is_version_one_plain_json_and_reads_back_whole() {
    let encoded = SessionLogCodec::encode(&turn_ended()).expect("encode");

    let record = SessionLogCodec::production()
        .decode(
            i64::from(encoded.format_version),
            encoded.encoding,
            encoded.event_kind,
            "request-9".to_owned(),
            &encoded.body,
        )
        .expect("decode");

    assert_eq!(encoded.format_version, 1);
    assert_eq!(encoded.encoding, "plainJson");
    assert_eq!(
        encoded.body,
        r#"{"kind":"turnEnded","turnId":"turn-7","outcome":"ended"}"#
    );
    assert_eq!(record.payload, turn_ended());
    assert_eq!(record.request_id, "request-9");
}

#[test]
fn an_unknown_version_or_encoding_is_refused_and_nothing_is_guessed() {
    let encoded = SessionLogCodec::encode(&turn_ended()).expect("encode");
    let codec = SessionLogCodec::production();

    let newer = codec.decode(
        2,
        PLAIN_JSON_ENCODING,
        "turnEnded",
        String::new(),
        &encoded.body,
    );
    let compressed = codec.decode(
        i64::from(SESSION_LOG_FORMAT_VERSION),
        "zstdJson",
        "turnEnded",
        String::new(),
        &encoded.body,
    );

    assert!(matches!(
        newer,
        Err(SessionLogDecodeError::UnknownFormatVersion(2))
    ));
    assert!(
        matches!(compressed, Err(SessionLogDecodeError::UnknownEncoding(ref name)) if name == "zstdJson")
    );
}

#[test]
fn a_body_whose_kind_disagrees_with_its_column_is_refused() {
    let encoded = SessionLogCodec::encode(&turn_ended()).expect("encode");

    let read = SessionLogCodec::production().decode(
        1,
        PLAIN_JSON_ENCODING,
        "turnStarted",
        String::new(),
        &encoded.body,
    );

    assert!(matches!(
        read,
        Err(SessionLogDecodeError::KindMismatch { .. })
    ));
}

#[test]
fn an_unknown_field_in_a_saved_body_is_refused() {
    let read = SessionLogCodec::production().decode(
        1,
        PLAIN_JSON_ENCODING,
        "turnEnded",
        String::new(),
        r#"{"kind":"turnEnded","turnId":"turn-7","outcome":"ended","extra":1}"#,
    );

    assert!(matches!(read, Err(SessionLogDecodeError::Body(_))));
}
