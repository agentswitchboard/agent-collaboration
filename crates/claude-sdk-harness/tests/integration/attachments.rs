use super::{DispatchResult, Fixture, PromptContent, WireOutcome, WorkReply};
use claude_sdk_harness::session_controls::prepare_prompt;
use serde_json::{Value, json};
use session_event_model::{
    ProviderSubmission, ProviderTurnInput, SelectedSkill, SkillInvocationName,
};

fn mixed_blocks() -> Vec<PromptContent> {
    vec![
        PromptContent::text("echo attachments $inspect now".into()).unwrap(),
        PromptContent::image("image/png".into(), "iVBORw0KGgo=".into(), None).unwrap(),
        PromptContent::resource_link("file:///docs".into(), "docs".into(), None).unwrap(),
        PromptContent::embedded_text(
            "file:///note.txt".into(),
            Some("text/plain".into()),
            "text body".into(),
        )
        .unwrap(),
        PromptContent::embedded_blob(
            "file:///report.pdf".into(),
            Some("application/pdf".into()),
            "JVBERi0=".into(),
        )
        .unwrap(),
    ]
}
#[tokio::test]
async fn claude_sdk_dispatch_preserves_attachments_and_skill_order_across_the_bridge() {
    let mut fixture = Fixture::new();
    fixture.activate().await;
    let submission = ProviderSubmission {
        content: mixed_blocks(),
        selected: vec![SelectedSkill {
            invocation_name: SkillInvocationName::new("inspect").unwrap(),
        }],
    };
    let prepared = prepare_prompt(ProviderTurnInput::Prompt(submission)).unwrap();
    assert_eq!(
        prepared.submitted_text(),
        Some("echo attachments $inspect now")
    );
    let (reply, _lease) = fixture.prompt_blocks(prepared.as_harness_content().blocks());
    let WorkReply::Dispatch(DispatchResult::PromptFinished {
        outcome: WireOutcome::Confirmed(done),
        ..
    }) = reply.await.unwrap()
    else {
        panic!("attachment prompt failed")
    };
    let actual: Value = serde_json::from_str(&done.response).unwrap();
    assert_eq!(
        actual,
        json!([
         {"type":"text","text":"echo attachments "},
         {"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgo="}},
         {"type":"text","text":"docs (file:///docs)"},
         {"type":"text","text":"Attached file (file:///note.txt):\ntext body"},
         {"type":"document","source":{"type":"base64","media_type":"application/pdf","data":"JVBERi0="}},
         {"type":"text","text":"/inspect now"}
        ])
    );
    fixture.stop().await;
}

#[test]
fn prepare_prompt_names_the_media_type_before_dispatch() {
    for (mime, block) in [
        (
            "image/svg+xml",
            PromptContent::image("image/svg+xml".into(), "AA==".into(), None).unwrap(),
        ),
        (
            "application/octet-stream",
            PromptContent::embedded_blob(
                "file:///bin".into(),
                Some("application/octet-stream".into()),
                "AA==".into(),
            )
            .unwrap(),
        ),
        (
            "unspecified binary",
            PromptContent::embedded_blob("file:///bin".into(), None, "AA==".into()).unwrap(),
        ),
        (
            "audio/wav",
            PromptContent::audio("audio/wav".into(), "AA==".into()).unwrap(),
        ),
    ] {
        let refusal = prepare_prompt(ProviderTurnInput::Prompt(ProviderSubmission::plain(vec![
            block,
        ])))
        .unwrap_err();
        assert_eq!(
            refusal.to_string(),
            format!("Claude does not support attachment media type {mime}")
        );
    }
}
