use super::{DpopKey, ProofRequest, sha256_base64url};
use crate::FleetCredentialError;
use aws_lc_rs::signature::{KeyPair, ML_DSA_65, UnparsedPublicKey};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use router_clock::ManualClock;
use serde_json::{Value, json};
use url::Url;

const V14_SEED: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc";
const TEST_TOKEN_HASH: &str = "TF3Jt3CJBfd_Xl0WMWtd-0JeaMsybc1VqGDpCncHAx4";

#[test]
fn akp_thumbprint_matches_sign_in_v14_case_one() {
    assert_eq!(URL_SAFE_NO_PAD.encode([0x07u8; 32]), V14_SEED);
    let key = DpopKey::import(V14_SEED).unwrap();
    let public = key.signing.public_key().as_ref();
    assert_eq!(public.len(), 1_952);
    assert_eq!(key.public.pub_key.len(), 2_603);
    assert_eq!(key.public.pub_key, URL_SAFE_NO_PAD.encode(public));
    assert_eq!(key.public.alg, "ML-DSA-65");
    assert_eq!(key.public.kty, "AKP");
    assert_eq!(
        key.thumbprint().unwrap(),
        "e6Z96eT_vmFBoPYfx8wJ1B6r6stkERsYhS4iadvZec4"
    );
    assert_eq!(sha256_base64url(b"test-token"), TEST_TOKEN_HASH);
}

#[test]
fn only_canonical_ml_dsa_65_seeds_can_be_imported() {
    // Public PKCS#8 fixture with scalar one and the P-256 generator as its public point.
    let legacy = concat!(
        "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAGhRANCAARrF9Hy4SxCR_i85uVjpEDydwN9gS3r",
        "M6D0oTlF2JjClk_jQuL-Gn-bjufrSnwPnhYrzjNXazFezsu2QGg3v1H1"
    );
    for invalid in [
        legacy.to_owned(),
        URL_SAFE_NO_PAD.encode([7; 31]),
        URL_SAFE_NO_PAD.encode([7; 33]),
        format!("{V14_SEED}="),
        format!("{V14_SEED} "),
        format!("{}d", V14_SEED.strip_suffix('c').unwrap()),
    ] {
        assert!(matches!(
            DpopKey::import(&invalid),
            Err(FleetCredentialError::InvalidStoredCredential)
        ));
    }
}

#[test]
fn proofs_sign_the_akp_header_and_bind_only_mint_requests_to_an_access_token() {
    let clock = ManualClock::new(chrono::DateTime::from_timestamp(1_900_000_000, 0).unwrap());
    let key = DpopKey::import(V14_SEED).unwrap();
    let public = key.signing.public_key().as_ref();
    for (request, path, ath) in [
        (ProofRequest::TokenEndpoint, "token", None),
        (
            ProofRequest::CliWsToken {
                access_token: "test-token",
            },
            "cli-ws-token",
            Some(TEST_TOKEN_HASH),
        ),
    ] {
        let url = Url::parse(&format!("https://signin.example.invalid/{path}")).unwrap();
        let proof = key.proof(request, &url, &clock).unwrap();
        assert!(proof.is_sensitive());
        let text = proof.to_str().unwrap();
        assert!(text.len() <= 12_288);
        assert_eq!(text.split('.').count(), 3);
        let (input, signature) = text.rsplit_once('.').unwrap();
        let (header, claims) = input.split_once('.').unwrap();
        let decode =
            |part| serde_json::from_slice::<Value>(&URL_SAFE_NO_PAD.decode(part).unwrap()).unwrap();
        assert_eq!(
            decode(header),
            json!({
                "typ":"dpop+jwt","alg":"ML-DSA-65",
                "jwk":{"alg":"ML-DSA-65","kty":"AKP","pub":URL_SAFE_NO_PAD.encode(public)}
            })
        );
        let claims = decode(claims);
        assert_eq!(claims["htm"], "POST");
        assert_eq!(claims["htu"], url.as_str());
        assert_eq!(claims["iat"], 1_900_000_000);
        let jti = uuid::Uuid::parse_str(claims["jti"].as_str().unwrap()).unwrap();
        assert_eq!(jti.get_version_num(), 7);
        assert_eq!(claims.get("ath"), ath.map(Value::from).as_ref());
        let signature = URL_SAFE_NO_PAD.decode(signature).unwrap();
        assert_eq!(signature.len(), 3_309);
        UnparsedPublicKey::new(&ML_DSA_65, public)
            .verify(input.as_bytes(), &signature)
            .unwrap();
    }
    let oversized = Url::parse(&format!(
        "https://signin.example.invalid/{}",
        "x".repeat(12_288)
    ))
    .unwrap();
    assert!(matches!(
        key.proof(ProofRequest::TokenEndpoint, &oversized, &clock),
        Err(FleetCredentialError::Proof)
    ));
}
