use super::*;
use serde_json::json;

#[test]
fn only_a_list_or_a_named_call_with_an_id_is_read() {
    for passed_on in [
        json!({ "id": 1, "method": "initialize", "params": {} }),
        json!({ "id": 1, "method": "prompts/list" }),
        json!({ "id": 1, "method": "tools/call", "params": {} }),
        json!({ "id": null, "method": "tools/list" }),
        json!({ "method": "tools/call", "params": { "name": "x" } }),
        json!([{ "id": 1, "method": "tools/list" }]),
    ] {
        assert!(ProgramRequest::read(&passed_on).is_none(), "{passed_on}");
    }
}

#[test]
fn a_call_keeps_everything_but_the_metadata_of_its_own_hop() {
    let request = ProgramRequest::read(&json!({
        "id": "a", "method": "tools/call",
        "params": { "name": "x", "arguments": { "n": 1.50 }, "later": true,
                    "_meta": { "progressToken": 3, "secret": "s" } },
    }))
    .unwrap();

    assert_eq!(
        Value::Object(request.params.clone()),
        json!({ "name": "x", "arguments": { "n": 1.50 }, "later": true })
    );
    assert_eq!(
        request.progress(json!({ "params": { "progressToken": 1, "message": "m" } })),
        Some(json!({ "params": { "progressToken": 3, "message": "m" } }))
    );
}

#[test]
fn a_program_that_asked_for_no_progress_is_told_none() {
    let request = ProgramRequest::read(
        &json!({ "id": 1, "method": "tools/call", "params": { "name": "x" } }),
    )
    .unwrap();
    assert_eq!(request.progress(json!({ "params": {} })), None);
}
