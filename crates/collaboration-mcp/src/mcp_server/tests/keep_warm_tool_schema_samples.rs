#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use serde_json::{Value, json};

pub(super) fn valid_keep_warm_outputs() -> impl Iterator<Item = (&'static str, Value)> {
    let override_id = "019a0000-0000-7000-8000-000000000091";
    let org_id = "019a0000-0000-7000-8000-000000000092";
    let at = "2026-11-23T02:00:00Z";
    let scope = json!({"kind": "org", "id": org_id});
    let policy = json!({"kind": "enabled", "everyMinutes": 30, "forHours": 6});
    let row = json!({
        "overrideId": override_id,
        "scope": scope,
        "harness": "claude",
        "policy": policy,
        "createdAt": at,
        "updatedAt": at
    });
    let effective = json!({
        "policy": policy,
        "source": {
            "kind": "override",
            "scope": scope,
            "overrideId": override_id
        }
    });
    [
        ("keep_warm_set", json!({"kind": "set", "override": row})),
        (
            "keep_warm_clear",
            json!({"kind": "cleared", "cleared": true}),
        ),
        (
            "keep_warm_list",
            json!({"kind": "listed", "overrides": [row]}),
        ),
        (
            "keep_warm_effective",
            json!({"kind": "effective", "effective": effective}),
        ),
    ]
    .into_iter()
    .map(|(name, answer)| (name, json!({"kind": "returned", "value": answer})))
}
