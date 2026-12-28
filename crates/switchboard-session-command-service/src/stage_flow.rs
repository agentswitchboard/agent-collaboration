//! A prompt sent in pieces (R60, R61, R78, daemon-gateway-tui D18). Begin reserves room and
//! answers "staging"; nothing is in the log until finalize verifies the length and the hash,
//! flushes the body in a save of its own, and only then writes the receipt that names it. The
//! owner alone decides a stage's fate; a retired stage is never admitted, and no stage survives
//! a restart (stages are memory only).
//!
//! Every stage reserves its manifest's whole length before "staging" is answered (R60, M19),
//! and every way a stage leaves its owner's map gives that room back: cancel, finalize, a stop
//! or a status question retiring it ([`CommandCore::take_stage`],
//! [`CommandCore::retire_every_stage`]), and expiry, which the sweep on the injected clock
//! reaches even when nobody calls on the stage again.

use switchboard_session_calls::{BeginStageRequest, CommandEnding, StagedVerb};
use switchboard_session_log::{AdmittedPart, BodyBlobInput, RetiredStageEnd, SessionLogKey};
use switchboard_session_payloads::{
    CommandRefusalCode, DecimalCount, LargeBodyRef, Sha256Hex, StageId,
};

use crate::command_core::{Admitted, CommandCore, OwnerState};
use crate::command_steps::CommandStep;
use crate::command_values::{NewPrompt, PREVIEW_BYTES, PromptAsk, Stage, StageRefusal};
use crate::content_digest::sha256_hex;
use crate::stage_reservations::{ReservationRefused, StageCaps, StageClaim};

impl CommandCore {
    fn stage_caps(&self) -> StageCaps {
        StageCaps {
            per_stage: self.limits.max_stage_bytes,
            per_sender: self.limits.max_stage_bytes_per_sender,
            per_session: self.limits.max_stage_bytes_per_session,
            global: self.limits.max_stage_bytes_global,
        }
    }

    /// Gives back the room of every expired stage on this Router, and drops the expired stages
    /// of `session`, whose owner the caller holds, with their bodies.
    pub(crate) fn purge_expired_stages(&self, state: &mut OwnerState, session: &SessionLogKey) {
        let now = self.now_ms();
        self.stage_reservations.release_expired(now);
        self.drop_expired_stages(state, session, now);
    }

    /// Drops `session`'s expired stages and gives back the room of every stage of it the owner
    /// no longer holds, however it left.
    fn drop_expired_stages(&self, state: &mut OwnerState, session: &SessionLogKey, now: u64) {
        state.stages.retain(|_, stage| stage.expires_at_ms > now);
        self.stage_reservations
            .release_unless_open(session, |stage_id| state.stages.contains_key(stage_id));
    }

    /// One sweep across every session: each expired stage's room is given back, and each
    /// owner not busy deciding a command drops its expired stages and their bodies now; a busy
    /// owner drops them at the next sweep or its next stage call.
    pub(crate) fn sweep_expired_stages(&self) {
        let now = self.now_ms();
        self.stage_reservations.release_expired(now);
        for (session, owner) in self.every_owner() {
            if let Ok(mut state) = owner.try_lock() {
                self.drop_expired_stages(&mut state, &session, now);
            }
        }
    }

    /// Removes one stage from its owner and gives back its room.
    pub(crate) fn take_stage(&self, state: &mut OwnerState, stage_id: &str) -> Option<Stage> {
        let stage = state.stages.remove(stage_id);
        self.stage_reservations.release(stage_id);
        stage
    }

    /// Retires every stage of the session (R68: a stop) and gives back their room; none is
    /// admitted later.
    pub(crate) fn retire_every_stage(&self, state: &mut OwnerState, end: RetiredStageEnd) {
        for (stage_id, mut stage) in std::mem::take(&mut state.stages) {
            stage.retire(end);
            self.stage_reservations.release(&stage_id);
        }
    }

    /// The live stage already begun under `request_id` (R60): `Ok` when it was begun by the
    /// same sender with the same manifest, so a repeated begin recovers it; a conflict when the
    /// sender or the manifest differ. `None` when no live stage holds the request id.
    pub(crate) fn open_stage_for_request<'state>(
        &self,
        state: &'state OwnerState,
        admitted: &Admitted,
        request_id: &str,
        digest: &Sha256Hex,
    ) -> Option<Result<&'state Stage, CommandRefusalCode>> {
        let now = self.now_ms();
        let stage = state.stages.values().find(|stage| {
            stage.request_id == request_id && stage.retired.is_none() && stage.expires_at_ms > now
        })?;
        Some(
            if stage.sender == admitted.person && stage.digest == *digest {
                Ok(stage)
            } else {
                Err(CommandRefusalCode::RequestIdConflict)
            },
        )
    }

    /// Opens a stage, its manifest's whole length reserved first (R60, M19): a stage larger
    /// than any may be is too large; one its sender's, its session's or every session's open
    /// stages leave no room for is refused as full, with nothing reserved.
    pub(crate) fn begin_stage<'state>(
        &self,
        state: &'state mut OwnerState,
        admitted: &Admitted,
        request: BeginStageRequest,
        digest: Sha256Hex,
    ) -> Result<&'state Stage, CommandRefusalCode> {
        if request.encoded_len.get() > self.limits.max_stage_bytes {
            return Err(CommandRefusalCode::PromptTooLarge);
        }
        let stage_id = self
            .mint_stage_id()
            .ok_or(CommandRefusalCode::ContentUnsupported)?;
        let lifetime = u64::try_from(self.limits.stage_lifetime.as_millis()).unwrap_or(u64::MAX);
        let expires_at_ms = self
            .now_ms()
            .saturating_add(lifetime)
            .min(request.expires_at_ms);
        self.stage_reservations
            .reserve(
                self.stage_caps(),
                &StageClaim {
                    stage_id: stage_id.as_str(),
                    session: &admitted.log_key,
                    sender: &admitted.person,
                    bytes: request.encoded_len.get(),
                    expires_at_ms,
                },
            )
            .map_err(|refused| match refused {
                ReservationRefused::StageTooLarge => CommandRefusalCode::PromptTooLarge,
                ReservationRefused::NoRoom => CommandRefusalCode::QueueFull,
            })?;
        let stage = state
            .stages
            .entry(stage_id.as_str().to_owned())
            .or_insert(Stage {
                stage_id,
                request_id: request.request_id.to_string(),
                sender: admitted.person.clone(),
                body: Vec::new(),
                manifest: request,
                digest,
                expires_at_ms,
                retired: None,
            });
        Ok(stage)
    }

    /// Appends one piece at its exact offset.
    pub(crate) fn append_piece(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        stage_id: &StageId,
        offset: u64,
        piece: &str,
    ) -> Result<u64, StageRefusal> {
        let now = self.now_ms();
        let stage = self.live_stage(state, admitted, stage_id, now)?;
        let piece_len = u64::try_from(piece.len()).unwrap_or(u64::MAX);
        if (matches!(stage.manifest.verb, StagedVerb::Attachment)
            && (!piece.len().is_multiple_of(4) || !piece.is_ascii()))
            || offset != stage.received_bytes()
            || piece.len() > switchboard_session_calls::STAGE_PIECE_MAX_BYTES
            || stage.received_bytes().saturating_add(piece_len) > stage.manifest.encoded_len.get()
        {
            return Err(StageRefusal::BadPiece);
        }
        stage.body.extend_from_slice(piece.as_bytes());
        #[cfg(feature = "test-support")]
        self.steps.stage_buffer(
            stage.body.as_ptr().addr(),
            stage.body.len(),
            stage.body.capacity(),
        );
        Ok(stage.received_bytes())
    }

    fn live_stage<'state>(
        &self,
        state: &'state mut OwnerState,
        admitted: &Admitted,
        stage_id: &StageId,
        now: u64,
    ) -> Result<&'state mut Stage, StageRefusal> {
        let expired = state
            .stages
            .get(stage_id.as_str())
            .is_some_and(|stage| stage.expires_at_ms <= now);
        if expired {
            self.take_stage(state, stage_id.as_str());
        }
        match state.stages.get_mut(stage_id.as_str()) {
            Some(stage) if stage.sender == admitted.person && stage.retired.is_none() => Ok(stage),
            _ => Err(StageRefusal::Retired),
        }
    }

    /// Whether `stage_id` is the caller's own stage, open and unexpired.
    pub(crate) fn holds_live_stage(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        stage_id: &StageId,
    ) -> bool {
        let now = self.now_ms();
        self.live_stage(state, admitted, stage_id, now).is_ok()
    }

    /// Gives a stage up: it is gone, and can never be admitted.
    pub(crate) fn cancel_stage(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        stage_id: &StageId,
    ) -> bool {
        let now = self.now_ms();
        if self.live_stage(state, admitted, stage_id, now).is_err() {
            return false;
        }
        self.take_stage(state, stage_id.as_str()).is_some()
    }

    /// Verifies the stage, flushes its body, then decides the prompt as any prompt is decided,
    /// its receipt naming the body (R60, R78). `auto` is resolved here (R74).
    pub(crate) async fn finalize_stage(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        stage_id: &StageId,
        closed_count: u64,
    ) -> Result<CommandEnding, CommandRefusalCode> {
        let now = self.now_ms();
        if self.live_stage(state, admitted, stage_id, now).is_err() {
            return Err(CommandRefusalCode::StageRetired);
        }
        // Finalize ends the stage whatever comes of it: its room is given back here.
        let stage = self
            .take_stage(state, stage_id.as_str())
            .ok_or(CommandRefusalCode::StageRetired)?;
        let manifest = &stage.manifest;
        if stage.received_bytes() != manifest.encoded_len.get()
            || sha256_hex(&stage.body) != manifest.sha256_hex
        {
            return Ok(self
                .refuse(
                    admitted,
                    &stage.request_id,
                    &stage.digest,
                    CommandRefusalCode::StageMismatch,
                )
                .await);
        }
        let files = self
            .resolve_attachments(admitted, &manifest.attachments, manifest.read_version)
            .await?;
        if !files.is_empty() {
            crate::attachment_upload::check_prompt_frame(
                &admitted.log_key,
                &files,
                &String::from_utf8_lossy(&stage.body),
            )?;
        }
        let blob_id = self
            .mint()
            .parse()
            .map_err(|_| CommandRefusalCode::ContentUnsupported)?;
        let body_ref = LargeBodyRef {
            blob_id,
            media_type: manifest.media_type.clone(),
            name: manifest.name.clone(),
            full_bytes: DecimalCount::from(stage.received_bytes()),
            sha256_hex: manifest.sha256_hex.clone(),
            part_order: 0,
        };
        let preview = if manifest.is_text {
            let text = String::from_utf8_lossy(&stage.body);
            let mut end = PREVIEW_BYTES.min(text.len());
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.get(..end).unwrap_or_default().to_owned()
        } else {
            manifest.name.clone()
        };
        // R78: the body is flushed to disk before any receipt names it.
        self.writer
            .write_body_blob(&BodyBlobInput {
                blob_id: body_ref.blob_id.clone(),
                session_key: admitted.log_key.clone(),
                request_id: stage.request_id.clone(),
                sha256_hex: body_ref.sha256_hex.clone(),
                media_type: body_ref.media_type.clone(),
                name: body_ref.name.clone(),
                is_text: manifest.is_text,
                body: stage.body.clone(),
            })
            .await
            .map_err(|_| CommandRefusalCode::RecordingBehind)?;
        self.step(CommandStep::BodyFlushed);
        let ask = match &manifest.verb {
            StagedVerb::Attachment => return Err(CommandRefusalCode::ContentUnsupported),
            StagedVerb::Auto => PromptAsk::Auto,
            StagedVerb::ExplicitStart {
                expected_idle_state,
            } => PromptAsk::Start(expected_idle_state.clone()),
            StagedVerb::ExplicitSteer { target_turn_id } => {
                PromptAsk::Steer(target_turn_id.clone())
            }
            StagedVerb::Queue => PromptAsk::Queue,
        };
        Ok(self
            .decide_prompt(
                state,
                admitted,
                NewPrompt {
                    closed_count,
                    request_id: stage.request_id.clone(),
                    digest: stage.digest.clone(),
                    ask,
                    parts: std::iter::once(AdmittedPart::ByReference { body_ref, preview })
                        .chain(files)
                        .collect(),
                    model: manifest.settings.model.clone(),
                    mode: manifest.settings.mode.clone(),
                    display_alias: manifest.display_alias.clone(),
                    sender_sequence: manifest.sender_sequence.map(std::num::NonZeroU64::get),
                    expires_at_ms: manifest.expires_at_ms,
                    encoded_bytes: usize::try_from(stage.received_bytes()).unwrap_or(usize::MAX),
                },
            )
            .await)
    }
}
