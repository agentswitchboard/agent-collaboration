//! Ties an admitted chat to the Rex pane it runs in, on the word of the operating system and of
//! Rex, never on the word of the caller alone.
use crate::{
    binding_registry::{RexBindingRegistry, UncertainPaneClaim},
    domain::{
        OpenChat, RexBlockId, RexInstanceId, RexInteractiveHarness, RexServerUri, RexSessionId,
        RexUnavailableReason as Failure, VerifiedRexBinding, VerifiedRexTarget,
    },
    ports::{
        AdmittedSessionLookupPort, OpenChatPort, ProcessAncestors, ProcessIncarnationPort,
        ProcessStart, RexDeliveryPort, RexSessionKind,
    },
};
use router_clock::RuntimeClock;
use std::sync::Arc;
use workspace_ids::SessionRef;

#[derive(Clone)]
pub struct RexServices {
    /// Only interactive chats can be nudged, even when this is enabled.
    pub nudge_enabled: bool,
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

enum AnnouncedHarness {
    Running(i32, i64),
    NoneRunning,
    Unknown,
}

struct CheckedPane {
    instance: RexInstanceId,
    session: RexSessionId,
    pid: i32,
    started_at_ms: i64,
    program: String,
}

impl RexServices {
    pub(crate) async fn load_saved_panes(&self) -> Vec<(SessionRef, VerifiedRexBinding)> {
        self.registry
            .load(
                self.process.owner_uid(),
                self.admission.as_ref(),
                self.nudge_enabled,
            )
            .await
    }

    /// An unreadable pane store or process cannot establish that it is safe to resume.
    pub async fn live_terminal_status(&self, session: &SessionRef) -> LiveTerminalPresence {
        use LiveTerminalPresence::{Absent, Live, Unknown};
        let loaded = self
            .registry
            .ensure_loaded(
                self.process.owner_uid(),
                self.admission.as_ref(),
                self.nudge_enabled,
            )
            .await;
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
        if let Some(claim) = self.registry.uncertain_claim(session) {
            match self.recheck(session, &claim).await {
                Absent if self.registry.clear_uncertain(session, &claim) => {}
                Absent => return Unknown,
                Live => return Live,
                Unknown => return Unknown,
            }
        }
        if !loaded
            || self.registry.has_unreadable_panes()
            || self.registry.is_saved_pane_unreadable(session)
        {
            Unknown
        } else {
            Absent
        }
    }
    async fn recheck(
        &self,
        session: &SessionRef,
        original: &Arc<UncertainPaneClaim>,
    ) -> LiveTerminalPresence {
        use LiveTerminalPresence::{Absent, Live, Unknown};
        let mut claim = original.as_ref().clone();
        let status = match self.check_claim(session, &mut claim).await {
            Ok(()) => Live,
            Err(reason) if reason.leaves_presence_uncertain() => Unknown,
            Err(_) => return Absent,
        };
        if claim != **original {
            self.registry
                .update_uncertain(session, original, Some(claim));
        }
        status
    }

    fn pre_router_ancestors<'a>(&self, ancestors: &'a [i32]) -> &'a [i32] {
        match self.process.router_pid() {
            Some(router) => ancestors
                .split(|pid| *pid == router)
                .next()
                .unwrap_or_default(),
            None => ancestors,
        }
    }

    async fn find_announced_harness(
        &self,
        candidate_pids: &[i32],
        harness: RexInteractiveHarness,
    ) -> AnnouncedHarness {
        let Some(processes) = self.process.inspect_ancestors(candidate_pids).await else {
            return AnnouncedHarness::Unknown;
        };
        let uid = self.process.owner_uid();
        // ps need not preserve the caller-to-parent order.
        for &pid in candidate_pids {
            if let Some(process) = processes.iter().find(|p| p.program.pid == pid)
                && process.program.user_id == uid
                && harness.accepts(&process.program)
            {
                return AnnouncedHarness::Running(pid, process.started_at_ms);
            }
        }
        AnnouncedHarness::NoneRunning
    }

    async fn record_refusal(
        &self,
        session: SessionRef,
        reason: Failure,
        mut claim: UncertainPaneClaim,
    ) {
        if !reason.leaves_presence_uncertain() {
            self.registry.refuse(session, reason, None);
            return;
        }
        if claim.foreground.is_none()
            && claim.foreground_pid.is_none()
            && let Some(chain) = &claim.ancestors
        {
            match self
                .find_announced_harness(self.pre_router_ancestors(chain), claim.harness)
                .await
            {
                AnnouncedHarness::Running(pid, start) => {
                    claim.announced_harness = Some((pid, start))
                }
                AnnouncedHarness::NoneRunning => {
                    self.registry.refuse(session, reason, None);
                    return;
                }
                AnnouncedHarness::Unknown => {}
            }
        }
        self.registry.refuse(session, reason, Some(claim));
    }

    async fn check_claim(
        &self,
        session: &SessionRef,
        claim: &mut UncertainPaneClaim,
    ) -> Result<(), Failure> {
        let confirmed_run = claim.ancestors.is_some() && claim.admission_confirmed;
        if !claim.admission_confirmed {
            match self.admission.session_kind(session, claim.harness).await {
                Ok(RexSessionKind::NotKnown) => return Err(Failure::NotAdmitted),
                Ok(RexSessionKind::Managed | RexSessionKind::InteractiveAdmitted) => {
                    claim.admission_confirmed = true
                }
                Err(_) => {} // The pane can still prove absence.
            }
        }
        if let Some((pid, start)) = claim.foreground {
            match self.process.started_at(pid).await {
                ProcessStart::Gone => return Err(Failure::ChatNotInPane),
                ProcessStart::AtMs(actual) if actual.abs_diff(start) > 1000 => {
                    return Err(Failure::ChatNotInPane);
                }
                ProcessStart::NoAnswer if confirmed_run => return Err(Failure::ProcessUnknown),
                ProcessStart::AtMs(_) if confirmed_run => {
                    return self.confirm_chat(session, claim.harness, pid, start).await;
                }
                ProcessStart::NoAnswer | ProcessStart::AtMs(_) => {}
            }
        } else if let Some(pid) = claim.foreground_pid
            && self.process.started_at(pid).await == ProcessStart::Gone
        {
            return Err(Failure::ChatNotInPane);
        } else if claim.foreground_pid.is_none() {
            if let Some((pid, start)) = claim.announced_harness {
                match self.process.started_at(pid).await {
                    ProcessStart::Gone => return Err(Failure::ChatNotInPane),
                    ProcessStart::AtMs(actual) if actual.abs_diff(start) > 1000 => {
                        return Err(Failure::ChatNotInPane);
                    }
                    ProcessStart::AtMs(_) | ProcessStart::NoAnswer => {}
                }
            } else if let Some(chain) = &claim.ancestors {
                match self
                    .find_announced_harness(self.pre_router_ancestors(chain), claim.harness)
                    .await
                {
                    AnnouncedHarness::Running(pid, start) => {
                        claim.announced_harness = Some((pid, start))
                    }
                    AnnouncedHarness::NoneRunning => return Err(Failure::ChatNotInPane),
                    AnnouncedHarness::Unknown => {}
                }
            }
        }

        let target = claim.target.clone().ok_or(Failure::ProcessUnknown)?;
        // The announcing command can already have exited. Its missing ancestry
        // cannot disprove an otherwise plausible foreground program.
        let recovered = if claim.ancestors.is_none() {
            match self.process.with_ancestors(claim.peer_pid).await {
                ProcessAncestors::Known(chain) => Some(chain),
                ProcessAncestors::NoAnswer => None,
            }
        } else {
            None
        };
        let pane = self.check_pane(session, &target, claim).await?;
        if claim.ancestors.is_none() {
            let Some(chain) = recovered.filter(|chain| chain.contains(&pane.pid)) else {
                return Err(Failure::ProcessUnknown);
            };
            self.check_foreground_ancestry(&chain, pane.pid)?;
            claim.ancestors = Some(chain);
        }
        if !claim.admission_confirmed {
            return Err(Failure::AdmissionUnknown);
        }
        Ok(())
    }

    fn check_foreground_ancestry(&self, ancestors: &[i32], pid: i32) -> Result<(), Failure> {
        let Some(fg_index) = ancestors.iter().position(|&ancestor| ancestor == pid) else {
            return Err(Failure::ChatNotInPane);
        };
        if self.process.router_pid().is_some_and(|router_pid| {
            ancestors
                .get(..=fg_index)
                .is_some_and(|between| between.contains(&router_pid))
        }) {
            return Err(Failure::ChatNotInPane);
        }
        Ok(())
    }

    async fn confirm_chat(
        &self,
        session: &SessionRef,
        harness: RexInteractiveHarness,
        pid: i32,
        start: i64,
    ) -> Result<(), Failure> {
        match self.open_chat.open_chat(harness, pid, start).await {
            OpenChat::Is(other) if other != session.session_id => Err(Failure::OtherChatOpen),
            OpenChat::Is(_) | OpenChat::NeverTold => Ok(()),
            OpenChat::NoAnswer => Err(Failure::OpenChatUnknown),
        }
    }

    // Retain each piece of OS evidence before the next fallible observation.
    async fn check_pane(
        &self,
        session: &SessionRef,
        target: &VerifiedRexTarget,
        claim: &mut UncertainPaneClaim,
    ) -> Result<CheckedPane, Failure> {
        let (instance, uid) = self.delivery.server_status(target).await?;
        if uid != self.process.owner_uid() {
            return Err(Failure::InvalidPeer);
        }
        let pane = self.delivery.inspect(target).await?;
        let fg = self
            .delivery
            .process(target)
            .await?
            .ok_or(Failure::ChatNotInPane)?;
        if fg.pid <= 0 || fg.user_id != uid || !claim.harness.accepts(&fg) {
            return Err(Failure::OtherProgramInPane);
        }
        if let Some(chain) = &claim.ancestors {
            self.check_foreground_ancestry(chain, fg.pid)?;
        }
        claim.foreground_pid = Some(fg.pid);
        let start = match self.process.started_at(fg.pid).await {
            ProcessStart::Gone => return Err(Failure::ChatNotInPane),
            ProcessStart::NoAnswer => return Err(Failure::ProcessUnknown),
            ProcessStart::AtMs(start) => start,
        };
        if let Err(reason) = self
            .confirm_chat(session, claim.harness, fg.pid, start)
            .await
        {
            claim.foreground = Some((fg.pid, start));
            return Err(reason);
        }
        claim.foreground = None;
        Ok(CheckedPane {
            instance,
            session: pane,
            pid: fg.pid,
            started_at_ms: start,
            program: fg.name,
        })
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
        let target = parse_target(&request);
        let mut claim = UncertainPaneClaim {
            peer_pid: request.peer_pid,
            admission_confirmed: false,
            harness: request.harness,
            target: target.as_ref().ok().cloned(),
            ancestors: None,
            announced_harness: None,
            foreground: None,
            foreground_pid: None,
        };
        let ProcessAncestors::Known(ancestors) =
            services.process.with_ancestors(request.peer_pid).await
        else {
            services
                .record_refusal(session, Failure::ProcessUnknown, claim)
                .await;
            return Err(Failure::ProcessUnknown);
        };
        let kind = match services
            .admission
            .session_kind(&session, request.harness)
            .await
        {
            Ok(RexSessionKind::NotKnown) => return Err(Failure::NotAdmitted),
            Ok(kind) => kind,
            Err(_) => {
                claim.ancestors = Some(ancestors);
                services
                    .record_refusal(session, Failure::AdmissionUnknown, claim)
                    .await;
                return Err(Failure::AdmissionUnknown);
            }
        };
        claim.admission_confirmed = true;
        let refusal = kind.nudge_refusal(services.nudge_enabled);
        let result = if let Some(binding) = self.still_holds(&request, &ancestors).await {
            Ok(binding)
        } else {
            claim.ancestors = Some(ancestors);
            self.verify(&session, target, &mut claim).await
        };
        match result {
            Ok(binding) => {
                services
                    .registry
                    .record_presence(session, binding, refusal)
                    .await;
                refusal.map_or(Ok(()), Err)
            }
            Err(reason) => {
                services.record_refusal(session, reason, claim).await;
                Err(reason)
            }
        }
    }

    async fn verify(
        &self,
        session: &SessionRef,
        target: Result<VerifiedRexTarget, Failure>,
        claim: &mut UncertainPaneClaim,
    ) -> Result<VerifiedRexBinding, Failure> {
        let services = &self.services;
        let target = target?;
        let pane = services.check_pane(session, &target, claim).await?;
        if services.is_open_elsewhere(session, pane.pid).await {
            return Err(Failure::OpenInAnotherPane);
        }
        Ok(VerifiedRexBinding {
            binding_id: services.new_binding_id()?,
            target,
            harness: claim.harness,
            rex_session_id: pane.session,
            rex_instance_id: pane.instance,
            harness_pid: pane.pid,
            harness_started_at_ms: pane.started_at_ms,
            program_name: pane.program,
            owner_uid: services.process.owner_uid(),
            bound_at_ms: services.clock.utc_now().timestamp_millis(),
        })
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
        let harness_ancestry_ok = ancestors
            .iter()
            .position(|&pid| pid == live.harness_pid)
            .is_some_and(|harness_index| {
                !services.process.router_pid().is_some_and(|router_pid| {
                    ancestors
                        .get(..=harness_index)
                        .is_some_and(|between| between.contains(&router_pid))
                })
            });
        let holds = live.harness == request.harness
            && live.target.server.uri == request.server
            && live.target.rex_block_id.as_str() == request.block
            && harness_ancestry_ok
            && services.run_of(&live).await == BoundRun::StillRuns;
        holds.then_some(live)
    }
}

fn parse_target(request: &RexBindRequest<'_>) -> Result<VerifiedRexTarget, Failure> {
    Ok(VerifiedRexTarget {
        server: RexServerUri::parse(request.server).ok_or(Failure::ProtocolError("REX_SERVER"))?,
        rex_block_id: RexBlockId::parse(request.block)
            .ok_or(Failure::ProtocolError("REX_BLOCK"))?,
    })
}
