use super::append_answer;

#[test]
fn the_agent_reader_rejects_the_whole_chunk_crossing_the_byte_limit() {
    let mut text = "é".repeat(65535);
    assert_eq!(append_answer(&mut text, "a"), Some(()));
    assert_eq!(text.len(), 131071);
    assert_eq!(append_answer(&mut text, "é"), None);
    assert_eq!(text.len(), 131071);
    assert_eq!(append_answer(&mut text, "b"), Some(()));
    assert_eq!(text.len(), 131072);
    assert_eq!(append_answer(&mut text, "界"), None);
}
