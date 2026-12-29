use super::{
    Admitted, AdmittedPart, CommandAction, CommandEnding, CommandRefusalCode, CommandRequest,
    EntryChange, INLINE_PROMPT_MAX_BYTES, NewPrompt, NewRequest, OwnerState, PromptAsk, PromptPart,
    QueueChangeKind, SessionCommandService, command_digest, unrecorded,
};
impl SessionCommandService {
    pub(super) async fn decide(
        &self,
        mut guard: tokio::sync::OwnedMutexGuard<OwnerState>,
        admitted: &Admitted,
        request: CommandRequest,
    ) -> CommandEnding {
        let state = &mut *guard;
        let request_id = request.request_id.to_string();
        let digest = command_digest(&request);
        let previous = self.repeat(state, admitted, &request_id, &digest).await;
        let archive = matches!(request.action, CommandAction::ArchiveSession);
        if let Some(answer) = &previous
            && !(archive && matches!(answer, CommandEnding::MayHaveHappened { .. }))
        {
            return answer.clone();
        }
        let command = saved_command(&request.action);
        let (desired, closed_count) = match self
            .core
            .agent
            .check_saved_state(&admitted.log_key, command)
            .await
        {
            Ok(desired) => desired,
            Err(reason) => return previous.unwrap_or_else(|| unrecorded(reason)),
        };
        if (state.pending_hold.is_some()
            || state.gate.pause_owed
                == Some(switchboard_session_log::QueuePauseReason::SessionClosed))
            && !matches!(request.action, CommandAction::InterruptTurn { .. })
            && !self
                .core
                .observe_closures(state, &admitted.log_key, closed_count)
                .await
        {
            return unrecorded(CommandRefusalCode::RecordingBehind);
        }
        if archive && desired == crate::SavedAdmission::CompletingArchive {
            return self
                .complete_saved_archive(state, admitted, &request, previous)
                .await
                .unwrap_or_else(|| unrecorded(CommandRefusalCode::SessionArchived));
        }
        if let Some(answer) = previous {
            return answer;
        }
        let is_prompt = matches!(
            request.action,
            CommandAction::AutoPrompt { .. }
                | CommandAction::ExplicitStart { .. }
                | CommandAction::ExplicitSteer { .. }
                | CommandAction::QueuePrompt { .. }
        );
        let new = NewRequest {
            request_id: &request_id,
            digest: &digest,
            expires_at_ms: request.expires_at_ms,
            sender_sequence: request
                .sender_sequence
                .filter(|_| is_prompt)
                .map(std::num::NonZeroU64::get),
            accepted_while_behind: matches!(request.action, CommandAction::InterruptTurn { .. }),
        };
        if let Some(refused) = self.admit_new(admitted, &new).await {
            return refused;
        }
        let core = &self.core;
        let prompt = |parts: Vec<PromptPart>,
                      settings: Option<switchboard_session_calls::PromptSettings>,
                      ask| {
            let mut ids = Vec::new();
            let mut text_parts = Vec::new();
            let mut encoded_bytes = 0usize;
            for part in parts {
                match part {
                    PromptPart::Attachment { attachment_id } => ids.push(attachment_id),
                    PromptPart::Text { text } => {
                        encoded_bytes = encoded_bytes.saturating_add(text.len());
                        text_parts.push(AdmittedPart::Text { text });
                    }
                }
            }
            let settings =
                settings.unwrap_or_else(switchboard_session_calls::PromptSettings::unchanged);
            (
                NewPrompt {
                    closed_count,
                    request_id: request_id.clone(),
                    digest: digest.clone(),
                    ask,
                    parts: text_parts,
                    model: settings.model,
                    mode: settings.mode,
                    display_alias: request.display_alias.clone(),
                    sender_sequence: new.sender_sequence,
                    expires_at_ms: request.expires_at_ms,
                    encoded_bytes,
                },
                ids,
            )
        };
        let new_prompt = match request.action.clone() {
            CommandAction::AutoPrompt { parts, settings } => {
                Some(prompt(parts, Some(settings), PromptAsk::Auto))
            }
            CommandAction::ExplicitStart {
                parts,
                settings,
                expected_idle_state,
            } => Some(prompt(
                parts,
                Some(settings),
                PromptAsk::Start(expected_idle_state),
            )),
            CommandAction::ExplicitSteer {
                parts,
                target_turn_id,
            } => Some(prompt(parts, None, PromptAsk::Steer(target_turn_id))),
            CommandAction::QueuePrompt { parts, settings } => {
                Some(prompt(parts, Some(settings), PromptAsk::Queue))
            }
            _ => None,
        };
        if let Some((mut new_prompt, ids)) = new_prompt {
            match core
                .resolve_attachments(admitted, &ids, request.read_version)
                .await
            {
                Ok(files) => new_prompt.parts.extend(files),
                Err(reason) => return unrecorded(reason),
            }
            if new_prompt.encoded_bytes > INLINE_PROMPT_MAX_BYTES {
                return unrecorded(CommandRefusalCode::PromptTooLarge);
            }
            if !ids.is_empty() {
                let text = new_prompt
                    .parts
                    .iter()
                    .filter_map(|part| match part {
                        AdmittedPart::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<String>();
                if let Err(reason) = crate::attachment_upload::check_prompt_frame(
                    &admitted.log_key,
                    &new_prompt.parts,
                    &text,
                ) {
                    return unrecorded(reason);
                }
            }
            return core.decide_prompt(state, admitted, new_prompt).await;
        }
        if matches!(
            request.action,
            CommandAction::ResumeQueue | CommandAction::SendQueuedNow { .. }
        ) && !core
            .observe_closures(state, &admitted.log_key, closed_count)
            .await
        {
            return unrecorded(CommandRefusalCode::RecordingBehind);
        }
        let named =
            |target: workspace_ids::RequestId, version: std::num::NonZeroU32, change| EntryChange {
                target,
                expected_version: version.get(),
                change,
            };
        match request.action {
            CommandAction::SendQueuedNow {
                target_request_id,
                expected_version,
            } => {
                let change = named(
                    target_request_id,
                    expected_version,
                    QueueChangeKind::SendNow,
                );
                core.change_entry(state, admitted, &request_id, &digest, change)
                    .await
            }
            CommandAction::DeleteQueued {
                target_request_id,
                expected_version,
            } => {
                let change = named(target_request_id, expected_version, QueueChangeKind::Delete);
                core.change_entry(state, admitted, &request_id, &digest, change)
                    .await
            }
            CommandAction::PullBackQueued {
                target_request_id,
                expected_version,
            } => {
                let change = named(
                    target_request_id,
                    expected_version,
                    QueueChangeKind::PullBack,
                );
                core.change_entry(state, admitted, &request_id, &digest, change)
                    .await
            }
            CommandAction::ResumeQueue => {
                core.resume_queue(state, admitted, &request_id, &digest)
                    .await
            }
            CommandAction::InterruptTurn { target_turn_id } => {
                core.interrupt(state, admitted, &request_id, &digest, &target_turn_id)
                    .await
            }
            CommandAction::RenameSession { title } => {
                core.rename(admitted, &request_id, &digest, &title).await
            }
            CommandAction::ForkSession { cut_item_id } => {
                core.fork(guard, admitted, &request_id, &digest, cut_item_id.as_ref())
                    .await
            }
            CommandAction::CompactSession => {
                core.compact(state, admitted, &request_id, &digest).await
            }
            CommandAction::ReopenSession => {
                core.reopen(
                    state,
                    admitted,
                    &request_id,
                    &digest,
                    (desired == crate::SavedAdmission::ReopeningClosed).then_some(closed_count),
                )
                .await
            }
            CommandAction::CloseSession | CommandAction::ArchiveSession => {
                core.close_or_archive(
                    state,
                    admitted,
                    &request_id,
                    &digest,
                    matches!(request.action, CommandAction::ArchiveSession),
                )
                .await
            }
            CommandAction::RewindSession => {
                core.refuse(
                    admitted,
                    &request_id,
                    &digest,
                    CommandRefusalCode::RewindUnsupported,
                )
                .await
            }
            CommandAction::AutoPrompt { .. }
            | CommandAction::ExplicitStart { .. }
            | CommandAction::ExplicitSteer { .. }
            | CommandAction::QueuePrompt { .. } => {
                unrecorded(CommandRefusalCode::ContentUnsupported)
            }
        }
    }
}

impl SessionCommandService {
    /// A lost End reply can leave a settled registration with unfinished local work.
    /// Finish it once, without reopening a session or sending another End.
    async fn complete_saved_archive(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        request: &CommandRequest,
        previous: Option<CommandEnding>,
    ) -> Option<CommandEnding> {
        let id = request.request_id.as_str();
        let digest = command_digest(request);
        match self
            .core
            .writer
            .completed_archive(&admitted.head.session_log_id)
            .await
        {
            Err(_) => {
                return previous.or_else(|| Some(unrecorded(CommandRefusalCode::RecordingBehind)));
            }
            Ok(Some(_)) => {
                return Some(
                    previous.unwrap_or_else(|| unrecorded(CommandRefusalCode::SessionEnded)),
                );
            }
            Ok(None) => {}
        }
        let claim = match previous {
            Some(CommandEnding::MayHaveHappened { event_number }) => event_number,
            Some(answer) => return Some(answer),
            None if request.expires_at_ms > self.core.now_ms() => match self
                .core
                .claim_action(
                    admitted,
                    id,
                    &digest,
                    switchboard_session_log::ReceiptAction::Archive,
                    None,
                )
                .await
            {
                Ok(number) => number,
                Err(answer) => return Some(answer),
            },
            _ => return None,
        };
        if self.core.effect_allowed(&admitted.fence) != crate::command_core::EffectCheck::Allowed {
            return None;
        }
        Some(self.core.finish_archive(state, admitted, id, claim).await)
    }
}

fn saved_command(action: &CommandAction) -> crate::SavedSessionCommand {
    use crate::SavedSessionCommand as Saved;
    match action {
        CommandAction::AutoPrompt { .. }
        | CommandAction::ExplicitStart { .. }
        | CommandAction::RewindSession => Saved::Prompt,
        CommandAction::ExplicitSteer { .. } => Saved::Steer,
        CommandAction::QueuePrompt { .. }
        | CommandAction::SendQueuedNow { .. }
        | CommandAction::DeleteQueued { .. }
        | CommandAction::PullBackQueued { .. } => Saved::Queue,
        CommandAction::ResumeQueue => Saved::Resume,
        CommandAction::RenameSession { .. } => Saved::Rename,
        CommandAction::ForkSession { .. } => Saved::Fork,
        CommandAction::InterruptTurn { .. } => Saved::Interrupt,
        CommandAction::CompactSession => Saved::Compact,
        CommandAction::CloseSession => Saved::Close,
        CommandAction::ReopenSession => Saved::Reopen,
        CommandAction::ArchiveSession => Saved::Archive,
    }
}
