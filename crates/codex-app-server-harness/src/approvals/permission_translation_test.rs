use super::*;
use approval_request_protocol::{DecidedBy, HolderEnding};
use switchboard_approval_ports::{ProviderAskEnding, ProviderAskOffer, ReplyKind};
const COMMAND: &str = "item/commandExecution/requestApproval";
const TOOL: &str = "mcpServer/elicitation/request";
const FILE: &str = "item/fileChange/requestApproval";
const PERMISSIONS: &str = "item/permissions/requestApproval";

fn decide(table: NativeAnswerTable, ordinal: u8) -> Option<Value> {
    (table.encode)(ReplyKind::CentralEnding(
        ProviderAskEnding::ProviderApproval {
            ending: HolderEnding::Decided {
                answer: OfferedOptionId::new(ordinal).unwrap(),
                by: DecidedBy::Person {
                    person_id: "01900000-0000-7000-8000-000000000001".parse().unwrap(),
                },
            },
        },
    ))
}
#[test]
fn commands_and_stdin_keep_offered_order_without_policy_changes() {
    for kind in ["command", "writeStdin"] {
        let params = json!({"kind":kind,"command":"echo","cwd":"/fixture","availableDecisions":["decline","accept","accept","acceptForSession","cancel",{"amend":{}}]});
        for (n, expected) in [(1, "decline"), (2, "accept"), (3, "acceptForSession")] {
            let table = translate(COMMAND, &params, &[]).unwrap();
            let ProviderAskOffer::ProviderApproval { offer } = &table.offer else {
                panic!("wrong kind")
            };
            assert_eq!(
                offer.title().as_str(),
                if kind == "writeStdin" {
                    "Write to command input"
                } else {
                    "Execute command"
                }
            );
            assert_eq!(decide(table, n), Some(json!({"decision":expected})));
        }
        assert!(decide(translate(COMMAND, &params, &[]).unwrap(), 4).is_none());
    }
}
#[test]
fn patches_list_files_before_clipped_diffs() {
    let files = serde_json::from_value::<Vec<FileChange>>(json!([
 {"path":"a","kind":{"type":"add"},"diff":"é".repeat(DESCRIPTION_MAX_CHARACTERS+1)},
 {"path":"b","kind":{"type":"delete"},"diff":"-b"},
 {"path":"c","kind":{"type":"update","move_path":"d"},"diff":"x"},
 {"path":"e","kind":{"type":"update"},"diff":"y"}]))
    .unwrap();
    let (display, subject) = file_change_display(&json!({}), &files);
    assert_eq!(subject, "a and 3 more");
    assert!(display.starts_with("a added\nb deleted\nc moved to d\ne changed"));
    let clipped = clip(display, DESCRIPTION_MAX_CHARACTERS);
    assert_eq!(clipped.chars().count(), DESCRIPTION_MAX_CHARACTERS);
    assert!(clipped.ends_with('…'));
    assert_eq!(
        decide(translate(FILE, &json!({}), &[]).unwrap(), 3),
        Some(json!({"decision":"decline"}))
    );
    assert_eq!(file_change_display(&json!({}), &files[..1]).1, "a");
    assert!(
        file_change_display(&json!({}), &[])
            .0
            .contains("did not say")
    );
}
#[test]
fn permissions_and_mcp_persistence_only_return_the_presented_grant() {
    let requested = json!({"network":{"enabled":true}});
    for (n, permissions, scope) in [
        (1, requested.clone(), "turn"),
        (2, requested.clone(), "session"),
        (3, json!({}), "turn"),
    ] {
        assert_eq!(
            decide(
                translate(PERMISSIONS, &json!({"permissions":requested}), &[]).unwrap(),
                n
            ),
            Some(json!({"permissions":permissions,"scope":scope}))
        );
    }
    for persist in [json!("session"), json!(["session"]), json!(null)] {
        let params = json!({"mode":"form","serverName":"demo","message":"run","_meta":{"codex_approval_kind":"mcp_tool_call","tool_name":"message_send","tool_params":{"n":1},"persist":persist}});
        assert_eq!(
            decide(translate(TOOL, &params, &[]).unwrap(), 1),
            Some(json!({"action":"accept"}))
        );
        if !persist.is_null() {
            assert_eq!(
                decide(translate(TOOL, &params, &[]).unwrap(), 2),
                Some(json!({"action":"accept","_meta":{"persist":"session"}}))
            )
        }
        assert_eq!(
            decide(
                translate(TOOL, &params, &[]).unwrap(),
                if persist.is_null() { 2 } else { 3 }
            ),
            Some(json!({"action":"decline"}))
        );
    }
}
#[test]
fn unsafe_or_unrepresentable_offers_have_no_table() {
    for (method, params) in [
        (COMMAND, json!({"kind":"humanCommand"})),
        (COMMAND, json!({"availableDecisions":true})),
        (COMMAND, json!({"availableDecisions":["acceptForSession"]})),
        (PERMISSIONS, json!({"permissions":null})),
        ("unknown", json!({})),
        (TOOL, json!({"mode":"url"})),
        (
            TOOL,
            json!({"mode":"form","_meta":{"codex_approval_kind":"other"}}),
        ),
        (
            TOOL,
            json!({"mode":"form","_meta":{"codex_approval_kind":"mcp_tool_call"}}),
        ),
        (
            TOOL,
            json!({"mode":"form","serverName":"demo","_meta":{"codex_approval_kind":"mcp_tool_call"}}),
        ),
        (TOOL, json!({"mode":"form"})),
        ("item/tool/requestUserInput", json!({"questions":[]})),
    ] {
        assert!(
            translate(method, &params, &[]).is_err(),
            "{method} {params}"
        );
    }
}
