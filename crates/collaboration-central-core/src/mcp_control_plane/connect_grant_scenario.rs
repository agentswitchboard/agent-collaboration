//! Shared wire cases for the native and workerd person sockets. Hosts own
//! signing, transport, time and independent inspection of their SQLite store.
use central_storage::SqlValue;
use serde_json::{Value, json};

const OWNER: &str = "019f0000-0000-7000-8000-00000000d202";
const SPACE: &str = "019f0000-0000-7000-8000-00000000c7a2";
const JTI: &str = "019f0000-0000-7000-8000-00000000c7b1";
const OP: &str = "019f0000-0000-7000-8000-00000000c7b2";
const OTHER: &str = "019f0000-0000-7000-8000-00000000c7b3";

pub const PRIVATE_CONNECTOR: &str = "UPDATE mcp_connector_catalog SET scope_kind='workspace_private', workspace_id='019f0000-0000-7000-8000-00000000c7a2',auth_mode='oauth2_mcp_dcr' WHERE connector_id='019f0000-0000-7000-8000-00000000c7a6'";
pub const REMOVE_MEMBER: &str = "UPDATE workspace_members SET state='removed',removed_at='2030-03-17T17:48:40.000Z',removed_by_person_id=person_id WHERE membership_id='019f0000-0000-7000-8000-00000000c7a5'";

fn start(token: &str, operation: &str) -> Value {
    json!({"operation":"startAccountConnect","operationId":operation,
        "connectorId":"019f0000-0000-7000-8000-00000000c7a6",
        "ownership":{"kind":"personalOwnerOnly","ownerPersonId":OWNER},
        "connectGrantToken":token})
}

fn refused(kind: &str) -> Value {
    json!({"result":"refused","reason":{"kind":kind}})
}

type Rows = Vec<Vec<SqlValue>>;
#[derive(Debug, PartialEq)]
struct Snapshot {
    redemptions: Rows,
    watermarks: Rows,
    accounts: Rows,
    retained: Rows,
    actors: Rows,
}
async fn snapshot(read: &impl AsyncFn(&'static str) -> Rows) -> Snapshot {
    Snapshot {
        redemptions: read("SELECT * FROM mcp_connect_grant_redemptions ORDER BY jti").await,
        watermarks: read("SELECT * FROM mcp_connect_grant_prune_watermark ORDER BY singleton_slot")
            .await,
        accounts: read("SELECT * FROM mcp_connected_accounts ORDER BY account_id").await,
        retained: read("SELECT * FROM runtime_request_log ORDER BY request_id").await,
        actors: read("SELECT * FROM actor_identities ORDER BY actor_id").await,
    }
}

fn with_claim(payload: &Value, key: &str, value: Value) -> Value {
    let mut claims = payload.clone();
    if let Value::Object(fields) = &mut claims {
        fields.insert(key.to_owned(), value);
    }
    claims
}

/// The socket is already admitted. A rotated key is absent from the warm
/// cache and its first refresh fails, then the issuer publishes that key.
pub async fn check_connect_grant(
    now: i64,
    sign: impl Fn(&Value, &Value) -> String,
    mut call: impl AsyncFnMut(Value) -> Value,
    fetches: impl Fn() -> usize,
    read: impl AsyncFn(&'static str) -> Rows,
    advance: impl AsyncFn(u64),
    revoke: impl AsyncFn(),
) {
    let header = json!({"typ":"at+jwt","alg":"EdDSA","kid":"rotated-grant"});
    let payload = json!({"iss":"https://sign-in.example.invalid","aud":"switchboard-mcp-connect",
        "token_profile":"mcp-connect-grant","organization_id":"019f0000-0000-7000-8000-00000000d201",
        "sub":OWNER,"sid":"019f0000-0000-7000-8000-00000000d206","jti":JTI,
        "workspace_id":SPACE,"iat":now,"exp":now+60});
    let portal = json!({"iss":"https://sign-in.example.invalid","aud":"switchboard-mcp-portal",
        "token_profile":"mcp-portal-caller","organization_id":"019f0000-0000-7000-8000-00000000d201",
        "sub":format!("person:{OWNER}"),"caller":{"kind":"person","person_id":OWNER},
        "jti":JTI,"workspace_id":SPACE,"iat":now,"exp":now+300});
    let expired = with_claim(
        &with_claim(&payload, "iat", json!(now - 60)),
        "exp",
        json!(now),
    );
    let bad_header = with_claim(&header, "alg", json!("RS256"));
    let mut invalid = vec![
        sign(&header, &portal),
        sign(&bad_header, &payload),
        sign(&header, &expired),
        "pcv1.sealed".into(),
        "pcv2.sealed".into(),
    ];
    for (name, value) in [
        ("aud", json!("other")),
        ("organization_id", json!(OTHER)),
        ("sub", json!(OTHER)),
        ("exp", json!(now + 59)),
        ("exp", json!(now + 61)),
        ("workspace_id", Value::Null),
    ] {
        let bad = with_claim(&payload, name, value);
        invalid.push(sign(&header, &bad));
    }
    let empty = snapshot(&read).await;
    let before = fetches();
    for token in invalid {
        assert_eq!(
            call(start(&token, OP)).await,
            refused("invalidConnectGrant")
        );
        assert_eq!(fetches(), before);
        assert_eq!(snapshot(&read).await, empty);
    }

    let token = sign(&header, &payload);
    let request = start(&token, OP);
    assert_eq!(
        call(request.clone()).await,
        refused("connectGrantUnavailable")
    );
    assert_eq!(fetches(), before + 1);
    assert_eq!(snapshot(&read).await, empty);
    advance(31).await;
    let wrong = with_claim(&payload, "workspace_id", json!(OTHER));
    assert_eq!(
        call(start(&sign(&header, &wrong), OP)).await,
        refused("invalidConnectGrant")
    );
    assert_eq!(fetches(), before + 2);
    assert_eq!(snapshot(&read).await, empty);
    let prepared = call(request.clone()).await;
    assert_eq!(
        prepared.get("result"),
        Some(&json!("ceremonyPrepared")),
        "{prepared}"
    );
    assert_eq!(
        prepared.pointer("/ceremony/expectedPriorGeneration"),
        Some(&json!(0))
    );
    assert_eq!(
        prepared.pointer("/ceremony/targetGeneration"),
        Some(&json!(1))
    );
    let committed = snapshot(&read).await;
    assert_eq!(committed.redemptions.len(), 1);
    assert_eq!(committed.accounts.len(), 1);
    assert_eq!(committed.retained.len(), empty.retained.len() + 1);
    let rows = read("SELECT r.jti,r.person_id,r.operation_id,r.ceremony_id,a.account_id,CAST(r.expires_at AS TEXT) AS expiry FROM mcp_connect_grant_redemptions r JOIN mcp_connected_accounts a ON a.pending_ceremony_id=r.ceremony_id JOIN runtime_request_log l ON l.request_id=r.operation_id").await;
    let ceremony_id = prepared
        .pointer("/ceremony/ceremonyId")
        .and_then(Value::as_str);
    let account_id = prepared
        .pointer("/ceremony/accountId")
        .and_then(Value::as_str);
    assert!(ceremony_id.is_some() && account_id.is_some());
    assert_eq!(
        rows,
        vec![vec![
            SqlValue::Text(JTI.into()),
            SqlValue::Text(OWNER.into()),
            SqlValue::Text(OP.into()),
            SqlValue::Text(ceremony_id.unwrap_or_default().into()),
            SqlValue::Text(account_id.unwrap_or_default().into()),
            SqlValue::Text((now + 60).to_string())
        ]]
    );
    assert_eq!(
        call(start(&token, OTHER)).await,
        refused("invalidConnectGrant")
    );
    assert_eq!(
        call(start("changed", OP)).await,
        refused("operationConflict")
    );
    assert_eq!(snapshot(&read).await, committed);

    advance(30).await;
    assert_eq!(call(request.clone()).await, prepared);
    assert_eq!(snapshot(&read).await, committed);
    revoke().await;
    assert_eq!(call(request).await, refused("notPermitted"));
    assert_eq!(snapshot(&read).await, committed);
}

/// The old `startAccountConnect` form: everything but `connectGrantToken`.
#[must_use]
pub fn old_start_account_connect(correlation: &str, organization: &str) -> String {
    json!({"kind":"callCentral","correlationId":correlation,
        "request":{"call":"mcpPerson","envelope":{"target":organization,
            "body":{"operation":"startAccountConnect","operationId":OP,
                "connectorId":"019f0000-0000-7000-8000-00000000c7a6",
                "ownership":{"kind":"personalOwnerOnly","ownerPersonId":OWNER}}}}})
    .to_string()
}

/// AGENTS.md: the old form is refused, and the refusal says what to send. The
/// host sends `frame` raw on an admitted `/ws/web` socket and returns the close
/// it observed. No issuer key is fetched and nothing is written.
pub async fn check_old_connect_is_refused_naming_the_grant(
    frame: String,
    send_raw: impl AsyncFnOnce(String) -> (u16, String),
    fetches: impl Fn() -> usize,
    read: impl AsyncFn(&'static str) -> Rows,
) {
    let before = snapshot(&read).await;
    let fetched = fetches();
    assert_eq!(
        send_raw(frame).await,
        (
            1008,
            "startAccountConnect requires connectGrantToken".to_owned()
        )
    );
    assert_eq!(fetches(), fetched);
    assert_eq!(snapshot(&read).await, before);
}
