//! Ties an admitted chat to the Rex pane it runs in, on the word of the operating system and of
//! Rex, never on the word of the caller alone.
use crate::{
    binding_registry::RexBindingRegistry,
    domain::{
        OpenChat, RexBlockId, RexInteractiveHarness, RexServerUri, RexUnavailableReason as Failure,
        VerifiedRexBinding, VerifiedRexTarget,
    },
    ports::{
        AdmittedSessionLookupPort, OpenChatPort, ProcessIncarnationPort, ProcessStart,
        RexDeliveryPort, RexSessionKind,
    },
};
use router_clock::RuntimeClock;
use std::sync::Arc;
use workspace_ids::SessionRef;

#[derive(Clone)]
pub struct RexServices {
    pub registry: RexBindingRegistry,
    pub delivery: Arc<dyn RexDeliveryPort>,
    pub process: Arc<dyn ProcessIncarnationPort>,
    pub admission: Arc<dyn AdmittedSessionLookupPort>,
    pub open_chat: Arc<dyn OpenChatPort>,
    pub clock: Arc<dyn RuntimeClock>,
}
/// The run of the program in which a chat was bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BoundRun {
    StillRuns,
    Ended,
    Unknown,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LiveTerminalPresence {
    Live,
    Absent,
    Unknown,
}

impl RexServices {
    /// An unreadable pane store or process cannot establish that it is safe to resume.
    pub async fn live_terminal_status(&self, session: &SessionRef) -> LiveTerminalPresence {
        use LiveTerminalPresence::{Absent, Live, Unknown};
        let loaded = self.registry.ensure_loaded(self.process.owner_uid()).await;
        if let Some(binding) = self.registry.presence(session) {
            match self.run_of(&binding).await {
                BoundRun::Ended => {}
                BoundRun::Unknown => return Unknown,
                BoundRun::StillRuns => match self.open_chat_of(&binding).await {
                    OpenChat::Is(other) if other != session.session_id => {}
                    OpenChat::NoAnswer => return Unknown,
                    OpenChat::Is(_) | OpenChat::NeverTold => return Live,
                },
            }
        }
        if !loaded
            || self.registry.has_unreadable_panes()
            || self.registry.is_presence_unknown(session)
        {
            Unknown
        } else {
            Absent
        }
    }
    /// The same run of the program, or another one: the system reuses process numbers.
    pub(crate) async fn run_of(&self, binding: &VerifiedRexBinding) -> BoundRun {
        match self.process.started_at(binding.harness_pid).await {
            ProcessStart::AtMs(start) if start.abs_diff(binding.harness_started_at_ms) <= 1000 => {
                BoundRun::StillRuns
            }
            ProcessStart::AtMs(_) | ProcessStart::Gone => BoundRun::Ended,
            ProcessStart::NoAnswer => BoundRun::Unknown,
        }
    }
    pub(crate) async fn open_chat_of(&self, binding: &VerifiedRexBinding) -> OpenChat {
        self.open_chat
            .open_chat(
                binding.harness,
                binding.harness_pid,
                binding.harness_started_at_ms,
            )
            .await
    }
    /// The owner opened another chat in the pane. When it is admitted, the pane is its own now.
    pub(crate) async fn hand_over(&self, from: &SessionRef, binding: &VerifiedRexBinding) {
        let OpenChat::Is(session_id) = self.open_chat_of(binding).await else {
            return;
        };
        let session = SessionRef {
            machine_id: from.machine_id.clone(),
            session_id,
        };
        if session == *from
            || !matches!(
                self.admission
                    .is_admitted_interactive_session(&session, binding.harness)
                    .await,
                Ok(true)
            )
            || self.is_open_elsewhere(&session, binding.harness_pid).await
        {
            return;
        }
        if let Ok(binding_id) = self.new_binding_id() {
            let binding = VerifiedRexBinding {
                binding_id,
                bound_at_ms: self.clock.utc_now().timestamp_millis(),
                ..binding.clone()
            };
            self.registry.bind(session, binding).await;
        }
    }
    /// Whether the chat is bound to another run that still lives and may still show it.
    async fn is_open_elsewhere(&self, session: &SessionRef, pid: i32) -> bool {
        let Some(live) = self.registry.presence(session) else {
            return false;
        };
        live.harness_pid != pid
            && self.run_of(&live).await != BoundRun::Ended
            && !matches!(self.open_chat_of(&live).await, OpenChat::Is(open) if open != session.session_id)
    }
    fn new_binding_id(&self) -> Result<uuid::Uuid, Failure> {
        let now = self.clock.utc_now();
        let timestamp = uuid::Timestamp::from_unix(
            uuid::ContextV7::new(),
            now.timestamp()
                .try_into()
                .map_err(|_| Failure::ProtocolError("clock"))?,
            now.timestamp_subsec_nanos(),
        );
        Ok(uuid::Uuid::new_v7(timestamp))
    }
}
#[derive(Clone)]
pub struct RexBindingRegistrar {
    pub services: RexServices,
    /// Controls nudges only. Checking terminal ownership remains mandatory.
    pub enabled: bool,
}
pub struct RexBindRequest<'a> {
    pub session: SessionRef,
    pub harness: RexInteractiveHarness,
    pub server: &'a str,
    pub block: &'a str,
    pub peer_uid: u32,
    pub peer_pid: i32,
}
impl RexBindingRegistrar {
    /// Binds the chat to its pane, or leaves a binding alone that still holds. A chat that asks
    /// from Rex and is not bound is remembered with the reason.
    pub async fn bind(&self, request: RexBindRequest<'_>) -> Result<(), Failure> {
        let services = &self.services;
        let session = request.session.clone();
        if request.peer_uid != services.process.owner_uid() || request.peer_pid <= 0 {
            return Err(Failure::InvalidPeer);
        }
        // First, because the command that asks may end at any moment.
        let ancestors = services.process.with_ancestors(request.peer_pid).await;
        if services
            .process
            .router_pid()
            .is_some_and(|pid| ancestors.contains(&pid))
        {
            // A child launched by this Router can inherit its own pane environment.
            return Err(Failure::ChatNotInPane);
        }
        let refusal = match services
            .admission
            .session_kind(&session, request.harness)
            .await
        {
            Ok(RexSessionKind::InteractiveAdmitted) => {
                (!self.enabled).then_some(Failure::FeatureDisabled)
            }
            Ok(RexSessionKind::Managed) => Some(Failure::NotAdmitted),
            Ok(RexSessionKind::NotKnown) => return Err(Failure::NotAdmitted),
            Err(_) => {
                services.registry.refuse(session, Failure::AdmissionUnknown);
                return Err(Failure::AdmissionUnknown);
            }
        };
        let binding = if let Some(binding) = self.still_holds(&request, &ancestors).await {
            binding
        } else {
            match self.check_pane(&request, &ancestors).await {
                Ok(binding) => binding,
                Err(reason) => {
                    services.registry.refuse(session, reason);
                    return Err(reason);
                }
            }
        };
        services
            .registry
            .record_presence(session, binding, refusal)
            .await;
        refusal.map_or(Ok(()), Err)
    }

    /// The same pane and the same run of the program, in which the caller runs. Rex ends its
    /// panes' programs when it restarts, so this needs no question to Rex.
    async fn still_holds(
        &self,
        request: &RexBindRequest<'_>,
        ancestors: &[i32],
    ) -> Option<VerifiedRexBinding> {
        let services = &self.services;
        let live = services.registry.presence(&request.session)?;
        let holds = live.harness == request.harness
            && live.target.server.uri == request.server
            && live.target.rex_block_id.as_str() == request.block
            && ancestors.contains(&live.harness_pid)
            && services.run_of(&live).await == BoundRun::StillRuns;
        holds.then_some(live)
    }

    async fn check_pane(
        &self,
        request: &RexBindRequest<'_>,
        ancestors: &[i32],
    ) -> Result<VerifiedRexBinding, Failure> {
        let services = &self.services;
        let owner_uid = services.process.owner_uid();
        let target = VerifiedRexTarget {
            server: RexServerUri::parse(request.server)
                .ok_or(Failure::ProtocolError("REX_SERVER"))?,
            rex_block_id: RexBlockId::parse(request.block)
                .ok_or(Failure::ProtocolError("REX_BLOCK"))?,
        };
        let (rex_instance_id, uid) = services.delivery.server_status(&target).await?;
        if uid != owner_uid {
            return Err(Failure::InvalidPeer);
        }
        let rex_session_id = services.delivery.inspect(&target).await?;
        let fg = services
            .delivery
            .process(&target)
            .await?
            .ok_or(Failure::ChatNotInPane)?;
        if fg.pid <= 0 || fg.user_id != owner_uid || !request.harness.accepts(&fg) {
            return Err(Failure::OtherProgramInPane);
        }
        if !ancestors.contains(&fg.pid) {
            return Err(Failure::ChatNotInPane);
        }
        let harness_started_at_ms = match services.process.started_at(fg.pid).await {
            ProcessStart::AtMs(start) => start,
            ProcessStart::Gone => return Err(Failure::ChatNotInPane),
            ProcessStart::NoAnswer => return Err(Failure::ProcessUnknown),
        };
        // A command can carry the name of a chat that the program in the pane does not show: one
        // that another program below it started, or that the owner left with `/clear`.
        match services
            .open_chat
            .open_chat(request.harness, fg.pid, harness_started_at_ms)
            .await
        {
            OpenChat::Is(open) if open != request.session.session_id => {
                return Err(Failure::OtherChatOpen);
            }
            OpenChat::Is(_) | OpenChat::NeverTold => {}
            OpenChat::NoAnswer => return Err(Failure::OpenChatUnknown),
        }
        if services.is_open_elsewhere(&request.session, fg.pid).await {
            return Err(Failure::OpenInAnotherPane);
        }
        Ok(VerifiedRexBinding {
            binding_id: services.new_binding_id()?,
            target,
            harness: request.harness,
            rex_session_id,
            rex_instance_id,
            harness_pid: fg.pid,
            harness_started_at_ms,
            program_name: fg.name,
            owner_uid,
            bound_at_ms: services.clock.utc_now().timestamp_millis(),
        })
    }
}
