#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! One answered result per approval tool, as Central's replies reach a parent session: the
//! last page names `next: null`, and the typed `alreadyDecided { by, at }` and
//! `passedOn { to }` fields stay whole.
use serde_json::{Value, json};

pub(super) fn valid_approval_outputs() -> [(&'static str, Value); 4] {
    [
        (
            "approval_list",
            json!({
                "kind": "returned",
                "value": {
                    "kind": "page",
                    "items": [{
                        "requestId": "019a0000-0000-7000-8000-0000000000b1",
                        "sessionId": "019a0000-0000-7000-8000-0000000000b3",
                        "kind": "providerApproval",
                        "state": {"kind": "waiting"},
                        "raisedAt": "2026-12-05T10:00:00Z",
                        "deadline": "2026-12-05T11:00:00Z"
                    }],
                    "next": null
                }
            }),
        ),
        (
            "approval_read",
            json!({
                "kind": "returned",
                "value": {
                    "kind": "request",
                    "view": {
                        "kind": "providerToolRequest",
                        "requestId": "019a0000-0000-7000-8000-0000000000b1",
                        "sessionId": "019a0000-0000-7000-8000-0000000000b3",
                        "offer": {
                            "title": "Run tests",
                            "tool": "run_command",
                            "kind": "execute",
                            "input": {"kind": "reported", "json": "{\"command\":\"cargo test\"}"},
                            "changes": [],
                            "texts": [],
                            "locations": [],
                            "attachments": [],
                            "options": [{
                                "id": 1,
                                "label": "Allow",
                                "effect": "allow",
                                "lasts": {"kind": "thisRequest"}
                            }]
                        },
                        "state": {"kind": "waiting", "status": "pending"},
                        "window": {
                            "raisedAt": "2026-12-05T10:00:00Z",
                            "deadline": "2026-12-05T11:00:00Z"
                        }
                    }
                }
            }),
        ),
        (
            "approval_decide",
            json!({
                "kind": "returned",
                "value": {
                    "kind": "alreadyDecided",
                    "by": {"kind": "person", "personId": "019a0000-0000-7000-8000-0000000000b2"},
                    "at": "2026-12-05T10:30:00Z"
                }
            }),
        ),
        (
            "approval_pass_on",
            json!({
                "kind": "returned",
                "value": {
                    "kind": "passedOn",
                    "to": {"kind": "session", "sessionId": "019a0000-0000-7000-8000-0000000000b3"}
                }
            }),
        ),
    ]
}
