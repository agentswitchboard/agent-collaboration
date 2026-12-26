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
    assert!(preview.text().starts_with("[image: shot.png, 1 KB]\n"));
    assert_eq!(preview.text().len(), PREVIEW_MAX_BYTES);
}

#[test]
fn attachment_sizes_round_in_decimal_units_and_never_display_zero() {
    for (bytes, expected) in [
        (1, "1 KB"),
        (999, "1 KB"),
        (1_499, "1 KB"),
        (1_500, "2 KB"),
        (345_678, "346 KB"),
        (999_999, "1000 KB"),
        (1_000_000, "1.0 MB"),
        (1_240_000, "1.2 MB"),
    ] {
        let file = AdmittedPart::Attachment {
            attachment_id: "019abcde-f001-7a23-8b45-6789abcdef31".parse().unwrap(),
            name: "book.pdf".into(),
            media_type: "application/pdf".into(),
            bytes,
        };
        assert_eq!(
            preview(&[file]).text(),
            format!("[PDF: book.pdf, {expected}]")
        );
    }
}
