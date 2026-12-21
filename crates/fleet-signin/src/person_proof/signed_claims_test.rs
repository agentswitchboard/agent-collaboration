use super::ProofClaims;
use crate::person_proof::{sha256_url, sha512_url};
use serde_json::json;

#[test]
fn proof_requires_a_full_intent_digest_while_ath_stays_sha256() {
    let ath = sha256_url(b"access-token");
    let intent = sha512_url(b"canonical-intent");
    assert_eq!(ath.len(), 43);
    assert_eq!(intent.len(), 86);
    let mut claims = json!({
        "jti": "019f0000-0000-7000-8000-00000000d207",
        "htm": "POST",
        "htu": "https://central.example.invalid/workspaces",
        "iat": 1_900_000_000,
        "ath": ath,
        "intent": intent,
    });
    assert!(serde_json::from_value::<ProofClaims>(claims.clone()).is_ok());
    for invalid in [
        sha256_url(b"canonical-intent"),
        format!("{intent}="),
        "B".repeat(86),
    ] {
        claims["intent"] = json!(invalid);
        assert!(serde_json::from_value::<ProofClaims>(claims.clone()).is_err());
    }
}
