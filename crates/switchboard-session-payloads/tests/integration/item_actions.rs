use switchboard_session_payloads::{
    FileChange, FileChangeKind, FileDiff, LineRange, SearchOver, ToolAction,
};

use super::contract_item_fixtures::{item_scenarios, whole};
use super::target;

item_scenarios! {
    fn file_read_keeps_optional_line_range(examples) {
        examples.check(
            "file-read-range",
            r#"{"kind":"fileRead","path":"notes.txt","lines":{"firstLine":4,"lineCount":2}}"#,
            ToolAction::FileRead {
                path: "notes.txt".into(),
                lines: Some(LineRange::new(4, 2).unwrap()),
            },
        );
        examples.check(
            "file-read-without-range",
            r#"{"kind":"fileRead","path":"notes.txt"}"#,
            ToolAction::FileRead {
                path: "notes.txt".into(),
                lines: None,
            },
        );
    }

    fn search_identifies_each_place_and_fetch_keeps_the_url(examples) {
        for (name, wire, over) in [
            (
                "search-file-names",
                r#"{"kind":"search","query":"router","over":"fileNames"}"#,
                SearchOver::FileNames,
            ),
            (
                "search-file-contents",
                r#"{"kind":"search","query":"router","over":"fileContents"}"#,
                SearchOver::FileContents,
            ),
            (
                "search-web",
                r#"{"kind":"search","query":"router","over":"web"}"#,
                SearchOver::Web,
            ),
        ] {
            examples.check(
                name,
                wire,
                ToolAction::Search {
                    query: "router".into(),
                    over,
                },
            );
        }
        examples.check(
            "fetch",
            r#"{"kind":"fetch","url":"https://example.invalid/notes"}"#,
            ToolAction::Fetch {
                url: "https://example.invalid/notes".into(),
            },
        );
    }

    fn sub_agent_keeps_an_optional_child_session_pair(examples) {
        examples.check("sub-agent-with-child",
            r#"{"kind":"subAgent","description":"Read notes","child":{"machineId":"01890f2e-7b4c-7cc0-98c4-000000000001","sessionId":"native/thread"}}"#,
            ToolAction::SubAgent {
                description: Some("Read notes".into()),
                child: Some(target()),
            },
        );
        examples.check(
            "sub-agent-without-child",
            r#"{"kind":"subAgent"}"#,
            ToolAction::SubAgent {
                description: None,
                child: None,
            },
        );
    }

    fn file_change_keeps_a_unified_patch_and_a_move_source(examples) {
        examples.check("file-patch-and-move",
            r#"{"kind":"fileChange","changes":[{"path":{"text":"notes.txt","cut":false},"change":{"kind":"changed"},"diff":{"kind":"unifiedPatch","patch":"-before\n+after"}},{"path":{"text":"new.txt","cut":false},"change":{"kind":"moved","from":"old.txt"}}]}"#,
            ToolAction::FileChange {
                changes: vec![
                    FileChange {
                        path: whole("notes.txt"),
                        change: FileChangeKind::Changed,
                        diff: Some(FileDiff::UnifiedPatch {
                            patch: "-before\n+after".into(),
                        }),
                    },
                    FileChange {
                        path: whole("new.txt"),
                        change: FileChangeKind::Moved {
                            from: "old.txt".into(),
                        },
                        diff: None,
                    },
                ],
                omitted_changes: None,
            },
        );
    }
}
