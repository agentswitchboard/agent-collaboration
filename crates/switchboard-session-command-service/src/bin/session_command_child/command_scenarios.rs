use super::{
    AppendStagePieceRequest, BeginStageRequest, CommandAction, CommandEnding, CommandResponse,
    FinalizeStageRequest, NonZeroU32, NonZeroU64, PromptPart, PromptSettings, ReadContractVersion,
    RequestStatusOutcome, RequestStatusRequest, RequestStatusResponse, START_MS,
    SessionCommandPort, SessionCommandService, SessionReadAddress, StageResponse, StagedVerb,
    append_forced, command, request_id, sha256_hex,
};
pub(super) fn text(words: &str) -> Vec<PromptPart> {
    vec![PromptPart::Text {
        text: words.to_owned(),
    }]
}

/// Queues request 1 behind the running turn; the version its answer names.
pub(super) async fn queue_waits(
    service: &SessionCommandService,
    sender: &switchboard_session_ports::VerifiedReadPrincipal,
    address: &SessionReadAddress,
) -> NonZeroU32 {
    let action = CommandAction::QueuePrompt {
        parts: text("waits"),
        settings: PromptSettings::unchanged(),
    };
    match service
        .submit_command(sender, command(address, 1, action))
        .await
    {
        CommandResponse::Answered {
            ending: CommandEnding::Queued { version, .. },
            ..
        } => version,
        other => panic!("request 1 waits behind the running turn: {other:?}"),
    }
}

/// Asks what happened to request 1 as many times as the parent says, forcing each answer's
/// standing to the answers file.
pub(super) async fn ask(
    service: &SessionCommandService,
    sender: &switchboard_session_ports::VerifiedReadPrincipal,
    address: &SessionReadAddress,
) {
    let questions: usize = std::env::var("COMMAND_CHILD_QUESTIONS")
        .expect("questions")
        .parse()
        .expect("a count");
    for _ in 0..questions {
        let answer = service
            .query_request_status(
                sender,
                RequestStatusRequest {
                    address: address.clone(),
                    read_version: ReadContractVersion::SERVED,
                    request_id: request_id(1),
                },
            )
            .await;
        let line = match answer {
            RequestStatusResponse::Answered {
                outcome: RequestStatusOutcome::OnRecord { standing, .. },
                ..
            } => format!("{standing:?}"),
            other => format!("{other:?}"),
        };
        append_forced("COMMAND_CHILD_ANSWERS", &line);
    }
}

pub(super) async fn stage(
    service: &SessionCommandService,
    sender: &switchboard_session_ports::VerifiedReadPrincipal,
    address: &SessionReadAddress,
) {
    const BODY: &str = "a pasted log, sent in pieces";
    let begun = service
        .begin_stage(
            sender,
            BeginStageRequest {
                address: address.clone(),
                read_version: ReadContractVersion::SERVED,
                request_id: request_id(1),
                display_alias: None,
                sender_sequence: None,
                expires_at_ms: u64::try_from(START_MS).expect("start") + 3_600_000,
                verb: StagedVerb::Auto,
                settings: PromptSettings::unchanged(),
                attachments: Vec::new(),
                encoded_len: NonZeroU64::new(u64::try_from(BODY.len()).expect("len"))
                    .expect("positive"),
                sha256_hex: sha256_hex(BODY.as_bytes()),
                media_type: "text/plain".into(),
                name: "paste.txt".into(),
                is_text: true,
            },
        )
        .await;
    let StageResponse::Staging { stage_id, .. } = begun else {
        panic!("staging: {begun:?}");
    };
    service
        .append_stage_piece(
            sender,
            AppendStagePieceRequest {
                address: address.clone(),
                read_version: ReadContractVersion::SERVED,
                stage_id: stage_id.clone(),
                offset: 0,
                piece: BODY.into(),
            },
        )
        .await;
    service
        .finalize_stage(
            sender,
            FinalizeStageRequest {
                address: address.clone(),
                read_version: ReadContractVersion::SERVED,
                stage_id,
            },
        )
        .await;
}
