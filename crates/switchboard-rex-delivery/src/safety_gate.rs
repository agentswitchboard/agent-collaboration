use super::{QuietProbe, RexSessionNudgeState};
use crate::{
    domain::{
        ComposerState, ReadyInputLine, RexFallbackConfig, RexNudgeOutcome as Outcome,
        RexSkipReason as Skip, RexUnavailableReason as Failure, VerifiedRexBinding,
    },
    registrar::RexServices,
};
use std::time::Duration;
use workspace_ids::SessionRef;

/// Why the pane or the program of a saved binding no longer exists, or `None` while it may.
pub(super) async fn pane_is_gone(
    services: &RexServices,
    binding: &VerifiedRexBinding,
) -> Option<Outcome> {
    if !program_still_runs(services, binding).await {
        return Some(Skip::HarnessExitedOrReused.into());
    }
    match services.delivery.server_status(&binding.target).await {
        Ok((instance, _)) if instance != binding.rex_instance_id => {
            return Some(Failure::ServerRestarted.into());
        }
        Ok(_) => {}
        Err(_) => return None,
    }
    match services.delivery.inspect(&binding.target).await {
        Ok(session) => (session != binding.rex_session_id).then(|| Failure::BlockClosed.into()),
        Err(Failure::BlockClosed) => Some(Failure::BlockClosed.into()),
        Err(_) => None,
    }
}

/// The same run of the program: the operating system reuses process numbers.
async fn program_still_runs(services: &RexServices, binding: &VerifiedRexBinding) -> bool {
    services
        .process
        .started_at_ms(binding.harness_pid)
        .await
        .is_some_and(|start| start.abs_diff(binding.harness_started_at_ms) <= 1000)
}

impl RexSessionNudgeState {
    pub(super) async fn guard(
        &mut self,
        services: &RexServices,
        session: &SessionRef,
        binding: &VerifiedRexBinding,
        config: &RexFallbackConfig,
    ) -> Result<ReadyInputLine, Outcome> {
        if !services
            .admission
            .is_admitted_interactive_session(session, binding.harness)
            .await
            .map_err(|_| Failure::AdmissionUnknown)?
        {
            return Err(Failure::NotAdmitted.into());
        }
        let target = &binding.target;
        let (instance, uid) = services.delivery.server_status(target).await?;
        if instance != binding.rex_instance_id {
            return Err(Failure::ServerRestarted.into());
        }
        if uid != binding.owner_uid || uid != services.process.owner_uid() {
            return Err(Failure::InvalidPeer.into());
        }
        let sid = services.delivery.inspect(target).await?;
        if sid != binding.rex_session_id {
            return Err(Failure::BlockClosed.into());
        }
        let terminal = services.delivery.terminal_state(target).await?;
        if terminal.canonical && !terminal.echo {
            return Err(Skip::PasswordPrompt.into());
        }
        if terminal.canonical && terminal.echo && terminal.signals {
            return Err(Skip::CookedShellMode.into());
        }
        if terminal.keyboard_disabled {
            return Err(Skip::KeyboardDisabled.into());
        }
        for (owner, status) in terminal.statuses {
            if owner.is_some_and(|pid| pid != binding.harness_pid) {
                continue;
            }
            match status.as_str() {
                "blocked" => return Err(Skip::BlockedOnUserPrompt.into()),
                "idle" | "working" | "done" | "error" => {}
                _ => return Err(Skip::UnknownProgramStatus.into()),
            }
        }
        if !program_still_runs(services, binding).await {
            return Err(Skip::HarnessExitedOrReused.into());
        }
        let fg = services
            .delivery
            .process(target)
            .await?
            .ok_or(Skip::PaneExited)?;
        if fg.pid != binding.harness_pid {
            return Err(Skip::ForegroundPidMismatch.into());
        }
        if fg.user_id != uid {
            return Err(Skip::ForegroundUidMismatch.into());
        }
        if crate::domain::RexInteractiveHarness::is_shell(&fg.name) {
            return Err(Skip::ShellInForeground.into());
        }
        if !binding.still_runs(&fg) {
            return Err(Skip::HarnessNameMismatch.into());
        }
        let focused = services.delivery.focused(target, &sid).await?;
        let clients = services.delivery.clients(target, &sid).await?;
        let watched = focused
            && clients.iter().any(|client| {
                client.connection_state.as_deref() != Some("lost")
                    && !matches!(client.kind.as_deref(), Some("agent" | "cli"))
            });
        if watched && config.skip_when_focused {
            return Err(Skip::FocusedByClient.into());
        }
        // Asked in every pane, looked at or not, and last: what stands in the input line would be
        // sent together with our line, and each later question is time in which a key can arrive.
        let line = match services
            .delivery
            .probe_composer(target, binding.harness)
            .await?
        {
            ComposerState::Empty => ReadyInputLine::Empty,
            ComposerState::HoldsOurLine(kind) => ReadyInputLine::HoldsOurLine(kind),
            ComposerState::NonEmpty => return Err(Skip::ComposerNonEmpty.into()),
            ComposerState::ProgramWorking => return Err(Skip::ProgramWorking.into()),
            ComposerState::Unrecognized => return Err(Skip::ComposerUnrecognized.into()),
        };
        if watched {
            let now = services.clock.monotonic_now();
            let probe = self
                .pending_quiet_probe
                .get_or_insert(QuietProbe { started_at: now });
            let due =
                probe.started_at + Duration::from_secs(config.focused_quiet_window_secs.max(1));
            if now < due {
                self.deadline = Some(due);
                return Err(Skip::QuietWindowPending.into());
            }
        }
        if !services
            .registry
            .get(session)
            .is_some_and(|live| live.binding_id == binding.binding_id)
        {
            return Err(Failure::NoBinding.into());
        }
        Ok(line)
    }
}
