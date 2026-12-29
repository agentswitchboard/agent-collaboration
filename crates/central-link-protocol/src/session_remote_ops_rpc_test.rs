use super::*;
use serde_json::json;

#[test]
fn control_reads_require_one_to_one_hundred_central_ids() {
    for count in [0, 1, 100, 101] {
        let ids = (0..count)
            .map(|n| format!("019f0000-0000-7000-8000-{n:012x}"))
            .collect::<Vec<_>>();
        let result = serde_json::from_value::<ReadMachineSessionControlState>(
            json!({"centralSessionIds":ids}),
        );
        if count == 1 || count == 100 {
            assert_eq!(result.unwrap().central_session_ids().len(), count);
        } else {
            assert!(result.is_err());
        }
    }
}

#[test]
fn escaped_prompt_parts_are_limited_by_decoded_bytes() {
    for text in [
        "\u{1}".repeat(128 * 1024),
        "\n".repeat(128 * 1024),
        "🦀".repeat(32 * 1024),
    ] {
        let part = RemotePromptPart::try_from(text.clone()).unwrap();
        let encoded = serde_json::to_string(&part).unwrap();
        assert!(encoded.len() <= 768 * 1024 + 2);
        assert_eq!(
            serde_json::from_str::<RemotePromptPart>(&encoded)
                .unwrap()
                .as_str(),
            text
        );
        assert!(serde_json::from_value::<RemotePromptPart>(json!(text + "a")).is_err());
    }
}
