use super::walks_forward;
use central_link_protocol::person_link_rpc::PersonSessionCursor;

fn cursor(at: &str, id: u8) -> PersonSessionCursor {
    PersonSessionCursor {
        registered_at: at.to_owned().try_into().unwrap(),
        central_session_id: format!("019f0000-0000-7000-8000-0000000000{id:02x}")
            .parse()
            .unwrap(),
    }
}

/// Pages walk newest first, so a continuation that repeats or goes back to a
/// newer session is refused rather than followed forever.
#[test]
fn a_session_cursor_must_move_to_an_older_session() {
    let later = "2030-03-17T17:00:01.000Z";
    let earlier = "2030-03-17T17:00:00.000Z";
    assert!(walks_forward(None, &cursor(later, 9)));
    assert!(walks_forward(Some(&cursor(later, 9)), &cursor(later, 8)));
    assert!(walks_forward(Some(&cursor(later, 1)), &cursor(earlier, 9)));
    assert!(!walks_forward(Some(&cursor(later, 8)), &cursor(later, 8)));
    assert!(!walks_forward(Some(&cursor(earlier, 8)), &cursor(later, 1)));
}
