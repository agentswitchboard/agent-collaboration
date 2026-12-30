use super::*;
use central_person_link_client::approvals::{Answer, QuestionAnswer, QuestionField};

#[test]
fn read_displays_every_question_kind_and_escapes_untrusted_labels() {
    let mut output = Vec::new();
    for (index, kind) in ["text", "number", "boolean", "singleChoice", "multiChoice"]
        .into_iter()
        .enumerate()
    {
        let mut field = json!({"kind":kind,"fieldId":index+1,"label":"Input","description":"Details\nnext","required":index!=0});
        let choices = json!([{"optionId":1,"label":"One"},{"optionId":2,"label":"Two"}]);
        if kind == "singleChoice" {
            field["options"] = choices;
        } else if kind == "multiChoice" {
            field["selection"] = json!({"options":choices,"min":1,"max":2});
        }
        let field: QuestionField = serde_json::from_value(field).unwrap();
        write_question_field(&mut output, &field).unwrap();
    }
    let text = String::from_utf8(output).unwrap();
    for (id, detail) in [
        (1, "text, optional"),
        (2, "number, required"),
        (3, "boolean, required"),
        (4, "singleChoice, required"),
        (5, "multiChoice, required"),
    ] {
        assert!(
            text.contains(&format!(
                "Field {id}\n  Input ({detail})\n  Details\\nnext\n"
            )),
            "{text}"
        );
    }
    assert_eq!(text.matches("Option 1: One\n  Option 2: Two").count(), 2);
    assert!(text.contains("min=1 max=2"));
}

#[test]
fn retry_keeps_the_typed_answer_original_quoting_and_operation() {
    let id = "019f0000-0000-7000-8000-00000000c101";
    let operation: RequestId = "019f0000-0000-7000-8000-00000000c102".parse().unwrap();
    let raw = r#"{"kind":"answered","fields":[{"fieldId":1,"value":{"kind":"text","value":"it's $HOME"}}]}"#;
    for (flags, expected, choice) in [
        (
            &["--question-json", raw][..],
            serde_json::from_str(raw).unwrap(),
            format!("--question-json '{}'", raw.replace('\'', "'\\''")),
        ),
        (
            &["--decline-question"][..],
            QuestionAnswer::declined(),
            "--decline-question".to_owned(),
        ),
    ] {
        let ApprovalCommand::Decide(args) =
            command(&[&["decide", id][..], flags].concat()).unwrap()
        else {
            panic!("expected decision")
        };
        assert_eq!(args.answer(), Answer::Question { answer: expected });
        assert_eq!(
            retry_command(&args, Path::new("fleet"), &operation),
            format!(
                "codex-router central approvals decide --target='fleet' {id} {choice} --operation {operation}"
            )
        );
    }
}

#[tokio::test]
async fn question_choices_reach_central_and_finish_the_request() {
    let answer =
        r#"{"kind":"answered","fields":[{"fieldId":1,"value":{"kind":"boolean","value":true}}]}"#;
    for flags in [
        &["--question-json", answer][..],
        &["--decline-question"][..],
    ] {
        let fixture = Fixture::start().await;
        let offers = fixture.seed().await;
        let mut client = fixture.signin.client();
        let id = offers.question.as_str();
        let question = capture(&fixture, &mut client, &["read", id]).await;
        assert!(
            question.text().contains(
                "Continue the provider request?\nField 1\n  Continue (boolean, required)"
            )
        );
        let decided = capture(
            &fixture,
            &mut client,
            &[&["decide", id][..], flags].concat(),
        )
        .await;
        assert_eq!(decided.status, ApprovalExit::Success, "{decided:?}");
        assert_eq!(decided.text(), "Decision saved.\n");
        let waiting = capture(&fixture, &mut client, &["list"]).await;
        assert!(!waiting.text().contains(id));
    }
}
