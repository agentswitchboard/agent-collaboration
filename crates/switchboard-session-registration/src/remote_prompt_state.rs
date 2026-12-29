//! Live prompt ownership. Durable operation rows prevent redispatch after restart.
use central_link_protocol::session_remote_ops_rpc::{
    DeliverRemotePromptOutcome, DeliverRemotePromptOutcomeReply, ExecutePromptSessionReply,
    PromptRemoteSessionRefusal as Refusal, PromptSession, REMOTE_PROMPT_PART_MAX_BYTES,
    ReadPromptPart, ReadPromptPartReply, RemoteOutputUnavailable, RemotePromptDelivery,
    RemotePromptOutcome, RemotePromptPart, RemotePromptPayload, StagePromptPart,
};
use collaboration_protocol::{MAX_CONTROL_FRAME_BYTES, MessageText};
use router_clock::ClockInstant;
use sha2::{Digest, Sha512};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::Duration,
};
use tokio::sync::watch;
use workspace_ids::{CentralSessionId, SessionId, SessionOperationId, SessionRef};

const MAX_RETAINED_SETTLEMENTS: usize = 256;
const MAX_REMEMBERED_EVICTIONS: usize = 4096;
const STAGE_ABANDON_TTL: Duration = Duration::from_secs(300);

pub(super) fn digest(text: &str) -> String {
    format!("{:x}", Sha512::digest(text.as_bytes()))
}

pub(super) fn part_at(text: &str, offset: usize) -> Option<(RemotePromptPart, Option<u32>)> {
    let rest = text.get(offset..)?;
    let size = rest.floor_char_boundary(REMOTE_PROMPT_PART_MAX_BYTES);
    let next = if size == rest.len() {
        None
    } else {
        Some(u32::try_from(offset + size).ok()?)
    };
    Some((rest.get(..size)?.to_owned().try_into().ok()?, next))
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct PromptIdentity {
    caller: CentralSessionId,
    target: SessionId,
    digest: String,
    total_bytes: usize,
    effort: Option<String>,
    delivery: RemotePromptDelivery,
}

impl PromptIdentity {
    fn from_request(request: &PromptSession) -> Self {
        let (total_bytes, hash) = match &request.payload {
            RemotePromptPayload::Inline { text } => (text.as_str().len(), digest(text.as_str())),
            RemotePromptPayload::Staged {
                total_bytes,
                sha512,
            } => (*total_bytes as usize, sha512.clone()),
        };
        Self {
            caller: request.caller_central_session_id.clone(),
            target: request.target_session_id.clone(),
            digest: hash,
            total_bytes,
            effort: request.effort.clone(),
            delivery: request.delivery,
        }
    }
}

struct StagedText {
    caller: CentralSessionId,
    text: String,
    total_bytes: usize,
    sha512: String,
    updated_at: ClockInstant,
}

enum TargetPromptState {
    Staged(StagedText),
    Loading(PromptIdentity),
    Dispatched(PromptIdentity),
    Settled {
        identity: PromptIdentity,
        outcome: RetainedAnswer,
        fully_delivered: bool,
    },
}

pub(super) enum RetainedAnswer {
    Steered(Option<String>),
    Completed { stop_reason: String, text: String },
    Unavailable(RemoteOutputUnavailable),
    Failed(String),
    LimitExceeded,
    Unknown,
}

impl RetainedAnswer {
    pub(super) fn first_part(&self) -> RemotePromptOutcome {
        match self {
            Self::Completed { stop_reason, text } => {
                if text.len() > MAX_CONTROL_FRAME_BYTES {
                    return RemotePromptOutcome::OutputLimitExceeded {};
                }
                let Some((first_chunk, next_offset)) = part_at(text, 0) else {
                    return RemotePromptOutcome::OutcomeUnknown {};
                };
                let Ok(total_bytes) = u32::try_from(text.len()) else {
                    return RemotePromptOutcome::OutputLimitExceeded {};
                };
                RemotePromptOutcome::Completed {
                    stop_reason: stop_reason.clone(),
                    total_bytes,
                    first_chunk,
                    next_offset,
                }
            }
            Self::Steered(turn_approver) => RemotePromptOutcome::Steered {
                turn_approver: turn_approver.clone(),
            },
            Self::Unavailable(reason) => RemotePromptOutcome::OutputUnavailable { reason: *reason },
            Self::Failed(message) => RemotePromptOutcome::Failed {
                message: message.clone(),
            },
            Self::LimitExceeded => RemotePromptOutcome::OutputLimitExceeded {},
            Self::Unknown => RemotePromptOutcome::OutcomeUnknown {},
        }
    }
}

#[derive(Default)]
pub(super) struct TargetPrompts {
    link: Option<switchboard_message_system::RegisteredWorkLink>,
    entries: HashMap<SessionOperationId, TargetPromptState>,
    settled: VecDeque<SessionOperationId>,
    // Only IDs survive eviction. Reconnecting keeps this history, restarting clears it.
    evicted: HashSet<SessionOperationId>,
    eviction_order: VecDeque<SessionOperationId>,
}

impl TargetPrompts {
    pub(super) fn was_evicted(&self, id: &SessionOperationId) -> bool {
        self.evicted.contains(id)
    }

    pub(super) fn check_link(&mut self, link: &switchboard_message_system::RegisteredWorkLink) {
        if self.link.as_ref() != Some(link) {
            self.disconnect();
            self.link = Some(link.clone());
        }
    }
    pub(super) fn disconnect(&mut self) {
        self.entries
            .retain(|_, state| !matches!(state, TargetPromptState::Staged(_)));
    }

    fn prune(&mut self, now: ClockInstant) {
        self.entries.retain(|_,state|!matches!(state,TargetPromptState::Staged(stage) if stage.updated_at.after(STAGE_ABANDON_TTL)<=now));
    }

    pub(super) fn stage(
        &mut self,
        part: StagePromptPart,
        now: ClockInstant,
    ) -> Result<(), Refusal> {
        use TargetPromptState::{Dispatched, Loading, Settled, Staged};
        self.prune(now);
        let offset = part.offset as usize;
        let total = part.total_bytes as usize;
        let chunk = part.chunk.as_str();
        if chunk.is_empty()
            || total > MAX_CONTROL_FRAME_BYTES
            || offset.saturating_add(chunk.len()) > total
            || part.sha512.len() != 128
            || !part.sha512.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err(Refusal::InvalidPayload {});
        }
        if offset != 0 && !self.entries.contains_key(&part.operation_id) {
            return Err(Refusal::StagedPromptMissing {});
        }
        let entry = self.entries.entry(part.operation_id).or_insert_with(|| {
            Staged(StagedText {
                caller: part.caller_central_session_id.clone(),
                text: String::new(),
                total_bytes: total,
                sha512: part.sha512.clone(),
                updated_at: now,
            })
        });
        let stage = match entry {
            Staged(stage) => stage,
            Loading(id) | Dispatched(id) | Settled { identity: id, .. } => {
                return if id.caller == part.caller_central_session_id
                    && id.digest == part.sha512
                    && id.total_bytes == total
                {
                    Ok(())
                } else {
                    Err(Refusal::OperationConflict {})
                };
            }
        };
        if stage.caller != part.caller_central_session_id
            || stage.total_bytes != total
            || stage.sha512 != part.sha512
        {
            return Err(Refusal::OperationConflict {});
        }
        if offset == stage.text.len() {
            stage.text.push_str(chunk);
        } else if stage.text.get(offset..offset + chunk.len()) != Some(chunk) {
            return Err(Refusal::InvalidPayload {});
        }
        stage.updated_at = now;
        Ok(())
    }

    /// Check repeats before standing. Closing a session does not hide its previous result.
    pub(super) fn repeat(
        &mut self,
        request: &PromptSession,
        now: ClockInstant,
    ) -> Result<Option<ExecutePromptSessionReply>, Refusal> {
        use TargetPromptState::{Dispatched, Loading, Settled, Staged};
        self.prune(now);
        let Some(entry) = self.entries.get(&request.operation_id) else {
            return Ok(None);
        };
        let identity = PromptIdentity::from_request(request);
        match entry {
            Staged(stage) => {
                if stage.caller != identity.caller
                    || !matches!(request.payload, RemotePromptPayload::Staged { .. })
                {
                    return Err(Refusal::OperationConflict {});
                }
                if stage.sha512 != identity.digest || stage.total_bytes != identity.total_bytes {
                    return Err(Refusal::InvalidPayload {});
                }
                Ok(None)
            }
            Loading(id) | Dispatched(id) | Settled { identity: id, .. } if id != &identity => {
                Err(Refusal::OperationConflict {})
            }
            Loading(_) | Dispatched(_) => Ok(Some(ExecutePromptSessionReply::Accepted {
                operation_id: request.operation_id.clone(),
            })),
            Settled { outcome, .. } => Ok(Some(ExecutePromptSessionReply::Settled {
                outcome: outcome.first_part(),
            })),
        }
    }

    pub(super) fn validated_text(&self, request: &PromptSession) -> Result<MessageText, Refusal> {
        let text = match &request.payload {
            RemotePromptPayload::Inline { text } => text.as_str(),
            RemotePromptPayload::Staged {
                total_bytes,
                sha512,
            } => {
                let Some(TargetPromptState::Staged(stage)) =
                    self.entries.get(&request.operation_id)
                else {
                    return Err(Refusal::StagedPromptMissing {});
                };
                if stage.caller != request.caller_central_session_id {
                    return Err(Refusal::OperationConflict {});
                }
                if stage.text.len() != *total_bytes as usize
                    || stage.total_bytes != stage.text.len()
                    || stage.sha512 != *sha512
                    || digest(&stage.text) != *sha512
                {
                    return Err(Refusal::InvalidPayload {});
                }
                &stage.text
            }
        };
        MessageText::try_from(text.to_owned()).map_err(|_| Refusal::InvalidPayload {})
    }

    pub(super) fn start(&mut self, request: &PromptSession, native: bool) {
        let identity = PromptIdentity::from_request(request);
        let state = if native {
            TargetPromptState::Dispatched(identity)
        } else {
            TargetPromptState::Loading(identity)
        };
        self.entries.insert(request.operation_id.clone(), state);
    }

    pub(super) fn dispatched(&mut self, id: &SessionOperationId) {
        if let Some(state) = self.entries.get_mut(id)
            && let TargetPromptState::Loading(identity) = state
        {
            *state = TargetPromptState::Dispatched(identity.clone());
        }
    }

    pub(super) fn settle(
        &mut self,
        id: &SessionOperationId,
        answer: RetainedAnswer,
    ) -> Option<RemotePromptOutcome> {
        use TargetPromptState::{Dispatched, Loading, Settled, Staged};
        let state = self.entries.get_mut(id)?;
        let identity = match state {
            Loading(identity) | Dispatched(identity) => identity.clone(),
            Settled { .. } | Staged(_) => return None,
        };
        let outcome = match answer {
            RetainedAnswer::Completed { ref text, .. } if text.len() > MAX_CONTROL_FRAME_BYTES => {
                RetainedAnswer::LimitExceeded
            }
            other => other,
        };
        let first = outcome.first_part();
        *state = Settled {
            identity,
            outcome,
            fully_delivered: false,
        };
        self.settled.push_back(id.clone());
        self.trim_delivered();
        Some(first)
    }

    fn trim_delivered(&mut self) {
        use TargetPromptState::Settled;
        while self.settled.len() > MAX_RETAINED_SETTLEMENTS {
            let Some(position) = self.settled.iter().position(|key| {
                matches!(
                    self.entries.get(key),
                    Some(Settled {
                        fully_delivered: true,
                        ..
                    })
                )
            }) else {
                break;
            };
            if let Some(old) = self.settled.remove(position) {
                self.entries.remove(&old);
                if self.evicted.insert(old.clone()) {
                    self.eviction_order.push_back(old);
                    if self.eviction_order.len() > MAX_REMEMBERED_EVICTIONS
                        && let Some(expired) = self.eviction_order.pop_front()
                    {
                        self.evicted.remove(&expired);
                    }
                }
            }
        }
    }

    pub(super) fn delivered(&mut self, id: &SessionOperationId) {
        if let Some(TargetPromptState::Settled {
            fully_delivered, ..
        }) = self.entries.get_mut(id)
        {
            *fully_delivered = true;
            self.trim_delivered();
        }
    }

    pub(super) fn contains(&self, id: &SessionOperationId) -> bool {
        self.entries.contains_key(id)
    }
    pub(super) fn read(&self, request: &ReadPromptPart) -> ReadPromptPartReply {
        use TargetPromptState::{Dispatched, Loading, Settled, Staged};
        let unavailable = ReadPromptPartReply::OutputUnavailable {
            reason: RemoteOutputUnavailable::NotRetained,
        };
        let Some(entry) = self.entries.get(&request.operation_id) else {
            return unavailable;
        };
        let caller = match entry {
            Staged(stage) => &stage.caller,
            Loading(id) | Dispatched(id) | Settled { identity: id, .. } => &id.caller,
        };
        if caller != &request.caller_central_session_id {
            return ReadPromptPartReply::Refused {
                reason: Refusal::OperationConflict {},
            };
        }
        let Settled {
            outcome: RetainedAnswer::Completed { text, .. },
            ..
        } = entry
        else {
            return unavailable;
        };
        Self::text_part(text, request.offset)
    }
    pub(super) fn text_part(text: &str, offset: u32) -> ReadPromptPartReply {
        let unavailable = ReadPromptPartReply::OutputUnavailable {
            reason: RemoteOutputUnavailable::NotRetained,
        };
        let Some((chunk, next_offset)) =
            part_at(text, offset as usize).filter(|_| (offset as usize) < text.len())
        else {
            return ReadPromptPartReply::Refused {
                reason: Refusal::InvalidPayload {},
            };
        };
        let Ok(total_bytes) = u32::try_from(text.len()) else {
            return unavailable;
        };
        ReadPromptPartReply::Part {
            chunk,
            offset,
            total_bytes,
            next_offset,
        }
    }
}

#[derive(Default)]
pub(super) struct CallerPromptWaiters(HashMap<SessionOperationId, Waiting>);

struct Waiting {
    target: SessionRef,
    sender: watch::Sender<Option<RemotePromptOutcome>>,
}

impl CallerPromptWaiters {
    pub(super) fn register(
        &mut self,
        id: SessionOperationId,
        target: SessionRef,
    ) -> Result<watch::Receiver<Option<RemotePromptOutcome>>, Refusal> {
        self.0
            .retain(|_, waiter| waiter.sender.receiver_count() != 0);
        if self.0.contains_key(&id) {
            return Err(Refusal::OperationConflict {});
        }
        let (sender, receiver) = watch::channel(None);
        self.0.insert(id, Waiting { target, sender });
        Ok(receiver)
    }

    pub(super) fn deliver(
        &mut self,
        push: DeliverRemotePromptOutcome,
    ) -> DeliverRemotePromptOutcomeReply {
        if let Some(waiter) = self.0.get(&push.operation_id) {
            if waiter.target != push.target {
                return DeliverRemotePromptOutcomeReply::TargetMismatch {};
            }
            let _ = waiter.sender.send(Some(push.outcome));
            self.0.remove(&push.operation_id);
        }
        DeliverRemotePromptOutcomeReply::Delivered {}
    }

    pub(super) fn finish(
        &mut self,
        id: &SessionOperationId,
        receiver: &watch::Receiver<Option<RemotePromptOutcome>>,
    ) {
        if self
            .0
            .get(id)
            .is_some_and(|entry| entry.sender.subscribe().same_channel(receiver))
        {
            self.0.remove(id);
        }
    }
}

#[cfg(test)]
#[path = "remote_prompt_state_test.rs"]
mod tests;
