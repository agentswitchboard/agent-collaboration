use super::*;
use approval_request_protocol::{DecidedBy, OfferedOptionId, QuestionFieldAnswer};
use session_event_model::{ChoiceOption, QuestionFields as SourceFields};

fn question(fields: Vec<QuestionField>) -> QuestionContent {
    QuestionContent {
        prompt: "Choose".into(),
        fields: SourceFields::new(fields).unwrap(),
    }
}

fn options() -> Vec<ChoiceOption> {
    ["second", "first"]
        .into_iter()
        .map(|id| ChoiceOption {
            option_id: id.into(),
            label: "Same".into(),
        })
        .collect()
}

fn multi(min: Option<usize>) -> QuestionField {
    QuestionField::MultiChoice {
        field_id: "regions".into(),
        label: "Where?".into(),
        description: Some("Select regions".into()),
        required: true,
        options: options(),
        min,
        max: Some(1),
    }
}
fn single() -> QuestionField {
    QuestionField::SingleChoice {
        field_id: "stage".into(),
        label: "Stage?".into(),
        description: None,
        required: true,
        options: options(),
    }
}
fn field(id: u8, value: Answer) -> QuestionFieldAnswer {
    QuestionFieldAnswer {
        field_id: QuestionFieldId::new(id).unwrap(),
        value,
    }
}
fn chosen(id: u8, ids: &[u8]) -> QuestionFieldAnswer {
    field(
        id,
        Answer::SelectedOptions {
            selected_option_ids: ids
                .iter()
                .map(|value| OfferedOptionId::new(*value).unwrap())
                .collect(),
        },
    )
}
fn reply(fields: Vec<QuestionFieldAnswer>) -> ReplyKind {
    ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
        ending: HolderEnding::Decided {
            answer: QuestionAnswer::Answered { fields },
            by: DecidedBy::Person {
                person_id: "01900000-0000-7000-8000-000000000099".parse().unwrap(),
            },
        },
    })
}

#[test]
fn typed_answers_keep_descriptions_bounds_and_optional_fields() {
    let (offer, table) = translate_question_request(&question(vec![
        multi(Some(1)),
        QuestionField::Text {
            field_id: "note".into(),
            label: "Note".into(),
            description: None,
            required: false,
        },
        QuestionField::Boolean {
            field_id: "confirm".into(),
            label: "OK?".into(),
            description: None,
            required: true,
        },
    ]))
    .unwrap();
    let ProviderAskOffer::ProviderQuestion { offer } = offer else {
        panic!("wrong offer")
    };
    assert!(
        matches!(offer.fields.as_slice(),[Field::MultiChoice{selection,description:Some(desc),required:true,..},Field::Text{required:false,..},Field::Boolean{required:true,..}] if selection.counts()==(1..=1) && desc.as_str()=="Select regions")
    );
    let boolean = || field(3, Answer::Boolean { value: true });
    for content in [
        vec![chosen(1, &[2]), boolean()],
        vec![
            boolean(),
            field(
                2,
                Answer::Text {
                    value: "checked".into(),
                },
            ),
            chosen(1, &[2]),
        ],
    ] {
        let has_note = content.len() == 3;
        let QuestionResponse::Answered { content } =
            translate_question_reply(&table, reply(content)).unwrap()
        else {
            panic!("expected an answer")
        };
        assert_eq!(
            content.get("regions"),
            Some(&QuestionAnswerValue::SelectedOptions {
                selected_option_ids: vec!["first".into()]
            })
        );
        assert_eq!(
            content.get("confirm"),
            Some(&QuestionAnswerValue::Boolean(true))
        );
        assert_eq!(
            content.get("note").cloned(),
            has_note.then(|| QuestionAnswerValue::Text("checked".into()))
        );
    }
    for invalid in [vec![], vec![1, 2]] {
        assert_eq!(
            translate_question_reply(&table, reply(vec![chosen(1, &invalid), boolean()])),
            Err(Fault::InvalidFieldValue)
        );
    }
}

#[test]
fn ordinal_and_type_faults_never_fall_back() {
    let (_, table) = translate_question_request(&question(vec![single()])).unwrap();
    for (entries, cause) in [
        (vec![], Fault::MissingRequiredField),
        (
            vec![chosen(1, &[1]), chosen(1, &[2])],
            Fault::DuplicateFieldOrdinal,
        ),
        (
            vec![chosen(1, &[1]), chosen(2, &[1])],
            Fault::UnknownFieldOrdinal,
        ),
        (vec![chosen(1, &[3])], Fault::UnknownOptionOrdinal),
        (vec![chosen(1, &[])], Fault::InvalidFieldValue),
        (vec![chosen(1, &[1, 2])], Fault::InvalidFieldValue),
        (
            vec![field(
                1,
                Answer::Text {
                    value: "one".into(),
                },
            )],
            Fault::InvalidFieldValue,
        ),
    ] {
        assert_eq!(translate_question_reply(&table, reply(entries)), Err(cause));
    }
    assert_eq!(
        translate_question_reply(
            &table,
            ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
                ending: HolderEnding::TimedOut {}
            })
        ),
        Err(Fault::WrongEndingKind)
    );
    assert_eq!(
        translate_question_reply(
            &table,
            ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
                ending: HolderEnding::TimedOut {}
            })
        ),
        Ok(QuestionResponse::Cancelled)
    );
}

#[test]
fn rejects_number_ambiguous_ids_and_unrepresentable_offers() {
    let number = QuestionField::Number {
        field_id: "n".into(),
        label: "N".into(),
        description: None,
        required: true,
    };
    assert!(matches!(
        translate_question_request(&question(vec![number])),
        Err(UncarriableAsk::InvalidOffer(UncarriableShape::NumberField))
    ));
    let text = |id: String| QuestionField::Text {
        field_id: id,
        label: "Text".into(),
        description: None,
        required: true,
    };
    for fields in [
        vec![single(), single()],
        vec![text(String::new())],
        (0..=MAX_QUESTION_FIELDS)
            .map(|i| text(i.to_string()))
            .collect(),
    ] {
        assert!(translate_question_request(&question(fields)).is_err());
    }
    let (_, table) = translate_question_request(&question(vec![multi(None)])).unwrap();
    assert_eq!(
        translate_question_reply(&table, reply(vec![chosen(1, &[])])).unwrap(),
        QuestionResponse::Answered {
            content: BTreeMap::from([(
                "regions".into(),
                QuestionAnswerValue::SelectedOptions {
                    selected_option_ids: vec![]
                }
            )])
        }
    );
}
