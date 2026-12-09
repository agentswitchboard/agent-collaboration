use super::{EmptyHmacKey, HmacSha512KeyMaterial};
use zeroize::Zeroizing;

#[test]
fn an_empty_hmac_key_is_refused_before_any_host_sees_it() {
    let refused = HmacSha512KeyMaterial::from_secret_bytes(Zeroizing::new(Vec::new()));

    assert_eq!(refused.err(), Some(EmptyHmacKey));
}

#[test]
fn a_one_byte_hmac_key_is_kept_exactly() {
    let material = HmacSha512KeyMaterial::from_secret_bytes(Zeroizing::new(vec![0x4a]))
        .expect("a nonempty key is material");

    assert_eq!(material.expose_secret_bytes(), &[0x4a]);
}
