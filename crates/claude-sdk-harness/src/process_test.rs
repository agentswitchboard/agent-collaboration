use super::*;

#[tokio::test]
async fn stderr_bounds_a_whole_line_then_reports_the_next_line_and_eof_tail() {
    let input = format!(
        "{}\nsecond\r\nAuthorization: Bearer canary\nlast",
        "x".repeat(32768)
    );
    let mut lines = vec![];
    read_stderr(input.as_bytes(), |line| lines.push(line)).await;
    assert_eq!(
        lines,
        [
            "x".repeat(2048),
            "second".into(),
            "[sensitive diagnostic withheld]".into(),
            "last".into(),
        ]
    );
}

#[test]
fn bridge_failure_keeps_a_bounded_single_line_reason() {
    let frame = serde_json::json!({
        "code":"session_not_found",
        "message":"  No conversation found\nfor\u{0000} this session   ",
    });
    let failure: crate::protocol::Failure = serde_json::from_value(frame).unwrap();
    let Error::SessionNotFound(reason) = failure.into_error() else {
        panic!("missing transcript was not classified")
    };
    assert_eq!(reason, "No conversation found for this session");
    assert_eq!(sanitized_detail(&"€".repeat(1024), 512).len(), 510);
}
