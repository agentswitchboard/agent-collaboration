use super::{
    MACHINE_ID, OPERATION_ID, RESULT_ID, ReadContractVersion, RootExamples, address, examples,
};
pub(in super::super) fn saved_control_examples()
-> Result<[RootExamples; 2], Box<dyn std::error::Error>> {
    use switchboard_session_calls::{
        CommandAction, CommandEnding, CommandRequest, CommandResponse,
    };
    let request = CommandRequest {
        side_lease_id: None,
        address: address(),
        read_version: ReadContractVersion::V2,
        request_id: "01890f2e-7b4c-7cc0-98c4-000000000011".parse()?,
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
    Ok([
        RootExamples {
            root: "CommandRequest",
            examples: examples(vec![("reopenSession", request)]),
        },
        RootExamples {
            root: "CommandResponse",
            examples: examples(vec![("reopened", response)]),
        },
    ])
}

pub(in super::super) fn session_client_examples()
-> Result<[RootExamples; 6], Box<dyn std::error::Error>> {
    use switchboard_session_calls::session_client::{
        ActionAvailability, ActionReason, AgentEndpoint, AgentLoadState, AgentProgram,
        AttachmentLimits, CapabilitiesRequest, Catalogue, ClientReply, SessionActions,
        SessionCapabilities, SessionChoices, SettingsChange, SettingsChangeRequest, StartAgent,
        StartOptions, StartOptionsRequest,
    };
    let read_version = ReadContractVersion::V2;
    let denied = ActionAvailability::No(ActionReason::NotDriver);
    let offline = ActionAvailability::No(ActionReason::RouterNotConnected);
    let view = SessionCapabilities {
        current_account_label: None,
        account_switch_supported: None,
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
    Ok([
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
                    workspace_id: "01890f2e-7b4c-7cc0-98c4-000000000021".parse()?,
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
    ])
}

pub(in super::super) fn files_examples() -> Result<[RootExamples; 4], Box<dyn std::error::Error>> {
    use switchboard_session_calls::{
        BeginStageRequest, PromptSettings, StageResponse, StagedVerb,
        session_client::{ClientReply, FileFilter, FileResults, FilesFindRequest},
    };
    let read_version = ReadContractVersion::V2;
    let upload = BeginStageRequest {
        address: address(),
        read_version,
        request_id: OPERATION_ID.parse()?,
        display_alias: None,
        sender_sequence: None,
        expires_at_ms: 1900000000000,
        verb: StagedVerb::Attachment,
        settings: PromptSettings::unchanged(),
        attachments: Vec::new(),
        encoded_len: 12.try_into()?,
        sha256_hex: "929e08d597feae564ce98003c4a47ff5239a5b93681d186eda3a9871e5b62644".parse()?,
        media_type: "image/png".into(),
        name: "shot.png".into(),
        is_text: false,
    };
    let stored = StageResponse::AttachmentStored {
        attachment_id: RESULT_ID.parse()?,
        bytes: 8,
        expires_at_ms: 1900000600000,
    };
    let request = FilesFindRequest {
        address: address(),
        read_version,
        kind: FileFilter::Any,
        query: "main".into(),
        limit: 10.try_into()?,
    };
    let response = ClientReply::Answer(FileResults::Found {
        entries: vec![],
        truncated: false,
        stopped_by: None,
    });
    Ok([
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
    ])
}

pub(in super::super) fn side_question_examples()
-> Result<[RootExamples; 4], Box<dyn std::error::Error>> {
    use switchboard_session_calls::{
        session_client::ClientReply,
        side_question::{
            SideQuestionCancelRequest, SideQuestionFailureReason, SideQuestionRefusalReason,
            SideQuestionReply, SideQuestionRequest, SideQuestionStatusRequest,
        },
    };
    let read_version = ReadContractVersion::V2;

    Ok([
        RootExamples {
            root: "SideQuestionRequest",
            examples: examples(vec![(
                "request",
                SideQuestionRequest {
                    address: address(),
                    read_version,
                    request_id: OPERATION_ID.parse()?,
                    question: "Why?".into(),
                },
            )]),
        },
        RootExamples {
            root: "SideQuestionCancelRequest",
            examples: examples(vec![(
                "request",
                SideQuestionCancelRequest {
                    address: address(),
                    read_version,
                    request_id: OPERATION_ID.parse()?,
                },
            )]),
        },
        RootExamples {
            root: "SideQuestionStatusRequest",
            examples: examples(vec![(
                "request",
                SideQuestionStatusRequest {
                    address: address(),
                    read_version,
                    request_id: OPERATION_ID.parse()?,
                },
            )]),
        },
        RootExamples {
            root: "SideQuestionResponse",
            examples: examples(vec![
                (
                    "answer",
                    ClientReply::Answer(SideQuestionReply::Answered {
                        text: "Because.".into(),
                    }),
                ),
                ("running", ClientReply::Answer(SideQuestionReply::Running)),
                (
                    "busy",
                    ClientReply::Answer(SideQuestionReply::Refused {
                        reason: SideQuestionRefusalReason::Busy,
                    }),
                ),
                (
                    "unknown",
                    ClientReply::Answer(SideQuestionReply::Failed {
                        reason: SideQuestionFailureReason::EndedUnknown,
                    }),
                ),
            ]),
        },
    ])
}
