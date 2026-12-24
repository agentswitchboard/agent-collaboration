use super::{decode_pin, valid_pin};
use crate::SessionStoreError::InvalidRecord;

#[test]
fn only_canonical_v7_pins_decode() {
    let canonical = "019abcde-f001-7a23-8b45-6789abcdef21";
    let pin = canonical.parse().unwrap();
    assert!(valid_pin(pin));
    assert_eq!(decode_pin(Some(canonical.to_owned())), Ok(Some(pin)));
    assert_eq!(decode_pin(None), Ok(None));
    assert!(!valid_pin(uuid::Uuid::nil()));
    for raw in [
        canonical.to_uppercase(),
        canonical.replace("-7a", "-4a"),
        canonical.replace("-8b", "-7b"),
        String::new(),
    ] {
        assert_eq!(decode_pin(Some(raw)), Err(InvalidRecord));
    }
}
