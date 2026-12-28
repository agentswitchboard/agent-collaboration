//! The published examples for each read-call root, built from the Rust types. The literal
//! tests beside this file check the same shapes against JSON written by hand.

use serde_json::{Value, json};
use switchboard_session_calls::{
    AuthorityWaitingList, AuthorizedSessionEnding, FollowEnd, FollowFrame, FollowRequest,
    FollowStart, FrameOrdinal, HitMatch, InspectBody, InspectRequest, InspectResponse,
    LoadResponse, MachineReadEnding, ObservedWait, ObservedWaitRequest, PageBody, PageEdge,
    PageRequest, PageResponse, PageSelector, ReadContractVersion, SearchBody, SearchHit,
    SearchHitRef, SearchMatchedField, SearchNext, SearchRequest, SearchResponse, SearchSelector,
    SessionPosition, SessionReadEnding, SessionReadiness, SessionTargetError, StartAgainReason,
    UnavailableReason, WaitingApprovalsBody, WaitingApprovalsRequest, WaitingApprovalsResponse,
    WaitingPromptState, WaitingPromptSummary,
};
use switchboard_session_payloads::{Item, LoadBody, LoadState, SessionEventRecord};

use super::{HISTORY_ID, MACHINE_ID, PIN_ID, RUN_ID, address};

const RESULT_ID: &str = "01890f2e-7b4c-7cc0-98c4-000000000006";
const OPERATION_ID: &str = "01890f2e-7b4c-7cc0-98c4-000000000002";
const APPROVAL_ID: &str = "01890f2e-7b4c-7cc0-98c4-000000000007";
const ITEM: &str = r#"{"id":"item-a","turn":"turn-a","order":"7","firstSeenAtMs":1700000000000,"body":{"kind":"user","body":{"kind":"message","sender":"","text":{"cut":false,"text":"deploy failed"}}}}"#;

/// One published root: its name and its accepted examples, each written by the Rust type.
pub(super) struct RootExamples {
    pub root: &'static str,
    pub examples: Vec<(&'static str, Value)>,
}

/// A refused input. The published schema refuses it too, unless `schema_exception` names the
/// manifest's validator limitation that a plain JSON Schema validator cannot express.
pub(super) struct RootRefusal {
    pub root: &'static str,
    pub name: &'static str,
    pub input: Value,
    pub schema_exception: Option<&'static str>,
    pub path: &'static str,
    pub reason: &'static str,
}

/// The manifest rule for a page whose item places do not strictly increase.
pub(super) const PAGE_ITEM_PLACES_EXCEPTION: &str = "page-item-places-increase";
/// The manifest rule for an empty page with an edge that has more (R53).
pub(super) const EMPTY_PAGE_EDGES_EXCEPTION: &str = "empty-page-edges-exhausted";

fn item() -> Item {
    serde_json::from_str(ITEM).unwrap()
}

fn saved(event: u64) -> SessionPosition {
    SessionPosition::SavedHistory {
        history_id: HISTORY_ID.parse().unwrap(),
        event: event.into(),
    }
}

fn hit() -> SearchHitRef {
    SearchHitRef {
        history_id: HISTORY_ID.parse().unwrap(),
        item_id: "item-a".parse().unwrap(),
        place: 7.into(),
        revision: 40.into(),
    }
}

fn ordinal(value: u64) -> FrameOrdinal {
    FrameOrdinal::try_from(value).unwrap()
}

fn refused<Body>() -> switchboard_session_calls::SessionCallResponse<Body> {
    switchboard_session_calls::SessionCallResponse::Ending {
        ending: SessionReadEnding::Refused,
    }
}

fn examples<T: serde::Serialize>(rows: Vec<(&'static str, T)>) -> Vec<(&'static str, Value)> {
    rows.into_iter()
        .map(|(name, value)| (name, serde_json::to_value(value).unwrap()))
        .collect()
}

pub(super) fn inspect_examples() -> [RootExamples; 2] {
    let request = InspectRequest {
        address: address(),
        read_version: ReadContractVersion::SERVED,
    };
    let live = InspectResponse::Ok {
        address: address(),
        unreadable_waiting: None,
        waiting_prompts: Vec::new(),
        body: InspectBody {
            readiness: SessionReadiness::Live {
                history_id: HISTORY_ID.parse().unwrap(),
                saved_head: 41.into(),
                router_run_id: RUN_ID.parse().unwrap(),
            },
        },
    };
    let live_with_waiting = InspectResponse::Ok {
        address: address(),
        unreadable_waiting: None,
        waiting_prompts: vec![WaitingPromptSummary {
            reason: None,
            request_id: "01890f2e-7b4c-7cc0-98c4-000000000009".parse().unwrap(),
            version: 1.try_into().unwrap(),
            order: 1.try_into().unwrap(),
            state: WaitingPromptState::Queued,
            preview: switchboard_session_payloads::BoundedText::whole("run the tests next"),
            display_alias: Some("row-7".into()),
        }],
        body: InspectBody {
            readiness: SessionReadiness::Live {
                history_id: HISTORY_ID.parse().unwrap(),
                saved_head: 41.into(),
                router_run_id: RUN_ID.parse().unwrap(),
            },
        },
    };
    let saved_not_loaded = InspectResponse::Ok {
        address: address(),
        unreadable_waiting: None,
        waiting_prompts: Vec::new(),
        body: InspectBody {
            readiness: SessionReadiness::SavedNotLoaded {
                history_id: HISTORY_ID.parse().unwrap(),
                saved_head: 41.into(),
            },
        },
    };
    let moved = InspectResponse::Ending {
        ending: SessionReadEnding::Authorized {
            ending: AuthorizedSessionEnding::StartAgain {
                address: address(),
                reason: StartAgainReason::AttachmentChanged,
            },
        },
    };
    let pre_target = InspectResponse::PreTargetEnding {
        ending: MachineReadEnding::Unavailable {
            machine_id: MACHINE_ID.parse().unwrap(),
            reason: UnavailableReason::AuthorityUnavailable,
        },
    };
    [
        RootExamples {
            root: "InspectRequest",
            examples: examples(vec![("inspect", request)]),
        },
        RootExamples {
            root: "InspectResponse",
            examples: examples(vec![
                ("live", live),
                ("live-with-waiting-prompt", live_with_waiting),
                ("saved-not-loaded", saved_not_loaded),
                ("attachment-changed", moved),
                ("refused", refused()),
                ("pre-target-unavailable", pre_target),
            ]),
        },
    ]
}

pub(super) fn page_examples() -> [RootExamples; 2] {
    let request = |selector| PageRequest {
        address: address(),
        selector,
        limit: 64.try_into().unwrap(),
        max_bytes: 524_288.try_into().unwrap(),
        read_version: ReadContractVersion::SERVED,
    };
    let page = PageBody {
        pin_id: PIN_ID.parse().unwrap(),
        history_id: HISTORY_ID.parse().unwrap(),
        as_of: 41.into(),
        open_turn_id: Some("turn-a".parse().unwrap()),
        items: vec![item()],
        older: PageEdge::More { from: 7.into() },
        newer: PageEdge::Exhausted,
        hit: None,
    };
    let around = PageBody {
        open_turn_id: None,
        hit: Some(HitMatch::Changed),
        newer: PageEdge::More { from: 7.into() },
        ..page.clone()
    };
    [
        RootExamples {
            root: "PageRequest",
            examples: examples(vec![
                ("newest", request(PageSelector::Newest)),
                (
                    "older-than",
                    request(PageSelector::OlderThan {
                        pin_id: PIN_ID.parse().unwrap(),
                        before: 7.into(),
                    }),
                ),
                (
                    "newer-than",
                    request(PageSelector::NewerThan {
                        pin_id: PIN_ID.parse().unwrap(),
                        after: 7.into(),
                    }),
                ),
                (
                    "around-hit",
                    request(PageSelector::Around { target: hit() }),
                ),
            ]),
        },
        RootExamples {
            root: "PageResponse",
            examples: examples(vec![
                (
                    "newest-page",
                    PageResponse::Ok {
                        address: address(),
                        unreadable_waiting: None,
                        waiting_prompts: Vec::new(),
                        body: page,
                    },
                ),
                (
                    "around-changed-hit",
                    PageResponse::Ok {
                        address: address(),
                        unreadable_waiting: None,
                        waiting_prompts: Vec::new(),
                        body: around,
                    },
                ),
                (
                    "item-too-large",
                    PageResponse::TargetError {
                        address: address(),
                        error: SessionTargetError::ItemTooLarge {
                            needed_bytes: 600_000.try_into().unwrap(),
                        },
                    },
                ),
                (
                    "hit-expired",
                    PageResponse::TargetError {
                        address: address(),
                        error: SessionTargetError::HitExpired,
                    },
                ),
                (
                    "pin-expired",
                    PageResponse::Ending {
                        ending: SessionReadEnding::Authorized {
                            ending: AuthorizedSessionEnding::StartAgain {
                                address: address(),
                                reason: StartAgainReason::PinExpired,
                            },
                        },
                    },
                ),
                ("refused", refused()),
            ]),
        },
    ]
}

pub(super) fn follow_examples() -> [RootExamples; 3] {
    let request = |start| FollowRequest {
        address: address(),
        start,
        max_bytes: 1_048_576.try_into().unwrap(),
        read_version: ReadContractVersion::SERVED,
    };
    let record: SessionEventRecord = serde_json::from_value(json!({
        "formatVersion": 1,
        "encoding": "plainJson",
        "requestId": "",
        "payload": {"kind": "item", "item": serde_json::from_str::<Value>(ITEM).unwrap()},
    }))
    .unwrap();
    let event = |number, payload| FollowFrame::Event {
        ordinal: ordinal(number - 41),
        position: saved(number),
        record: SessionEventRecord {
            payload,
            ..record.clone()
        },
    };
    use switchboard_session_payloads::{SessionEventPayload, TurnState};
    let ended_success = FollowEnd::Ended {
        ending: AuthorizedSessionEnding::Success { address: address() },
        last_position: None,
    };
    let ended_replaced = FollowEnd::Ended {
        ending: AuthorizedSessionEnding::StartAgain {
            address: address(),
            reason: StartAgainReason::HistoryReplaced,
        },
        last_position: Some(saved(42)),
    };
    let cancelled = FollowEnd::Ended {
        ending: AuthorizedSessionEnding::CancelledOrTimedOut { address: address() },
        last_position: Some(SessionPosition::InMemoryRun {
            router_run_id: RUN_ID.parse().unwrap(),
            event: 9_007_199_254_740_993.into(),
        }),
    };
    [
        RootExamples {
            root: "FollowRequest",
            examples: examples(vec![
                (
                    "after-page",
                    request(FollowStart::AfterPage {
                        history_id: HISTORY_ID.parse().unwrap(),
                        as_of: 41.into(),
                    }),
                ),
                (
                    "after-saved-position",
                    request(FollowStart::AfterPosition {
                        position: saved(42),
                    }),
                ),
                (
                    "baseline-as-of",
                    request(FollowStart::BaselineAsOf {
                        as_of: Some(41.into()),
                    }),
                ),
                (
                    "baseline-at-saved-head",
                    request(FollowStart::BaselineAsOf { as_of: None }),
                ),
            ]),
        },
        RootExamples {
            root: "FollowFrame",
            examples: examples(vec![
                (
                    "saved-event",
                    FollowFrame::Event {
                        ordinal: ordinal(1),
                        position: saved(42),
                        record: record.clone(),
                    },
                ),
                (
                    "approvals-changed",
                    event(
                        43,
                        SessionEventPayload::ApprovalsChanged {
                            turn_id: Some("turn-a".parse().unwrap()),
                        },
                    ),
                ),
                (
                    "turn-ended",
                    event(
                        44,
                        SessionEventPayload::TurnChanged {
                            turn_id: "turn-a".parse().unwrap(),
                            state: TurnState::Ended,
                            outcome: None,
                        },
                    ),
                ),
                (
                    "baseline",
                    FollowFrame::Baseline {
                        ordinal: ordinal(1),
                        history_id: HISTORY_ID.parse().unwrap(),
                        as_of: 41.into(),
                        open_turn_id: Some("turn-a".parse().unwrap()),
                        items: vec![item()],
                    },
                ),
                (
                    "open-text",
                    FollowFrame::OpenText {
                        ordinal: ordinal(2),
                        item_id: "item-b".parse().unwrap(),
                        part_id: "part-1".parse().unwrap(),
                        part_revision: 3,
                        text: serde_json::from_value(json!({"cut": false, "text": "Hel"})).unwrap(),
                    },
                ),
                (
                    "text-addition",
                    FollowFrame::TextAddition {
                        ordinal: ordinal(3),
                        item_id: "item-b".parse().unwrap(),
                        part_id: "part-1".parse().unwrap(),
                        part_revision: 3,
                        from_byte: 3,
                        text: "lo".to_owned(),
                    },
                ),
                (
                    "end",
                    FollowFrame::End {
                        ordinal: ordinal(4),
                        end: ended_success.clone(),
                    },
                ),
            ]),
        },
        RootExamples {
            root: "FollowEnd",
            examples: examples(vec![
                ("ended-success-without-position", ended_success),
                ("ended-history-replaced", ended_replaced),
                ("ended-cancelled-in-memory-position-above-2-53", cancelled),
                ("refused", FollowEnd::Refused),
            ]),
        },
    ]
}

pub(super) fn search_examples() -> [RootExamples; 2] {
    let request = |selector| SearchRequest {
        machine_id: MACHINE_ID.parse().unwrap(),
        selector,
        limit: 50.try_into().unwrap(),
        read_version: ReadContractVersion::SERVED,
    };
    let body = SearchBody {
        result_id: RESULT_ID.parse().unwrap(),
        hits: vec![SearchHit {
            address: address(),
            hit: hit(),
            matched_field: SearchMatchedField::AssistantText,
            snippet: Some(
                serde_json::from_value(json!({"cut": false, "text": "deploy failed"})).unwrap(),
            ),
        }],
        next: SearchNext::More { from_hit: 1 },
        truncated: false,
    };
    // R55: the field that matched is named even when the caller may see no snippet.
    let without_snippet = SearchBody {
        result_id: RESULT_ID.parse().unwrap(),
        hits: vec![SearchHit {
            address: address(),
            hit: SearchHitRef {
                revision: 41.into(),
                ..hit()
            },
            matched_field: SearchMatchedField::ToolRequest,
            snippet: None,
        }],
        next: SearchNext::Exhausted,
        truncated: true,
    };
    [
        RootExamples {
            root: "SearchRequest",
            examples: examples(vec![
                (
                    "words",
                    request(SearchSelector::Words {
                        words: "deploy failed".parse().unwrap(),
                    }),
                ),
                (
                    "next-page",
                    request(SearchSelector::Next {
                        result_id: RESULT_ID.parse().unwrap(),
                        from_hit: 50,
                    }),
                ),
            ]),
        },
        RootExamples {
            root: "SearchResponse",
            examples: examples(vec![
                ("hits", SearchResponse::Ok { body }),
                (
                    "hit-without-snippet-truncated",
                    SearchResponse::Ok {
                        body: without_snippet,
                    },
                ),
                (
                    "machine-unavailable",
                    SearchResponse::Ending {
                        ending: MachineReadEnding::Unavailable {
                            machine_id: MACHINE_ID.parse().unwrap(),
                            reason: UnavailableReason::Recovering,
                        },
                    },
                ),
                (
                    "refused",
                    SearchResponse::Ending {
                        ending: MachineReadEnding::Refused,
                    },
                ),
            ]),
        },
    ]
}

pub(super) fn waiting_and_load_examples() -> [RootExamples; 3] {
    let body = WaitingApprovalsBody {
        pin_id: PIN_ID.parse().unwrap(),
        history_id: HISTORY_ID.parse().unwrap(),
        as_of: 41.into(),
        observed: vec![
            ObservedWait {
                opened_at: 39.into(),
                turn: Some("turn-a".parse().unwrap()),
                request: ObservedWaitRequest::Visible {
                    approval_request_id: APPROVAL_ID.parse().unwrap(),
                },
            },
            ObservedWait {
                opened_at: 40.into(),
                turn: None,
                request: ObservedWaitRequest::Redacted,
            },
        ],
        authority: AuthorityWaitingList::Unavailable,
    };
    let load = |state| LoadResponse::Ok {
        address: address(),
        unreadable_waiting: None,
        waiting_prompts: Vec::new(),
        body: LoadBody {
            operation_id: OPERATION_ID.parse().unwrap(),
            state,
        },
    };
    [
        RootExamples {
            root: "WaitingApprovalsRequest",
            examples: examples(vec![(
                "at-pin",
                WaitingApprovalsRequest {
                    address: address(),
                    pin_id: PIN_ID.parse().unwrap(),
                    read_version: ReadContractVersion::SERVED,
                },
            )]),
        },
        RootExamples {
            root: "WaitingApprovalsResponse",
            examples: examples(vec![
                (
                    "observed-at-pin",
                    WaitingApprovalsResponse::Ok {
                        address: address(),
                        unreadable_waiting: None,
                        waiting_prompts: Vec::new(),
                        body,
                    },
                ),
                ("refused", refused()),
            ]),
        },
        RootExamples {
            root: "LoadResponse",
            examples: examples(vec![
                ("loading", load(LoadState::Loading)),
                ("loaded", load(LoadState::Loaded)),
                (
                    "unavailable",
                    LoadResponse::Ending {
                        ending: SessionReadEnding::Authorized {
                            ending: AuthorizedSessionEnding::Unavailable {
                                address: address(),
                                reason: UnavailableReason::StoreUnavailable,
                            },
                        },
                    },
                ),
                ("refused", refused()),
            ]),
        },
    ]
}

#[path = "read_call_invalid_examples.rs"]
mod invalid_examples;
pub(super) use invalid_examples::refusals;

pub(super) fn saved_control_examples() -> [RootExamples; 2] {
    use switchboard_session_calls::{
        CommandAction, CommandEnding, CommandRequest, CommandResponse,
    };
    let request = CommandRequest {
        address: address(),
        read_version: ReadContractVersion::V2,
        request_id: "01890f2e-7b4c-7cc0-98c4-000000000011".parse().unwrap(),
        display_alias: None,
        sender_sequence: None,
        expires_at_ms: 1900000000000,
        action: CommandAction::ReopenSession,
    };
    let response = CommandResponse::Answered {
        address: request.address.clone(),
        request_id: request.request_id.clone(),
        ending: CommandEnding::Reopened { event_number: 42 },
    };
    [
        RootExamples {
            root: "CommandRequest",
            examples: examples(vec![("reopenSession", request)]),
        },
        RootExamples {
            root: "CommandResponse",
            examples: examples(vec![("reopened", response)]),
        },
    ]
}

pub(super) fn session_client_examples() -> [RootExamples; 6] {
    use switchboard_session_calls::session_client::*;
    let read_version = ReadContractVersion::V2;
    let denied = ActionAvailability::No(ActionReason::NotDriver);
    let offline = ActionAvailability::No(ActionReason::RouterNotConnected);
    let view = SessionCapabilities {
        agent_program: AgentProgram::Claude,
        agent_version: None,
        working_directory: Some("/project".into()),
        state: AgentLoadState::NotLoaded,
        current: SessionChoices {
            mode: Some("plan".into()),
            ..Default::default()
        },
        models: vec![],
        modes: vec![],
        commands: vec![],
        skills: vec![],
        skills_note: None,
        attachments: AttachmentLimits {
            media_types: vec![],
            max_bytes: switchboard_session_payloads::session_client::MAX_ATTACHMENT_BYTES,
            measured: false,
            max_count: 32,
        },
        can: SessionActions {
            change_settings: denied,
            fork: denied,
            compact: denied,
            attach: denied,
            find_files: denied,
        },
    };
    let native = SessionCapabilities {
        agent_program: AgentProgram::Codex,
        working_directory: None,
        current: SessionChoices::default(),
        can: SessionActions {
            change_settings: offline,
            fork: offline,
            compact: offline,
            attach: offline,
            find_files: offline,
        },
        ..view.clone()
    };
    let options = StartOptions {
        agents: vec![StartAgent {
            agent_program: AgentProgram::Cursor,
            endpoint: AgentEndpoint {
                service_id: MACHINE_ID.into(),
                endpoint_id: "cursor-local".into(),
            },
            models: vec![],
            modes: vec![],
            catalogue: Catalogue::None,
        }],
        folders: vec!["/project".into()],
        folders_truncated: false,
    };
    let changed = SessionChoices {
        mode: Some("plan".into()),
        ..Default::default()
    };
    [
        RootExamples {
            root: "CapabilitiesRequest",
            examples: examples(vec![(
                "inspect",
                CapabilitiesRequest {
                    address: address(),
                    read_version,
                },
            )]),
        },
        RootExamples {
            root: "CapabilitiesResponse",
            examples: examples(vec![
                ("reader", ClientReply::Answer(view)),
                ("nativeCodex", ClientReply::Answer(native)),
            ]),
        },
        RootExamples {
            root: "StartOptionsRequest",
            examples: examples(vec![(
                "workspace",
                StartOptionsRequest {
                    workspace_id: "01890f2e-7b4c-7cc0-98c4-000000000021".parse().unwrap(),
                    read_version,
                },
            )]),
        },
        RootExamples {
            root: "StartOptionsResponse",
            examples: examples(vec![("start", ClientReply::Answer(options))]),
        },
        RootExamples {
            root: "SettingsChangeRequest",
            examples: examples(vec![(
                "mode",
                SettingsChangeRequest {
                    address: address(),
                    read_version,
                    model: None,
                    effort: None,
                    mode: changed.mode.clone(),
                },
            )]),
        },
        RootExamples {
            root: "SettingsChangeResponse",
            examples: examples(vec![(
                "applied",
                ClientReply::Answer(SettingsChange {
                    applied: changed.clone(),
                    current: changed,
                    refused: None,
                }),
            )]),
        },
    ]
}

pub(super) fn files_examples() -> [RootExamples; 4] {
    use switchboard_session_calls::{
        BeginStageRequest, PromptSettings, StageResponse, StagedVerb,
        session_client::{ClientReply, FileFilter, FileResults, FilesFindRequest},
    };
    let read_version = ReadContractVersion::V2;
    let upload = BeginStageRequest {
        address: address(),
        read_version,
        request_id: OPERATION_ID.parse().unwrap(),
        display_alias: None,
        sender_sequence: None,
        expires_at_ms: 1900000000000,
        verb: StagedVerb::Attachment,
        settings: PromptSettings::unchanged(),
        attachments: Vec::new(),
        encoded_len: 12.try_into().unwrap(),
        sha256_hex: "929e08d597feae564ce98003c4a47ff5239a5b93681d186eda3a9871e5b62644"
            .parse()
            .unwrap(),
        media_type: "image/png".into(),
        name: "shot.png".into(),
        is_text: false,
    };
    let stored = StageResponse::AttachmentStored {
        attachment_id: RESULT_ID.parse().unwrap(),
        bytes: 8,
        expires_at_ms: 1900000600000,
    };
    let request = FilesFindRequest {
        address: address(),
        read_version,
        kind: FileFilter::Any,
        query: "main".into(),
        limit: 10.try_into().unwrap(),
    };
    let response = ClientReply::Answer(FileResults::Found {
        entries: vec![],
        truncated: false,
        stopped_by: None,
    });
    [
        RootExamples {
            root: "BeginStageRequest",
            examples: examples(vec![("upload", upload)]),
        },
        RootExamples {
            root: "StageResponse",
            examples: examples(vec![("stored", stored)]),
        },
        RootExamples {
            root: "FilesFindRequest",
            examples: examples(vec![("find", request)]),
        },
        RootExamples {
            root: "FilesFindResponse",
            examples: examples(vec![("empty", response)]),
        },
    ]
}
