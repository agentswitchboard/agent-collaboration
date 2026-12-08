use super::*;
use hegel::generators as gs;
use std::str::FromStr;

#[hegel::test(test_cases = 400)]
fn a_key_is_trimmed_lower_case_and_normalizing_it_again_changes_nothing(case: hegel::TestCase) {
    // Arrange: any text, padded with whitespace on either side.
    let core = case.draw(gs::text().max_size(160));
    let padding = case.draw(gs::sampled_from(vec!["", " ", "\t", "  \n"]));
    let raw = format!("{padding}{core}{padding}");

    // Act
    let normalized = KeepWarmModelKey::normalize(&raw);

    // Assert: the oracle applies the rules directly to the trimmed text.
    let trimmed = raw.trim();
    let expected = if trimmed.is_empty() {
        Err(KeepWarmModelRefusal::Empty)
    } else if trimmed.chars().count() > KEEP_WARM_MODEL_KEY_MAX_CHARS {
        Err(KeepWarmModelRefusal::TooLong)
    } else if trimmed
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
    {
        Err(KeepWarmModelRefusal::InvalidCharacter)
    } else {
        Ok(trimmed.to_ascii_lowercase())
    };
    assert_eq!(
        normalized
            .as_ref()
            .map(KeepWarmModelKey::as_str)
            .map_err(|refusal| *refusal),
        expected.as_deref().map_err(|refusal| *refusal)
    );
    if let Ok(key) = normalized {
        assert_eq!(KeepWarmModelKey::normalize(key.as_str()), Ok(key.clone()));
        assert_eq!(KeepWarmModelKey::from_str(key.as_str()), Ok(key));
    }
}

#[test]
fn two_spellings_of_one_model_share_a_key_and_stored_text_must_already_be_normal() {
    let spelled = KeepWarmModelKey::normalize("  Claude-Opus-4.5 ").unwrap();
    let plain = KeepWarmModelKey::normalize("claude-opus-4.5").unwrap();
    assert_eq!(spelled, plain);
    assert_eq!(spelled.as_str(), "claude-opus-4.5");
    assert_eq!(
        KeepWarmModelKey::from_str("Claude-Opus-4.5"),
        Err(KeepWarmModelRefusal::NotNormalized)
    );
    assert_eq!(
        KeepWarmModelKey::from_str(" claude-opus-4.5"),
        Err(KeepWarmModelRefusal::NotNormalized)
    );
    assert_eq!(
        KeepWarmModelKey::normalize("gpt 5"),
        Err(KeepWarmModelRefusal::InvalidCharacter)
    );
    assert_eq!(
        KeepWarmModelKey::normalize(&"m".repeat(KEEP_WARM_MODEL_KEY_MAX_CHARS + 1)),
        Err(KeepWarmModelRefusal::TooLong)
    );
    assert!(KeepWarmModelKey::normalize(&"m".repeat(KEEP_WARM_MODEL_KEY_MAX_CHARS)).is_ok());
}
