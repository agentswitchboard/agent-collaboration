use super::*;
use session_event_model::{ProviderSubmission, SelectedSkill, SkillInvocationName};
use std::path::PathBuf;

fn select(name: &str) -> SelectedSkill {
    SelectedSkill {
        invocation_name: SkillInvocationName::new(name).unwrap(),
    }
}

#[test]
fn normalize_selected_tokens_without_changing_history_and_dispatch_each_path_once() {
    let first = "/build  $build\n/unselected\t";
    let second = "$check x$check $check-more /build/file";
    let input = ProviderTurnInput::Prompt(ProviderSubmission {
        content: vec![
            PromptContent::text(first.into()).unwrap(),
            PromptContent::text(second.into()).unwrap(),
        ],
        selected: vec![select("check"), select("build")],
    });
    let paths = SkillPaths::from([
        ("check".to_owned(), PathBuf::from("/check/SKILL.md")),
        ("build".to_owned(), PathBuf::from("/build/SKILL.md")),
        (
            "unselected".to_owned(),
            PathBuf::from("/unselected/SKILL.md"),
        ),
    ]);

    let prompt = prepare_prompt(input).unwrap();

    assert_eq!(prompt.selected_skills(), [select("check"), select("build")]);
    let PreparedPrompt::Input {
        blocks,
        submitted_text,
        ..
    } = prompt
    else {
        panic!("expected prompt")
    };
    assert_eq!(submitted_text, format!("{first}{second}"));
    assert_eq!(
        encode_input(&blocks, &paths).unwrap(),
        [
            json!({"type":"text","text":"$build  $build\n/unselected\t","text_elements":[]}),
            json!({"type":"text","text":second,"text_elements":[]}),
            json!({"type":"skill","name":"build","path":"/build/SKILL.md"}),
            json!({"type":"skill","name":"check","path":"/check/SKILL.md"}),
        ]
    );
    assert_eq!(encode_input(&blocks, &SkillPaths::new()).unwrap().len(), 2);
}

#[test]
fn partial_names_and_paths_are_never_skill_selections() {
    let input = ProviderTurnInput::Prompt(ProviderSubmission {
        content: vec![
            PromptContent::text("list x$build $builder path/build /build/foo".into()).unwrap(),
        ],
        selected: vec![select("build")],
    });
    assert!(
        matches!(prepare_prompt(input),Err(PromptPrepareError::InvalidSelection(message)) if message.contains("$build"))
    );
}

#[test]
fn links_and_embedded_text_do_not_invoke_skills() {
    let blocks = [
        PromptContent::resource_link("file:///readme".into(), "Read".into(), None).unwrap(),
        PromptContent::embedded_text("file:///notes".into(), None, "$check".into()).unwrap(),
    ];
    let paths = SkillPaths::from([("check".into(), PathBuf::from("/check/SKILL.md"))]);
    assert_eq!(
        encode_input(&blocks, &paths).unwrap(),
        [
            json!({"type":"text","text":"Read (file:///readme)","text_elements":[]}),
            json!({"type":"text","text":"file:///notes\n$check","text_elements":[]}),
        ]
    );
}

#[test]
fn each_accepted_image_has_an_exact_data_url() {
    for mime in ["image/png", "image/webp", "image/jpeg", "image/gif"] {
        let block = PromptContent::image(mime.into(), "Zm9v".into(), None).unwrap();
        let input = ProviderTurnInput::Prompt(ProviderSubmission::plain(vec![block]));
        let PreparedPrompt::Input { blocks, .. } = prepare_prompt(input).unwrap() else {
            panic!("expected image prompt")
        };
        assert_eq!(
            encode_input(&blocks, &SkillPaths::new()).unwrap(),
            [json!({"type":"image","url":format!("data:{mime};base64,Zm9v")}),]
        );
    }
}

#[test]
fn unsupported_media_has_a_specific_refusal_and_cannot_bypass_preparation() {
    for (block, reason) in [
        (
            PromptContent::audio("audio/wav".into(), "Zm9v".into()).unwrap(),
            "Codex does not support audio attachments (audio/wav).",
        ),
        (
            PromptContent::image("image/svg+xml".into(), "Zm9v".into(), None).unwrap(),
            "Codex does not support image attachment media type image/svg+xml; use PNG, JPEG, WebP, or GIF.",
        ),
        (
            PromptContent::embedded_blob(
                "file:///notes".into(),
                Some("application/pdf".into()),
                "Zm9v".into(),
            )
            .unwrap(),
            "Codex does not support PDF or binary file attachments (application/pdf); attach an image (PNG, JPEG, WebP, or GIF) instead.",
        ),
    ] {
        assert!(matches!(
            encode_input(std::slice::from_ref(&block), &SkillPaths::new()),
            Err(WorkOfferRefusal::PreparationFailed)
        ));
        let input = ProviderTurnInput::Prompt(ProviderSubmission::plain(vec![block]));
        assert_eq!(
            prepare_prompt(input),
            Err(PromptPrepareError::Unsupported(reason.into()))
        );
    }
}

#[test]
fn compaction_is_a_distinct_operation_without_prompt_text() {
    assert_eq!(
        prepare_prompt(ProviderTurnInput::Compact),
        Ok(PreparedPrompt::Compaction {
            blocks: Vec::new().into()
        })
    );
}
