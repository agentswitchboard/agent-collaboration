use super::matches_media;

#[test]
fn only_matching_file_signatures_pass() {
    let files: [(&str, &[u8]); 5] = [
        ("image/png", b"\x89PNG\r\n\x1a\n"),
        ("image/jpeg", b"\xff\xd8\xff"),
        ("image/gif", b"GIF89a"),
        ("image/webp", b"RIFF1234WEBP"),
        ("application/pdf", b"%PDF-"),
    ];
    assert_eq!(
        switchboard_session_payloads::session_client::AttachmentMediaType::ALL
            .map(|media| media.as_str()),
        files.map(|(name, _)| name)
    );
    for (media, data) in files {
        for (label, _) in files {
            assert_eq!(matches_media(label, data), label == media);
        }
        assert!(!matches_media(media, b""));
        assert!(!matches_media("text/plain", data));
    }
}
