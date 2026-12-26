use super::*;

#[test]
fn a_full_text_preview_cannot_hide_an_attached_file() {
    let preview = preview(&[
        AdmittedPart::Text {
            text: "a".repeat(PREVIEW_MAX_BYTES),
        },
        AdmittedPart::Attachment {
            attachment_id: "019abcde-f001-7a23-8b45-6789abcdef31".parse().unwrap(),
            media_type: "image/png".into(),
            name: "shot.png".into(),
            bytes: 12,
        },
    ]);
    assert!(preview.text().starts_with("[image: shot.png, 12 bytes]\n"));
    assert_eq!(preview.text().len(), PREVIEW_MAX_BYTES);
}
