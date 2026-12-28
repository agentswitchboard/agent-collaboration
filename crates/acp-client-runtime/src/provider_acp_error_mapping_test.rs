use super::*;
use agent_client_protocol::{Error, util};
use serde_json::json;

/// Made by the library itself where it can be called, and by programs as they answer.
#[test]
fn an_error_that_the_library_can_have_made_is_no_answer_of_the_program() {
    let unreadable = util::json_cast::<_, u32>("no number").unwrap_err();
    assert_eq!(unreadable.code, ErrorCode::ParseError);
    for own in [
        unreadable,
        util::internal_error("response to `session/new` never received: canceled"),
        Error::into_internal_error(std::io::Error::other("the channel closed")),
        Error::internal_error().data(json!({"error":"no JSON","phase":"serialization"})),
    ] {
        assert!(may_be_the_librarys_own(&own), "{own:?}");
    }
    for answered in [
        Error::internal_error(),
        Error::internal_error().data(json!({"details":"No model found."})),
        Error::invalid_request().data(json!({"workspacePath":"/work"})),
        Error::invalid_params().data("a text"),
        Error::new(-32042, "its own code"),
    ] {
        assert!(!may_be_the_librarys_own(&answered), "{answered:?}");
    }
}
