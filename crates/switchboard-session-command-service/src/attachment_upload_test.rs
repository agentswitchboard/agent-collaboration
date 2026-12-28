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

#[test]
fn prompt_frame_counts_padded_files_escaped_text_and_the_json_envelope() {
    use super::{AdmittedPart, Code, MAX_ACP_FRAME_BYTES, SessionLogKey, check_prompt_frame};
    let key = SessionLogKey::for_hub_session("s", "cursor-local", "quoted\"session");
    // Base64 alone fits with room left. The five resource wrappers and RPC envelope do not.
    let mut raw_budget = u64::try_from(MAX_ACP_FRAME_BYTES / 4 * 3 - 240).unwrap();
    let mut files = Vec::new();
    for n in 1..=5 {
        let bytes = raw_budget.min(10 * 1024 * 1024);
        raw_budget -= bytes;
        files.push(AdmittedPart::Attachment {
            attachment_id: format!("019abcde-f001-7a23-8b45-{n:012x}").parse().unwrap(),
            media_type: "application/pdf".into(),
            name: "a.pdf".into(),
            bytes,
        });
    }
    assert_eq!(
        check_prompt_frame(&key, &files, ""),
        Err(Code::PromptTooLarge)
    );
    let Some(AdmittedPart::Attachment { bytes, .. }) = files.last_mut() else {
        panic!("file")
    };
    *bytes -= 2048;
    assert_eq!(check_prompt_frame(&key, &files, &"x".repeat(512)), Ok(()));
    assert_eq!(
        check_prompt_frame(&key, &files, &"\u{1}".repeat(512)),
        Err(Code::PromptTooLarge)
    );
}
