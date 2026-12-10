//! A prompt sent in pieces (R60, R61, R78, daemon-gateway-tui D18). Begin reserves room and
//! answers "staging"; nothing is in the log until finalize verifies the length and the hash,
//! flushes the body in a save of its own, and only then writes the receipt that names it. The
//! owner alone decides a stage's fate; a retired stage is never admitted, and no stage survives
//! a restart (stages are memory only).

use switchboard_session_calls::{BeginStageRequest, CommandEnding, StagedVerb};
use switchboard_session_log::{AdmittedPart, BodyBlobInput, RetiredStageEnd};
use switchboard_session_payloads::{
    CommandRefusalCode, DecimalCount, LargeBodyRef, Sha256Hex, StageId,
};
use workspace_ids::PersonId;

use crate::command_core::{Admitted, CommandCore, OwnerState};
use crate::command_steps::CommandStep;
use crate::content_digest::sha256_hex;
use crate::prompt_commands::{NewPrompt, PromptAsk};

/// How much of a body kept by reference its user message shows (R78).
const PREVIEW_BYTES: usize = 256;

/// One prompt being sent in pieces.
pub(crate) struct Stage {
    stage_id: StageId,
    request_id: String,
    sender: PersonId,
    manifest: BeginStageRequest,
    digest: Sha256Hex,
    body: Vec<u8>,
    expires_at_ms: u64,
    retired: Option<RetiredStageEnd>,
}

impl Stage {
    pub(crate) fn request_id(&self) -> &str {
        &self.request_id
    }

    pub(crate) fn stage_id(&self) -> &StageId {
        &self.stage_id
    }

    pub(crate) fn retire(&mut self, end: RetiredStageEnd) {
        self.retired.get_or_insert(end);
    }

    pub(crate) fn received_bytes(&self) -> u64 {
        u64::try_from(self.body.len()).unwrap_or(u64::MAX)
    }

    pub(crate) fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }

    pub(crate) fn digest(&self) -> Sha256Hex {
        self.digest.clone()
    }
}

/// Why a piece or a stage call was refused.
pub(crate) enum StageRefusal {
    /// The stage is not this caller's, or is gone: retired, cancelled, expired or finalized.
    Retired,
    /// The piece is out of order, too large, or past the manifest's length.
    BadPiece,
}

impl CommandCore {
    pub(crate) fn begin_stage(
        &self,
        admitted: &Admitted,
        request: BeginStageRequest,
        digest: Sha256Hex,
    ) -> Result<Stage, CommandRefusalCode> {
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
        Ok(Stage {
            stage_id,
            request_id: request.request_id.to_string(),
            sender: admitted.person.clone(),
            body: Vec::new(),
            manifest: request,
            digest,
            expires_at_ms,
            retired: None,
        })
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
        if offset != stage.received_bytes()
            || piece.len() > switchboard_session_calls::STAGE_PIECE_MAX_BYTES
            || stage.received_bytes().saturating_add(piece_len) > stage.manifest.encoded_len.get()
        {
            return Err(StageRefusal::BadPiece);
        }
        stage.body.extend_from_slice(piece.as_bytes());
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
            state.stages.remove(stage_id.as_str());
        }
        match state.stages.get_mut(stage_id.as_str()) {
            Some(stage) if stage.sender == admitted.person && stage.retired.is_none() => Ok(stage),
            _ => Err(StageRefusal::Retired),
        }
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
        state.stages.remove(stage_id.as_str()).is_some()
    }

    /// Verifies the stage, flushes its body, then decides the prompt as any prompt is decided,
    /// its receipt naming the body (R60, R78). `auto` is resolved here (R74).
    pub(crate) async fn finalize_stage(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        stage_id: &StageId,
    ) -> Result<CommandEnding, CommandRefusalCode> {
        let now = self.now_ms();
        if self.live_stage(state, admitted, stage_id, now).is_err() {
            return Err(CommandRefusalCode::StageRetired);
        }
        let stage = state
            .stages
            .remove(stage_id.as_str())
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
                    request_id: stage.request_id.clone(),
                    digest: stage.digest.clone(),
                    ask,
                    parts: vec![AdmittedPart::ByReference { body_ref, preview }],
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
