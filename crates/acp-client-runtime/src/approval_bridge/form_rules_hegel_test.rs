//! Proof 3 (Hegel generated forms) for ACP form elicitation translation and
//! Mac-side answer checking.

use agent_client_protocol::schema::v1::CreateElicitationRequest;
use approval_request_protocol::{
    DecidedBy, HolderEnding, OfferedOptionId, ProviderCancellation, QuestionAnswer,
    QuestionAnswerValue, QuestionField, QuestionFieldAnswer, QuestionNumber,
};
use hegel::generators as gs;
use serde_json::{Map, Value, json};
use switchboard_approval_ports::{ProviderAskEnding, ProviderAskOffer, ReplyKind};

use super::{
    FormReplyOutcome, encode_form_reply, form_decimal::ExactDecimal,
    form_rules::should_check_pattern, translate_form_request,
};

fn person() -> DecidedBy {
    DecidedBy::Person {
        person_id: "01900000-0000-7000-8000-000000000099"
            .parse()
            .expect("person id"),
    }
}

fn question_reply(ending: HolderEnding<QuestionAnswer, ProviderCancellation>) -> ReplyKind {
    ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion { ending })
}

fn decided(fields: Vec<QuestionFieldAnswer>) -> ReplyKind {
    question_reply(HolderEnding::Decided {
        answer: QuestionAnswer::answered(fields).expect("valid Central answer"),
        by: person(),
    })
}

#[derive(Clone, Debug)]
enum GenFieldSpec {
    Number {
        min: Option<f64>,
        max: Option<f64>,
        default: Option<f64>,
    },
    Integer {
        min: Option<i64>,
        max: Option<i64>,
        default: Option<i64>,
    },
    Text {
        min_len: Option<u32>,
        max_len: Option<u32>,
        pattern: Option<&'static str>,
        format: Option<&'static str>,
        default: Option<&'static str>,
    },
    Boolean {
        default: Option<bool>,
    },
    SingleChoice {
        titled: bool,
        values: &'static [&'static str],
        default: Option<&'static str>,
    },
    MultiChoice {
        titled: bool,
        values: &'static [&'static str],
        min_items: Option<u64>,
        max_items: Option<u64>,
        default: Option<&'static [&'static str]>,
    },
    Unknown {
        kind: &'static str,
    },
}

fn opt_sample<T: Clone + std::fmt::Debug + Send + Sync + 'static>(
    case: &hegel::TestCase,
    choices: Vec<T>,
) -> Option<T> {
    case.draw(gs::booleans())
        .then(|| case.draw(gs::sampled_from(choices)))
}

fn draw_field_spec(case: &hegel::TestCase) -> GenFieldSpec {
    match case.draw(gs::integers().min_value(0_u8).max_value(6)) {
        0 => GenFieldSpec::Number {
            min: opt_sample(case, vec![-10.5, -0.0, 0.1, 1.0, 5.5, 20.0]),
            max: opt_sample(case, vec![-1.0, 0.1, 5.5, 10.0, 100.0]),
            default: opt_sample(case, vec![-0.0, 0.1, 5.0]),
        },
        1 => GenFieldSpec::Integer {
            min: opt_sample(case, vec![-100_i64, 0, 1, 10, 9_007_199_254_740_993]),
            max: opt_sample(case, vec![0_i64, 5, 65_535, 9_007_199_254_740_993]),
            default: opt_sample(case, vec![0_i64, 5, 8080]),
        },
        2 => GenFieldSpec::Text {
            min_len: opt_sample(case, vec![0_u32, 1, 3, 5]),
            max_len: opt_sample(case, vec![1_u32, 3, 8, 20]),
            pattern: opt_sample(case, vec!["^[a-z]+$", "^[0-9]{2,4}$", "(?=.*[a-z]).+"]),
            format: opt_sample(case, vec!["email", "uri", "date", "date-time"]),
            default: opt_sample(case, vec!["", "hello"]),
        },
        3 => GenFieldSpec::Boolean {
            default: case.draw(gs::booleans()).then(|| case.draw(gs::booleans())),
        },
        4 => GenFieldSpec::SingleChoice {
            titled: case.draw(gs::booleans()),
            values: &["alpha", "beta", "gamma"],
            default: opt_sample(case, vec!["beta", "ghost"]),
        },
        5 => GenFieldSpec::MultiChoice {
            titled: case.draw(gs::booleans()),
            values: &["x", "y", "z"],
            min_items: opt_sample(case, vec![0_u64, 1, 2, 4, 300]),
            max_items: opt_sample(case, vec![1_u64, 2, 3, 500]),
            default: opt_sample(case, vec![&["x"][..], &["ghost"][..], &[][..]]),
        },
        _ => GenFieldSpec::Unknown {
            kind: case.draw(gs::sampled_from(vec!["photo", "file"])),
        },
    }
}

fn put_opt<T: serde::Serialize>(obj: &mut Map<String, Value>, key: &str, val: &Option<T>) {
    if let Some(v) = val {
        obj.insert(key.to_owned(), json!(v));
    }
}

fn field_spec_json(spec: &GenFieldSpec) -> Value {
    let mut obj = Map::new();
    match spec {
        GenFieldSpec::Number { min, max, default } => {
            obj.insert("type".to_owned(), json!("number"));
            put_opt(&mut obj, "minimum", min);
            put_opt(&mut obj, "maximum", max);
            put_opt(&mut obj, "default", default);
        }
        GenFieldSpec::Integer { min, max, default } => {
            obj.insert("type".to_owned(), json!("integer"));
            put_opt(&mut obj, "minimum", min);
            put_opt(&mut obj, "maximum", max);
            put_opt(&mut obj, "default", default);
        }
        GenFieldSpec::Text {
            min_len,
            max_len,
            pattern,
            format,
            default,
        } => {
            obj.insert("type".to_owned(), json!("string"));
            put_opt(&mut obj, "minLength", min_len);
            put_opt(&mut obj, "maxLength", max_len);
            put_opt(&mut obj, "pattern", pattern);
            put_opt(&mut obj, "format", format);
            put_opt(&mut obj, "default", default);
        }
        GenFieldSpec::Boolean { default } => {
            obj.insert("type".to_owned(), json!("boolean"));
            put_opt(&mut obj, "default", default);
        }
        GenFieldSpec::SingleChoice {
            titled,
            values,
            default,
        } => {
            obj.insert("type".to_owned(), json!("string"));
            if *titled {
                let items = values
                    .iter()
                    .map(|v| json!({"const": v, "title": format!("Title-{v}")}))
                    .collect();
                obj.insert("oneOf".to_owned(), Value::Array(items));
            } else {
                obj.insert("enum".to_owned(), json!(values));
            }
            put_opt(&mut obj, "default", default);
        }
        GenFieldSpec::MultiChoice {
            titled,
            values,
            min_items,
            max_items,
            default,
        } => {
            obj.insert("type".to_owned(), json!("array"));
            let items = if *titled {
                let any_of: Vec<_> = values
                    .iter()
                    .map(|v| json!({"const": v, "title": format!("Opt-{v}")}))
                    .collect();
                json!({ "anyOf": any_of })
            } else {
                json!({ "type": "string", "enum": values })
            };
            obj.insert("items".to_owned(), items);
            put_opt(&mut obj, "minItems", min_items);
            put_opt(&mut obj, "maxItems", max_items);
            put_opt(&mut obj, "default", default);
        }
        GenFieldSpec::Unknown { kind } => {
            obj.insert("type".to_owned(), json!(kind));
        }
    }
    Value::Object(obj)
}

fn spec_is_impossible(spec: &GenFieldSpec) -> bool {
    match spec {
        GenFieldSpec::Number {
            min: Some(min),
            max: Some(max),
            ..
        } => min > max,
        GenFieldSpec::Integer {
            min: Some(min),
            max: Some(max),
            ..
        } => min > max,
        GenFieldSpec::Text {
            min_len: Some(min),
            max_len: Some(max),
            ..
        } => min > max,
        GenFieldSpec::MultiChoice {
            values,
            min_items,
            max_items,
            ..
        } => {
            let len = u64::try_from(values.len()).unwrap_or(u64::MAX);
            min_items.is_some_and(|min| min > len)
                || min_items
                    .zip(*max_items)
                    .is_some_and(|(min, max)| min > max)
        }
        GenFieldSpec::Unknown { .. } => true,
        _ => false,
    }
}

fn draw_central_answer_for_field(
    case: &hegel::TestCase,
    field: &QuestionField,
) -> Option<QuestionAnswerValue> {
    if !field.required() && case.draw(gs::booleans()) {
        return None;
    }
    let answer = match field {
        QuestionField::Number { .. } => {
            let spelling = case.draw(gs::sampled_from(vec![
                "-100".to_owned(),
                "-0.0".to_owned(),
                "0".to_owned(),
                "0.1".to_owned(),
                "1".to_owned(),
                "5".to_owned(),
                "5.5".to_owned(),
                "9007199254740993".to_owned(),
                "99999".to_owned(),
                "9".repeat(40),
            ]));
            QuestionAnswerValue::Number {
                value: QuestionNumber::new(spelling).expect("valid QuestionNumber"),
            }
        }
        QuestionField::Text { .. } => {
            let text = case.draw(gs::sampled_from(vec![
                "".to_owned(),
                "a".to_owned(),
                "abc".to_owned(),
                "123".to_owned(),
                "😀".to_owned(),
                "😀😀".to_owned(),
                "hello-world-too-long-text".to_owned(),
            ]));
            QuestionAnswerValue::Text { value: text }
        }
        QuestionField::Boolean { .. } => QuestionAnswerValue::Boolean {
            value: case.draw(gs::booleans()),
        },
        QuestionField::SingleChoice { options, .. } => {
            let max = u8::try_from(options.as_slice().len()).expect("<=255");
            let ordinal = case.draw(gs::integers().min_value(1_u8).max_value(max));
            QuestionAnswerValue::SelectedOptions {
                selected_option_ids: vec![OfferedOptionId::new(ordinal).expect("ord")],
            }
        }
        QuestionField::MultiChoice { selection, .. } => {
            let bounds = selection.counts();
            let count = case.draw(
                gs::integers()
                    .min_value(*bounds.start())
                    .max_value(*bounds.end()),
            );
            let ids = (1..=count)
                .map(|i| OfferedOptionId::new(u8::try_from(i).expect("<=255")).expect("ord"))
                .collect();
            QuestionAnswerValue::SelectedOptions {
                selected_option_ids: ids,
            }
        }
    };
    Some(answer)
}

fn value_fits_spec(spec: &GenFieldSpec, value: &Value) -> bool {
    match spec {
        GenFieldSpec::Number { min, max, .. } => {
            let Some(raw) = value.as_number() else {
                return false;
            };
            let s = raw.to_string();
            let Some(actual) = ExactDecimal::parse(&s)
                .or_else(|| raw.as_f64().and_then(ExactDecimal::from_finite_f64))
            else {
                return false;
            };
            min.and_then(ExactDecimal::from_finite_f64)
                .is_none_or(|lo| actual >= lo)
                && max
                    .and_then(ExactDecimal::from_finite_f64)
                    .is_none_or(|hi| actual <= hi)
        }
        GenFieldSpec::Integer { min, max, .. } => {
            let Some(n) = value.as_i64() else {
                return false;
            };
            min.is_none_or(|lo| n >= lo) && max.is_none_or(|hi| n <= hi)
        }
        GenFieldSpec::Text {
            min_len,
            max_len,
            pattern,
            ..
        } => {
            let Some(text) = value.as_str() else {
                return false;
            };
            let chars = text.chars().count();
            let min_ok =
                min_len.is_none_or(|lo| chars >= usize::try_from(lo).unwrap_or(usize::MAX));
            let max_ok =
                max_len.is_none_or(|hi| chars <= usize::try_from(hi).unwrap_or(usize::MAX));
            let pat_ok = pattern
                .as_deref()
                .filter(|p| should_check_pattern(p, text))
                .and_then(|p| regex::Regex::new(p).ok())
                .is_none_or(|re| re.is_match(text));
            min_ok && max_ok && pat_ok
        }
        GenFieldSpec::Boolean { .. } => value.is_boolean(),
        GenFieldSpec::SingleChoice { values, .. } => {
            value.as_str().is_some_and(|s| values.contains(&s))
        }
        GenFieldSpec::MultiChoice {
            values,
            min_items,
            max_items,
            ..
        } => {
            let Some(arr) = value.as_array() else {
                return false;
            };
            let len = u64::try_from(arr.len()).unwrap_or(u64::MAX);
            min_items.is_none_or(|lo| len >= lo)
                && max_items.is_none_or(|hi| len <= hi)
                && arr
                    .iter()
                    .all(|v| v.as_str().is_some_and(|s| values.contains(&s)))
        }
        GenFieldSpec::Unknown { .. } => false,
    }
}

fn spec_default_value(spec: &GenFieldSpec) -> Option<Value> {
    match spec {
        GenFieldSpec::Number { default, .. } => default.and_then(|d| {
            let dec = ExactDecimal::from_finite_f64(d)?;
            dec.to_json_number(&dec.to_string(), false)
                .ok()
                .map(Value::Number)
        }),
        GenFieldSpec::Integer { default, .. } => {
            default.map(|d| Value::Number(serde_json::Number::from(d)))
        }
        GenFieldSpec::Text { default, .. } | GenFieldSpec::SingleChoice { default, .. } => {
            default.map(|s| Value::String(s.to_owned()))
        }
        GenFieldSpec::Boolean { default } => default.map(Value::Bool),
        GenFieldSpec::MultiChoice { default, .. } => default.map(|items| {
            Value::Array(
                items
                    .iter()
                    .map(|s| Value::String((*s).to_owned()))
                    .collect(),
            )
        }),
        GenFieldSpec::Unknown { .. } => None,
    }
}

fn expected_fill_default(spec: &GenFieldSpec, is_req: bool) -> Option<Value> {
    if is_req {
        return None;
    }
    let val = spec_default_value(spec)?;
    value_fits_spec(spec, &val).then_some(val)
}

fn assert_field_carries_rules_and_default(
    spec: &GenFieldSpec,
    is_req: bool,
    field: &QuestionField,
) {
    let desc = field.description().map(|d| d.as_str()).unwrap_or("");
    let has_bound = |has_min: bool, has_max: bool| {
        if has_min || has_max {
            assert!(
                desc.contains("Between") || desc.contains("At least") || desc.contains("At most"),
                "{desc}"
            );
        }
    };
    if spec_default_value(spec).is_some() {
        let (want, forbid) = if expected_fill_default(spec, is_req).is_some() {
            ("If you leave it empty:", "The agent suggests:")
        } else {
            ("The agent suggests:", "If you leave it empty:")
        };
        assert!(desc.contains(want) && !desc.contains(forbid), "{desc}");
    }
    match spec {
        GenFieldSpec::Integer { min, max, .. } => {
            assert!(matches!(field, QuestionField::Number { .. }));
            assert!(desc.contains("A whole number."));
            has_bound(min.is_some(), max.is_some());
        }
        GenFieldSpec::Number { min, max, .. } => {
            assert!(matches!(field, QuestionField::Number { .. }));
            has_bound(min.is_some(), max.is_some());
        }
        GenFieldSpec::Text {
            min_len,
            max_len,
            pattern,
            format,
            ..
        } => {
            assert!(matches!(field, QuestionField::Text { .. }));
            if min_len.is_some() || max_len.is_some() {
                assert!(desc.contains("character"), "{desc}");
            }
            if let Some(pat) = pattern {
                assert!(desc.contains(pat), "{desc}");
            }
            if format.is_some() {
                assert!(!desc.is_empty(), "{desc}");
            }
        }
        GenFieldSpec::Boolean { .. } => assert!(matches!(field, QuestionField::Boolean { .. })),
        GenFieldSpec::SingleChoice { .. } => {
            assert!(matches!(field, QuestionField::SingleChoice { .. }));
        }
        GenFieldSpec::MultiChoice { .. } => {
            assert!(matches!(field, QuestionField::MultiChoice { .. }));
        }
        GenFieldSpec::Unknown { .. } => panic!("unknown kind must never translate"),
    }
}

#[test]
fn hegel_generated_forms_either_offer_every_rule_and_default_or_give_true_reason() {
    hegel::Hegel::new(|case: hegel::TestCase| {
        let field_count: usize = case.draw(gs::integers().min_value(0_usize).max_value(4));
        let mut specs: Vec<(String, GenFieldSpec, bool)> = Vec::with_capacity(field_count);
        let mut props = Map::new();
        let mut required = Vec::new();
        for idx in 0..field_count {
            let name = format!("f{idx}");
            let spec = draw_field_spec(&case);
            let is_req = case.draw(gs::booleans());
            props.insert(name.clone(), field_spec_json(&spec));
            if is_req {
                required.push(name.clone());
            }
            specs.push((name, spec, is_req));
        }
        let form: CreateElicitationRequest = serde_json::from_value(json!({
            "mode": "form",
            "sessionId": "sess-hegel",
            "message": "Fill out form",
            "requestedSchema": {
                "type": "object",
                "properties": Value::Object(props),
                "required": required,
            }
        }))
        .expect("valid form request");

        let expect_unshowable =
            specs.is_empty() || specs.iter().any(|(_, spec, _)| spec_is_impossible(spec));
        match translate_form_request(&form) {
            Err(err) => {
                assert!(
                    expect_unshowable,
                    "unexpected refusal {err:?} for showable form {specs:?}"
                );
                assert!(!err.to_string().is_empty());
            }
            Ok((sid, offer, table)) => {
                assert!(!expect_unshowable, "impossible form translated: {specs:?}");
                assert_eq!(sid, "sess-hegel");
                let ProviderAskOffer::ProviderQuestion { offer } = offer else {
                    panic!("expected ProviderQuestion");
                };
                assert_eq!(offer.fields().as_slice().len(), specs.len());
                for ((_, spec, is_req), field) in specs.iter().zip(offer.fields().as_slice().iter())
                {
                    assert_field_carries_rules_and_default(spec, *is_req, field);
                }

                // Draw a Central-valid answer and track which fields were left empty
                // (missing, or "" / [] when a fill-in default exists).
                let mut answers = Vec::new();
                let mut filled_from_empty = std::collections::BTreeSet::new();
                let mut answered_names = std::collections::BTreeSet::new();
                for ((name, spec, is_req), field) in
                    specs.iter().zip(offer.fields().as_slice().iter())
                {
                    let has_fill = expected_fill_default(spec, *is_req).is_some();
                    if let Some(value) = draw_central_answer_for_field(&case, field) {
                        let empty_val = matches!(
                            &value,
                            QuestionAnswerValue::Text { value } if value.is_empty()
                        ) || matches!(
                            &value,
                            QuestionAnswerValue::SelectedOptions {
                                selected_option_ids
                            } if selected_option_ids.is_empty()
                        );
                        if empty_val && has_fill {
                            filled_from_empty.insert(name.as_str());
                        } else {
                            answered_names.insert(name.as_str());
                        }
                        answers.push(QuestionFieldAnswer {
                            field_id: field.field_id().clone(),
                            value,
                        });
                    }
                }
                let encoded = encode_form_reply(&table, decided(answers))
                    .expect("Central-valid answer never produces a hard translation fault");
                match encoded {
                    FormReplyOutcome::Wire(wire) => {
                        assert_eq!(wire["action"], "accept");
                        let content = wire["content"].as_object().expect("content object");
                        for (name, spec, is_req) in &specs {
                            if answered_names.contains(name.as_str()) {
                                let val = content.get(name).expect("answered field present");
                                assert!(value_fits_spec(spec, val), "value {val} failed {spec:?}");
                            } else {
                                assert_eq!(
                                    content.get(name),
                                    expected_fill_default(spec, *is_req).as_ref(),
                                    "empty field {name} (explicit={}) default mismatch",
                                    filled_from_empty.contains(name.as_str())
                                );
                            }
                        }
                    }
                    FormReplyOutcome::BreaksRule { detail } => {
                        assert!(detail.contains("The answer to \""), "{detail}");
                    }
                }

                // Declined and cancelled stay without content even when defaults exist.
                let declined = question_reply(HolderEnding::Decided {
                    answer: QuestionAnswer::Declined {},
                    by: person(),
                });
                assert_eq!(
                    encode_form_reply(&table, declined).expect("decline"),
                    FormReplyOutcome::Wire(json!({"action": "decline"}))
                );
                let timed_out = question_reply(HolderEnding::TimedOut {});
                assert_eq!(
                    encode_form_reply(&table, timed_out).expect("cancel"),
                    FormReplyOutcome::Wire(json!({"action": "cancel"}))
                );
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(300).seed(Some(279)))
    .run();
}
