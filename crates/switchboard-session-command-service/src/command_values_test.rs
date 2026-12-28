use super::*;
#[test]
fn file_lines_preserve_cut_metadata_and_never_add_a_blank_first_line() {
    let id = "019abcde-f001-7a23-8b45-6789abcdef31";
    let image = AdmittedPart::Attachment {
        attachment_id: id.parse().unwrap(),
        media_type: "image/png".into(),
        name: "a.png".into(),
        bytes: 200,
    };
    let (alone, _) = message_text(std::slice::from_ref(&image), "");
    assert_eq!(alone.text(), "[image: a.png, 1 KB]");
    let body_ref = switchboard_session_payloads::LargeBodyRef {
        blob_id: id.parse().unwrap(),
        media_type: "text/plain".into(),
        name: "paste".into(),
        full_bytes: 257_u64.into(),
        sha256_hex: "a".repeat(64).parse().unwrap(),
        part_order: 0,
    };
    let (cut, kept) = message_text(
        &[
            AdmittedPart::ByReference {
                preview: "x".repeat(256),
                body_ref: body_ref.clone(),
            },
            image,
        ],
        &"x".repeat(257),
    );
    assert_eq!(kept, Some(body_ref));
    assert!(cut.is_cut());
    assert_eq!(
        cut.full_bytes().unwrap().get(),
        257 + 1 + u64::try_from(alone.text().len()).unwrap()
    );
    assert!(cut.text().ends_with(alone.text()));
}
