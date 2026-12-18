use super::{check_token_uids, flags_allowed, requirement};
#[test]
fn peer_requires_both_uids() {
    for (e, r) in [(1, 2), (2, 1), (2, 2), (1, 1)] {
        let result = check_token_uids([0, e, 0, r, 0, 0, 0, 0], 1);
        assert_eq!(result.is_ok(), e == 1 && r == 1);
    }
}
#[test]
fn requires_valid_hardened_signature_and_live_status() {
    assert!(flags_allowed(65536, Some(65537), true));
    for bad in [0, 1, 0x10000, 0x10003, 0x10021, 0x10010001] {
        assert!(!flags_allowed(65536, Some(bad), true));
    }
    assert!(!flags_allowed(65538, Some(65537), true));
}
#[test]
fn rejects_requirement_injection() {
    assert!(requirement("x\" or true or \"x", "974QD84WVC").is_err());
}
