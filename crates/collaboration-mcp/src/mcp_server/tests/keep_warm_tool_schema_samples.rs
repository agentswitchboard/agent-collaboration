#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
use serde_json::{Value, json};

pub(super) fn valid_keep_warm_outputs() -> [(&'static str, Value); 5] {
    let override_row = json!({
        "overrideId": "019a0000-0000-7000-8000-0000000000a1",
        "scope": {"kind": "org", "id": "019a0000-0000-7000-8000-0000000000a2"},
        "harness": "claude",
        "policy": {"kind": "enabled", "everyMinutes": 45, "forHours": 6},
        "createdAt": "2026-12-03T12:00:00Z",
        "updatedAt": "2026-12-03T12:00:00Z"
    });
    [
        (
            "keep_warm_set",
            json!({
                "kind": "returned",
                "value": {
                    "override": override_row
                }
            }),
        ),
        (
            "keep_warm_clear",
            json!({
                "kind": "returned",
                "value": {
                    "cleared": true
                }
            }),
        ),
        (
            "keep_warm_list",
            json!({
                "kind": "returned",
                "value": {
                    "overrides": [override_row]
                }
            }),
        ),
        (
            "keep_warm_effective",
            json!({
                "kind": "returned",
                "value": {
                    "effective": {
                        "subject": {
                            "organizationId": "019a0000-0000-7000-8000-0000000000a2",
                            "workspaceId": "019a0000-0000-7000-8000-0000000000a3",
                            "machineId": "019a0000-0000-7000-8000-0000000000a4",
                            "sessionId": "019a0000-0000-7000-8000-0000000000a5",
                            "harness": "claude"
                        },
                        "policy": {"kind": "enabled", "everyMinutes": 55, "forHours": 4},
                        "source": {"kind": "compiledDefault"},
                        "sessionToggleEnabled": true
                    }
                }
            }),
        ),
        (
            "keep_warm_toggle",
            json!({
                "kind": "returned",
                "value": {
                    "sessionId": "019a0000-0000-7000-8000-0000000000a5",
                    "enabled": false,
                    "effective": {
                        "subject": {
                            "organizationId": "019a0000-0000-7000-8000-0000000000a2",
                            "workspaceId": "019a0000-0000-7000-8000-0000000000a3",
                            "machineId": "019a0000-0000-7000-8000-0000000000a4",
                            "sessionId": "019a0000-0000-7000-8000-0000000000a5",
                            "harness": "cursor",
                            "model": "gpt-5"
                        },
                        "policy": {"kind": "disabled"},
                        "source": {
                            "kind": "sessionToggleOff",
                            "inheritedEveryMinutes": 20,
                            "inheritedForHours": 2
                        },
                        "sessionToggleEnabled": false
                    }
                }
            }),
        ),
    ]
}
