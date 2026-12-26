use super::*;
use hegel::generators as gs;
use serde_json::json;

#[hegel::test(test_cases = 200)]
fn events_are_the_same_however_their_bytes_arrive(case: hegel::TestCase) {
    let texts = case.draw(gs::vecs(gs::text().max_size(12)).max_size(5));
    let cuts = case.draw(
        gs::vecs(gs::integers::<usize>().min_value(1).max_value(9))
            .min_size(1)
            .max_size(9),
    );
    let ending = if case.draw(gs::booleans()) {
        "\r\n"
    } else {
        "\n"
    };
    let events: Vec<_> = texts
        .iter()
        .map(|text| json!({ "t": text }).to_string())
        .collect();
    let stream: String = events
        .iter()
        .map(|event| format!(": note{ending}event: message{ending}data: {event}{ending}{ending}"))
        .collect();

    let mut reader = EventReader::default();
    let mut read = Vec::new();
    let mut rest = stream.as_bytes();
    for cut in cuts.iter().cycle() {
        if rest.is_empty() {
            break;
        }
        let (now, later) = rest.split_at((*cut).min(rest.len()));
        read.extend(reader.push(now).unwrap());
        rest = later;
    }

    let read: Vec<_> = read
        .into_iter()
        .map(|event| String::from_utf8(event).unwrap())
        .collect();
    assert_eq!(read, events);
}

#[test]
fn a_message_without_end_is_given_up() {
    let mut reader = EventReader::default();
    let part = vec![b'x'; MESSAGE_LIMIT / 2 + 1];
    assert!(reader.push(&part).is_ok());
    assert_eq!(reader.push(&part), Err(MessageTooLarge));
}

#[test]
fn only_the_response_to_this_request_ends_it() {
    let id = json!(1);
    let read = |message: Value| classify(message.to_string().as_bytes(), &id);
    let response = json!({ "jsonrpc": "2.0", "id": 1, "result": {} });
    assert_eq!(
        read(response.clone()),
        PortalMessage::Response(response.as_object().unwrap().clone())
    );
    let refused = json!({ "code": -32014, "message": "no" });
    for id in [json!(1), json!(null)] {
        assert_eq!(
            read(json!({ "jsonrpc": "2.0", "id": id, "error": refused })),
            PortalMessage::CallerRefused
        );
    }
    for other in [
        json!({ "jsonrpc": "2.0", "id": 2, "result": {} }),
        json!({ "jsonrpc": "2.0", "id": null, "result": {} }),
        json!({ "jsonrpc": "2.0", "id": 1 }),
        json!({ "id": 1, "result": {} }),
        json!({ "jsonrpc": "2.0", "method": "notifications/message" }),
        json!([]),
    ] {
        assert_eq!(read(other.clone()), PortalMessage::Other, "{other}");
    }
}
