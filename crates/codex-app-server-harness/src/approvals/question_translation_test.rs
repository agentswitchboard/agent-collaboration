use super::*;
use approval_request_protocol::{DecidedBy, HolderEnding, QuestionFieldAnswer, QuestionNumber};
use switchboard_approval_ports::{ProviderAskEnding, ReplyKind};
fn encode(table: NativeAnswerTable, answer: QuestionAnswer) -> Option<Value> {
    (table.encode)(ReplyKind::CentralEnding(
        ProviderAskEnding::ProviderQuestion {
            ending: HolderEnding::Decided {
                answer,
                by: DecidedBy::Person {
                    person_id: "01900000-0000-7000-8000-000000000001".parse().unwrap(),
                },
            },
        },
    ))
}
fn answer(value: QuestionAnswerValue) -> QuestionAnswer {
    QuestionAnswer::answered(vec![QuestionFieldAnswer {
        field_id: field_id(0).unwrap(),
        value,
    }])
    .unwrap()
}
fn selected(n: u8) -> QuestionAnswer {
    answer(QuestionAnswerValue::SelectedOptions {
        selected_option_ids: vec![OfferedOptionId::new(n).unwrap()],
    })
}
fn input(spec: Value) -> Value {
    json!({"serverName":"demo","message":"pick","requestedSchema":{"type":"object","properties":{"original":spec},"required":["original"]}})
}
#[test]
fn free_input_and_choice_keys_survive_ordinal_mapping() {
    let mut q = json!({"id":"key","header":"label","question":"choose","options":[{"label":"A","description":"first"},{"label":"B","description":"second"}]});
    let table = |question: &Value| questions(&json!({"questions":[question]})).unwrap();
    assert_eq!(
        encode(table(&q), selected(2)),
        Some(json!({"answers":{"key":{"answers":["B"]}}}))
    );
    assert!(encode(table(&q), selected(3)).is_none());
    assert_eq!(
        encode(table(&q), QuestionAnswer::declined()),
        Some(json!({"answers":{}}))
    );
    q["isOther"] = json!(true);
    assert_eq!(
        encode(
            table(&q),
            answer(QuestionAnswerValue::Text {
                value: "different".into()
            })
        ),
        Some(json!({"answers":{"key":{"answers":["different"]}}}))
    );
    assert!(questions(&json!({"questions":[q,q]})).is_none());
    q["isSecret"] = json!(true);
    assert!(questions(&json!({"questions":[q]})).is_none());
    q["isSecret"] = json!(false);
    q["id"] = json!("");
    assert!(questions(&json!({"questions":[q]})).is_none());
}
#[test]
fn form_answers_preserve_keys_types_and_exact_decimal_spelling() {
    for (spec, response, expected) in [
        (
            json!({"type":"string"}),
            answer(QuestionAnswerValue::Text {
                value: "value".into(),
            }),
            json!("value"),
        ),
        (
            json!({"type":"boolean"}),
            answer(QuestionAnswerValue::Boolean { value: false }),
            json!(false),
        ),
        (
            json!({"type":"number"}),
            answer(QuestionAnswerValue::Number {
                value: QuestionNumber::new("1.25").unwrap(),
            }),
            json!(1.25),
        ),
        (
            json!({"type":"string","enum":["x","y"],"enumNames":["X","Y"]}),
            selected(2),
            json!("y"),
        ),
        (
            json!({"type":"string","oneOf":[{"const":"a","title":"first"},{"const":"b","title":"second"}]}),
            selected(1),
            json!("a"),
        ),
        (
            json!({"type":"array","items":{"type":"string","enum":["x","y"]},"minItems":1,"maxItems":2}),
            selected(1),
            json!(["x"]),
        ),
        (
            json!({"type":"array","items":{"anyOf":[{"const":"A","title":"a"},{"const":"B","title":"b"}]}}),
            selected(2),
            json!(["B"]),
        ),
    ] {
        let params = input(spec);
        assert_eq!(
            encode(form(&params).unwrap(), response),
            Some(json!({"action":"accept","content":{"original":expected}}))
        );
        assert_eq!(
            encode(form(&params).unwrap(), QuestionAnswer::declined()),
            Some(json!({"action":"decline"}))
        );
    }
    let table = form(&input(json!({"type":"number"}))).unwrap();
    assert!(
        encode(
            table,
            answer(QuestionAnswerValue::Number {
                value: QuestionNumber::new("0.1234567890123456789").unwrap()
            })
        )
        .is_none()
    );
}
#[test]
fn invalid_forms_and_unrepresentable_choices_are_refused() {
    for spec in [
        json!({"type":"object"}),
        json!({"type":"number","minimum":0}),
        json!({"type":"string","minItems":1}),
        json!({"type":"string","enum":["a","a"]}),
        json!({"type":"string","enum":["a","b"],"enumNames":["A"]}),
        json!({"type":"string","enumNames":["x"]}),
        json!({"type":"string","enum":["a"],"oneOf":[]}),
        json!({"type":"array"}),
        json!({"type":"array","items":{"type":"number","enum":["a","b"]}}),
        json!({"type":"array","items":{"enum":["x","y"]},"minItems":2,"maxItems":1}),
        json!({"type":"boolean","enum":["y"]}),
    ] {
        assert!(form(&input(spec.clone())).is_none(), "{spec}");
    }
    let mut params = input(json!({"type":"string"}));
    params["requestedSchema"]["required"] = json!(["missing"]);
    assert!(form(&params).is_none());
    params["requestedSchema"]["type"] = json!("array");
    assert!(form(&params).is_none());
    assert!(form(&json!({})).is_none());
    assert!(
        encode(
            form(&input(json!({"type":"boolean"}))).unwrap(),
            selected(1)
        )
        .is_none()
    );
}
