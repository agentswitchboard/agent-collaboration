use super::*;
use hegel::{TestCase, generators as gs};
use switchboard_session_payloads::FirstSeenAtMs;

fn message(text: BoundedText, display_alias: Option<String>, sender: String) -> Item {
    Item {
        id: "message".parse().expect("id"),
        turn: Some("turn".parse().expect("turn")),
        order: 17.into(),
        first_seen_at_ms: FirstSeenAtMs::try_from(123).expect("time"),
        body: ItemBody::User {
            body: UserBody::Message {
                text,
                sender,
                display_alias,
                body_ref: None,
            },
        },
    }
}

fn size(item: &Item) -> usize {
    serde_json::to_vec(item).expect("encode item").len()
}

#[test]
fn user_message_is_unchanged_through_the_exact_encoded_item_limit() {
    let alias = "a".repeat(300);
    let overhead = size(&message(
        BoundedText::whole(""),
        Some(alias.clone()),
        String::new(),
    ));
    for bytes in [ITEM_LIMIT_BYTES - 1, ITEM_LIMIT_BYTES, ITEM_LIMIT_BYTES + 1] {
        let original = message(
            BoundedText::whole("x".repeat(bytes - overhead)),
            Some(alias.clone()),
            String::new(),
        );
        assert_eq!(size(&original), bytes);
        let bounded = item_within_limit(original.clone());
        assert_eq!(bounded == original, bytes <= ITEM_LIMIT_BYTES);
        assert!(size(&bounded) <= ITEM_LIMIT_BYTES);
    }
}

// Measure escapes independently with the actual JSON encoder.
fn fitting_bytes(chars: impl Iterator<Item = char>, mut budget: usize) -> usize {
    let mut bytes = 0;
    let mut encoded = Vec::new();
    for ch in chars {
        encoded.clear();
        serde_json::to_writer(&mut encoded, &ch).expect("encode character");
        let width = encoded.len() - 2;
        if width > budget {
            break;
        }
        budget -= width;
        bytes += ch.len_utf8();
    }
    bytes
}

fn check_message(original: Item) {
    let bytes = size(&original);
    let bounded = item_within_limit(original.clone());
    assert!(size(&bounded) <= ITEM_LIMIT_BYTES);
    assert_eq!(bounded.id, original.id);
    assert_eq!(bounded.order, original.order);
    assert_eq!(bounded.turn, original.turn);
    assert_eq!(bounded.first_seen_at_ms, original.first_seen_at_ms);
    assert_eq!(item_within_limit(bounded.clone()), bounded);
    if bytes <= ITEM_LIMIT_BYTES {
        assert_eq!(bounded, original);
        return;
    }
    let ItemBody::User {
        body:
            UserBody::Message {
                text,
                display_alias,
                sender,
                ..
            },
    } = original.body
    else {
        panic!("generated user message");
    };
    if sender.len() > ITEM_LIMIT_BYTES {
        assert_eq!(
            bounded.body,
            ItemBody::Session {
                body: SessionBody::OversizedNotice {
                    original_kind: "message".into(),
                    full_bytes: u64::try_from(bytes).expect("full size").into(),
                }
            }
        );
        return;
    }
    let ItemBody::User {
        body:
            UserBody::Message {
                text: kept,
                display_alias: label,
                ..
            },
    } = bounded.body
    else {
        panic!("bounded message should fit");
    };
    let expected_label = display_alias.map(|value| {
        let mut prefix = String::new();
        for ch in value.chars() {
            if prefix.len() + ch.len_utf8() > 256 {
                break;
            }
            prefix.push(ch);
        }
        prefix
    });
    assert_eq!(label, expected_label);
    let raw = text.text();
    if serde_json::to_vec(raw).expect("encode text").len() - 2 <= 320 * 1024 {
        assert_eq!(kept, text);
    } else {
        let start = fitting_bytes(raw.chars(), 256 * 1024);
        let end = fitting_bytes(raw.chars().rev(), 64 * 1024);
        assert_eq!(
            kept.text(),
            [
                raw.get(..start).expect("start"),
                raw.get(raw.len() - end..).expect("end")
            ]
            .concat()
        );
        assert_eq!(
            kept.full_bytes(),
            Some(
                text.full_bytes()
                    .unwrap_or_else(|| u64::try_from(raw.len()).expect("length").into())
            )
        );
    }
}

#[test]
fn any_user_message_fits_preserves_identity_and_is_idempotent() {
    let mut reached = std::collections::BTreeSet::new();
    hegel::Hegel::new(|case: TestCase| {
        let chars = case.draw(gs::text().max_size(32));
        let unit = format!("\u{1f}é{chars}\\\"🦀");
        let repeats =
            case.draw(gs::integers::<usize>().max_value(ITEM_LIMIT_BYTES / unit.len() + 1));
        let prior = case.draw(gs::booleans());
        let text = |raw: String| {
            if prior {
                BoundedText::cut(raw, u64::MAX.into()).expect("preview")
            } else {
                BoundedText::whole(raw)
            }
        };
        let large = unit.repeat(ITEM_LIMIT_BYTES / unit.len() + 1);
        check_message(message(text(unit.repeat(repeats)), None, String::new()));
        check_message(message(
            text(format!("start{large}end")),
            Some(format!("{}🦀{chars}", "a".repeat(255))),
            String::new(),
        ));
        check_message(message(text(chars.clone()), Some(large), String::new()));
        check_message(message(text(chars), None, "s".repeat(ITEM_LIMIT_BYTES + 1)));
        reached.insert(prior);
    })
    .settings(hegel::Settings::new().test_cases(24))
    .run();
    assert_eq!(reached.len(), 2, "whole and previously cut");
}
