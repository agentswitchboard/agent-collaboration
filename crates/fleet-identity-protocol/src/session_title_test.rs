use super::{
    SESSION_TITLE_MAX_BYTES, SessionTitle, SessionTitleError, TitleSequence, UpdateSessionTitle,
    UpdateSessionTitleReply,
};
use serde_json::json;

/// The cap is in UTF-8 bytes, not characters: a title of four-byte characters
/// that fills the cap exactly is kept whole, one byte more is refused as too
/// long and never shortened.
#[test]
fn title_cap_counts_utf8_bytes_and_refuses_without_truncating() {
    let full = "\u{1F600}".repeat(SESSION_TITLE_MAX_BYTES / 4);
    assert_eq!(full.len(), SESSION_TITLE_MAX_BYTES);
    let title = SessionTitle::try_from(full.clone()).expect("a full title is kept");
    assert_eq!(title.as_str(), full);

    let over = format!("{full}a");
    assert_eq!(
        SessionTitle::try_from(over.clone()),
        Err(SessionTitleError::TooLong)
    );
    assert!(serde_json::from_value::<SessionTitle>(json!(over)).is_err());
    assert_eq!(
        SessionTitle::try_from(String::new()),
        Err(SessionTitleError::Empty)
    );
    assert_eq!(
        SessionTitle::try_from("a\0b".to_owned()),
        Err(SessionTitleError::ContainsNul)
    );
}

#[test]
fn title_sequence_is_an_exact_json_integer_from_zero() {
    assert_eq!(
        serde_json::from_value::<TitleSequence>(json!(0)).unwrap(),
        TitleSequence::ZERO
    );
    let max = TitleSequence::try_from(TitleSequence::MAX).unwrap();
    assert_eq!(max.next(), None);
    assert_eq!(TitleSequence::ZERO.next().map(TitleSequence::get), Some(1));
    for rejected in [
        json!(-1),
        json!(TitleSequence::MAX + 1),
        json!(1.5),
        json!("1"),
    ] {
        assert!(
            serde_json::from_value::<TitleSequence>(rejected.clone()).is_err(),
            "{rejected}"
        );
    }
}

#[test]
fn session_metadata_accepts_the_utf8_limits_and_rejects_controls_and_oversize() {
    let mut request = json!({
        "sessionId": "019f0000-0000-7000-8000-000000000022",
        "attachmentGeneration": 2,
        "titleSeq": 3,
        "title": "Ship",
        "workingFolder": "界".repeat(1365) + "/",
        "summary": "é".repeat(512),
    });
    let decoded = serde_json::from_value::<UpdateSessionTitle>(request.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), request);
    for field in ["workingFolder", "summary"] {
        let valid = request[field].clone();
        for invalid in [
            format!("{}x", valid.as_str().unwrap()),
            "a\0b".into(),
            "\n".into(),
            "\u{85}".into(),
            String::new(),
        ] {
            request[field] = json!(invalid);
            assert!(serde_json::from_value::<UpdateSessionTitle>(request.clone()).is_err());
        }
        request[field] = valid;
    }
}

#[test]
fn update_and_reply_round_trip_strictly() {
    let request = json!({
        "sessionId": "019f0000-0000-7000-8000-000000000022",
        "attachmentGeneration": 2,
        "titleSeq": 3,
        "title": "Ship the person session list",
    });
    let decoded: UpdateSessionTitle = serde_json::from_value(request.clone()).unwrap();
    assert_eq!(decoded.title_seq.get(), 3);
    assert_eq!(serde_json::to_value(&decoded).unwrap(), request);
    let mut extra = request.clone();
    extra["machineId"] = json!("019f0000-0000-7000-8000-0000000000aa");
    assert!(serde_json::from_value::<UpdateSessionTitle>(extra).is_err());
    let mut generation_zero = request;
    generation_zero["attachmentGeneration"] = json!(0);
    assert!(serde_json::from_value::<UpdateSessionTitle>(generation_zero).is_err());

    for reply in [
        json!({"result": "applied", "titleSeq": 3}),
        json!({"result": "staleTitleSeq", "currentTitleSeq": 7}),
        json!({"result": "attachmentSuperseded"}),
        json!({"result": "sessionEnded"}),
        json!({"result": "noSuchSession"}),
    ] {
        let decoded: UpdateSessionTitleReply = serde_json::from_value(reply.clone()).unwrap();
        assert_eq!(serde_json::to_value(&decoded).unwrap(), reply);
    }
    assert!(
        serde_json::from_value::<UpdateSessionTitleReply>(
            json!({"result": "applied", "titleSeq": 3, "title": "x"})
        )
        .is_err()
    );
}
