//! Files are staged as text. Only verified bytes cross into private storage.
use crate::command_core::{Admitted, CommandCore, OwnerState};
use crate::command_ports::AgentAttachment;
use crate::command_values::{Delivery, DeliveryOrigin};
use crate::content_digest::sha256_hex;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha512};
use switchboard_session_calls::{
    BeginStageRequest, ReadContractVersion, StageResponse, StagedVerb,
};
use switchboard_session_log::{
    AdmittedPart, SessionLogKey,
    attachment_records::{StoredUpload, Upload},
};
use switchboard_session_payloads::{
    AttachmentId, CommandRefusalCode as Code, StageId, session_client::AttachmentLimits,
};

pub(crate) fn old_stage(state: &OwnerState, id: &StageId, version: ReadContractVersion) -> bool {
    version != ReadContractVersion::V2
        && state
            .stages
            .get(id.as_str())
            .is_some_and(|stage| has_files(&stage.manifest))
}
fn has_files(m: &BeginStageRequest) -> bool {
    matches!(m.verb, StagedVerb::Attachment) || !m.attachments.is_empty()
}

fn matches_media(media: &str, body: &[u8]) -> bool {
    match media {
        "image/png" => body.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => body.starts_with(b"\xff\xd8\xff"),
        "image/gif" => body.starts_with(b"GIF87a") || body.starts_with(b"GIF89a"),
        "image/webp" => body.starts_with(b"RIFF") && body.get(8..12) == Some(b"WEBP"),
        "application/pdf" => body.starts_with(b"%PDF-"),
        _ => false,
    }
}
fn check_file_description(m: &BeginStageRequest) -> Result<(), Code> {
    if m.is_text
        || !m.attachments.is_empty()
        || !matches!(
            m.media_type.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "application/pdf"
        )
        || m.name.is_empty()
        || m.name.len() > 200
        || matches!(m.name.as_str(), "." | "..")
        || m.name.contains(['/', '\\'])
        || m.name.chars().any(char::is_control)
        || !m.encoded_len.get().is_multiple_of(4)
    {
        return Err(Code::ContentUnsupported);
    }
    Ok(())
}

fn check_limits(m: &BeginStageRequest, limits: &AttachmentLimits) -> Result<(), Code> {
    if !limits.media_types.contains(&m.media_type) {
        return Err(Code::ContentUnsupported);
    }
    if m.encoded_len.get() > limits.max_bytes.div_ceil(3) * 4 {
        return Err(Code::PromptTooLarge);
    }
    Ok(())
}

impl CommandCore {
    async fn file_limits(&self, key: &SessionLogKey) -> Result<AttachmentLimits, Code> {
        self.agent
            .attachment_limits(key)
            .await
            .ok_or(Code::HistoryNotRestored)
    }

    pub(crate) async fn repeated_upload(
        &self,
        a: &Admitted,
        m: &BeginStageRequest,
    ) -> Option<Result<StageResponse, Code>> {
        if has_files(m) && (m.read_version != ReadContractVersion::V2 || m.attachments.len() > 32) {
            return Some(Err(Code::ContentUnsupported));
        }
        if !matches!(m.verb, StagedVerb::Attachment) {
            return None;
        }
        match self
            .writer
            .prior_upload(&a.head.session_log_id, m.request_id.as_str())
            .await
        {
            Err(_) => return Some(Err(Code::RecordingBehind)),
            Ok(Some(row)) => {
                return Some(
                    if row.sender != a.person
                        || row.encoded_len != m.encoded_len.get()
                        || row.encoded_hash != m.sha256_hex
                    {
                        Err(Code::RequestIdConflict)
                    } else if !row.claimed && row.expires_at_ms <= self.now_ms() {
                        Err(Code::RequestExpired)
                    } else {
                        Ok(StageResponse::AttachmentStored {
                            attachment_id: row.id,
                            bytes: row.bytes,
                            expires_at_ms: row.expires_at_ms,
                        })
                    },
                );
            }
            Ok(None) => {}
        }
        None
    }

    /// Only a new, admitted upload may cause a saved session to load.
    pub(crate) async fn prepare_upload(
        &self,
        admitted: &Admitted,
        manifest: &BeginStageRequest,
    ) -> Result<(), Code> {
        check_file_description(manifest)?;
        let live = self.agent.live_state(&admitted.log_key).await;
        if !self.gate.holds(&admitted.fence) {
            return Err(Code::PermissionWithdrawn);
        }
        if let Some(reason) = self.restore_if_unloaded(admitted, live.as_ref()).await {
            return Err(reason);
        }
        let limits = self.file_limits(&admitted.log_key).await?;
        check_limits(manifest, &limits)
    }
    pub(crate) async fn finish_attachment(
        &self,
        state: &mut OwnerState,
        a: &Admitted,
        id: &StageId,
    ) -> Result<StoredUpload, Code> {
        if !self.holds_live_stage(state, a, id) {
            return Err(Code::StageRetired);
        }
        let stage = self
            .take_stage(state, id.as_str())
            .ok_or(Code::StageRetired)?;
        let limits = self.file_limits(&a.log_key).await?;
        let m = &stage.manifest;
        check_file_description(m)?;
        check_limits(m, &limits)?;
        if stage.received_bytes() != m.encoded_len.get() || sha256_hex(&stage.body) != m.sha256_hex
        {
            return Err(Code::StageMismatch);
        }
        let body = STANDARD
            .decode(stage.body)
            .map_err(|_| Code::StageMismatch)?;
        if u64::try_from(body.len()).unwrap_or(u64::MAX) > limits.max_bytes {
            return Err(Code::PromptTooLarge);
        }
        if !matches_media(&m.media_type, &body) {
            return Err(Code::ContentUnsupported);
        }
        if !self.gate.holds(&a.fence) {
            return Err(Code::PermissionWithdrawn);
        }
        let input = Upload {
            request_id: stage.request_id,
            sender: a.person.clone(),
            media_type: m.media_type.clone(),
            name: m.name.clone(),
            encoded_len: m.encoded_len.get(),
            encoded_hash: m.sha256_hex.clone(),
            raw_hash: Sha512::digest(&body).to_vec(),
            body,
        };
        self.writer
            .store_upload(&a.head.session_log_id, input)
            .await
            .map_err(|_| Code::RecordingBehind)?
            .ok_or(Code::QueueFull)
    }

    pub(crate) async fn resolve_attachments(
        &self,
        a: &Admitted,
        ids: &[AttachmentId],
        version: ReadContractVersion,
    ) -> Result<Vec<AdmittedPart>, Code> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        if version != ReadContractVersion::V2 || ids.len() > 32 {
            return Err(Code::ContentUnsupported);
        }
        let mut unique = std::collections::BTreeSet::new();
        let mut parts = Vec::new();
        for id in ids {
            if !unique.insert(id.as_str()) {
                return Err(Code::ContentUnsupported);
            }
            let row = self
                .writer
                .prompt_attachment(&a.log_key, &a.person, id, None)
                .await
                .map_err(|_| Code::RecordingBehind)?
                .ok_or(Code::ContentUnsupported)?;
            parts.push(row.part);
        }
        Ok(parts)
    }

    pub(crate) async fn delivery_files(
        &self,
        d: &Delivery<'_>,
    ) -> Result<Vec<AgentAttachment>, Code> {
        let mut files = Vec::new();
        let mut limits = None;
        for part in &d.prompt.parts {
            let AdmittedPart::Attachment {
                attachment_id,
                media_type,
                bytes,
                ..
            } = part
            else {
                continue;
            };
            if limits.is_none() {
                limits = Some(self.file_limits(&d.log_key).await?);
            }
            if !limits
                .as_ref()
                .is_some_and(|cap| cap.media_types.contains(media_type) && cap.max_bytes >= *bytes)
            {
                return Err(Code::ContentUnsupported);
            }
            let claim =
                matches!(d.origin, DeliveryOrigin::Waiting { .. }).then_some(d.request_id.as_str());
            let row = self
                .writer
                .prompt_attachment(&d.log_key, &d.sender, attachment_id, claim)
                .await
                .map_err(|_| Code::RecordingBehind)?
                .ok_or(Code::BodyHashMismatch)?;
            if row.part != *part
                || u64::try_from(row.body.len()).ok() != Some(*bytes)
                || Sha512::digest(&row.body).to_vec() != row.hash
                || !matches_media(media_type, &row.body)
            {
                return Err(Code::BodyHashMismatch);
            }
            files.push(AgentAttachment {
                id: attachment_id.clone(),
                media_type: media_type.clone(),
                encoded: STANDARD.encode(row.body),
            });
        }
        Ok(files)
    }
}

#[cfg(test)]
#[path = "attachment_upload_test.rs"]
mod tests;
