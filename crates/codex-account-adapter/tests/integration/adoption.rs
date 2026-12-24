use super::{fixture_root, profile};
use codex_account_adapter::{
    AuthAdoptionOutcome as Outcome, CodexAdapterError as Error, CodexRpcTransport,
    read_auth_file_fingerprint, verify_auth_reload_adoption,
    wire::{CentralProfileSnapshot, CodexWireNotification},
};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
};
use vendor_protocol::codex::PlanType;

fn auth_document(account: &str, token: &str) -> String {
    json!({"auth_mode":"chatgpt","tokens":{"account_id":account,"access_token":token}}).to_string()
}

struct Reload {
    path: PathBuf,
    account: Option<&'static str>,
    cached: Option<&'static str>,
    rotation: Option<&'static str>,
    calls: usize,
}

impl CodexRpcTransport for Reload {
    async fn request(&mut self, method: &str, params: Value) -> Result<Value, Error> {
        self.calls += 1;
        match method {
            "account/read" => {
                assert_eq!(params, json!({"refreshToken":true}));
                Ok(
                    json!({"requiresOpenaiAuth":true,"account":self.account.map(|_|json!({"type":"chatgpt","email":null,"planType":"plus"})),
 "workspaceRouting":self.account.map(|id|json!({"chatgptAccountId":id,"backendOrigin":"https://example.invalid","accountRoutingOverride":"NO_CONSTRAINT"}))}),
                )
            }
            "getAuthStatus" => {
                assert_eq!(params, json!({"includeToken":true,"refreshToken":false}));
                if let Some(id) = self.rotation {
                    fs::write(&self.path, auth_document(id, "rotated")).unwrap();
                }
                Ok(json!({"authToken":self.cached}))
            }
            _ => panic!("unexpected method"),
        }
    }
    async fn next_notification(&mut self) -> Result<Option<CodexWireNotification>, Error> {
        Ok(None)
    }
}

#[tokio::test]
async fn adoption_requires_a_matching_cached_token_after_rotation() {
    let (_guard, root) = fixture_root();
    let path = root.join("auth.json");
    for (account, cached, rotation, expected, calls) in [
        (None, None, None, Some(Outcome::RefusedFirstLogin), 1),
        (
            Some("other"),
            Some("original"),
            None,
            Some(Outcome::PrincipalMismatch),
            1,
        ),
        (Some("workspace"), None, None, None, 2),
        (Some("workspace"), Some("stale"), None, None, 2),
        (
            Some("workspace"),
            Some("original"),
            None,
            Some(Outcome::Adopted),
            2,
        ),
        (
            Some("workspace"),
            Some("original"),
            Some("workspace"),
            None,
            2,
        ),
        (
            Some("workspace"),
            Some("rotated"),
            Some("workspace"),
            Some(Outcome::Adopted),
            2,
        ),
        (
            Some("workspace"),
            Some("rotated"),
            Some("other"),
            Some(Outcome::PrincipalMismatch),
            2,
        ),
    ] {
        fs::write(&path, auth_document("workspace", "original")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let mut rpc = Reload {
            path: path.clone(),
            account,
            cached,
            rotation,
            calls: 0,
        };
        let result = verify_auth_reload_adoption(&path, &mut rpc, Some("workspace")).await;
        match expected {
            Some(outcome) => assert_eq!(result.unwrap(), outcome),
            None => assert!(matches!(result, Err(Error::AdoptionFailed { .. }))),
        }
        assert_eq!(rpc.calls, calls);
        if rotation.is_none() {
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                auth_document("workspace", "original")
            );
        }
    }
}

#[test]
fn fingerprint_refuses_links_invalid_and_oversized_input_and_redacts_debug() {
    let (_guard, root) = fixture_root();
    let path = root.join("auth.json");
    let link = root.join("link");
    fs::write(&path, auth_document("workspace", "sensitive-fixture")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        format!("{:?}", read_auth_file_fingerprint(&path).unwrap()),
        "AuthFileFingerprint([redacted])"
    );
    symlink("auth.json", &link).unwrap();
    assert!(read_auth_file_fingerprint(&link).is_err());
    fs::hard_link(&path, root.join("second")).unwrap();
    assert!(read_auth_file_fingerprint(&path).is_err());
    let other = root.join("auth2.json");
    for bad in [
        "{".to_owned(),
        auth_document("a", ""),
        auth_document("a", "b").replace("chatgpt", "apikey"),
        auth_document("a", &"x".repeat(1024 * 1024)),
    ] {
        fs::write(&other, bad).unwrap();
        fs::set_permissions(&other, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(read_auth_file_fingerprint(&other).is_err());
    }
}

#[test]
fn central_snapshot_serializes_only_non_secret_fields() {
    let p = profile(1);
    let slot = p.principal_slot_id.unwrap();
    let snapshot = CentralProfileSnapshot::chatgpt(p.profile_id, slot, PlanType::Plus);
    assert_eq!(
        serde_json::to_value(snapshot).unwrap(),
        json!({"profile_id":p.profile_id,"harness":"Codex","principal_slot_id":slot,"auth_mode":"chatgpt","plan_type":"plus"})
    );
}
