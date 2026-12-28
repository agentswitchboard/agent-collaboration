//! What must hold before the Router types into a pane, and the typing itself.
use super::{QuietProbe, RexSessionNudgeState};
use crate::{
    domain::{
        ComposerState, OpenChat, ReadyInputLine, ReadyPane, RexFallbackConfig,
        RexInteractiveHarness, RexKeys, RexNudgeKind, RexNudgeOutcome as Outcome,
        RexSkipReason as Skip, RexUnavailableReason as Failure, VerifiedRexBinding,
    },
    ports::TerminalState,
    registrar::{BoundRun, RexServices},
};
use std::time::Duration;
use workspace_ids::SessionRef;

/// Cursor draws a paste within a few of these looks.
const LOOKS_FOR_TYPED_LINE: u32 = 20;
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// Why the pane or the program of a saved binding no longer exists, or `None` while it may.
pub(super) async fn pane_is_gone(
    services: &RexServices,
    binding: &VerifiedRexBinding,
) -> Option<Outcome> {
    if services.run_of(binding).await == BoundRun::Ended {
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

/// The program rests only when it says so itself: `idle` or `done`. Claude, Codex and Antigravity
/// say it to Rex. Cursor says nothing, and shows it in its input line instead.
fn rests(terminal: &TerminalState, binding: &VerifiedRexBinding) -> Result<(), Skip> {
    let mut told = binding.harness == RexInteractiveHarness::Cursor;
    for (owner, status) in &terminal.statuses {
        if owner.is_some_and(|pid| pid != binding.harness_pid) {
            continue;
        }
        match status.as_str() {
            "blocked" => return Err(Skip::BlockedOnUserPrompt),
            "working" => return Err(Skip::ProgramWorking),
            "error" => return Err(Skip::StoppedWithError),
            "idle" | "done" => told |= owner.is_some(),
            _ => return Err(Skip::UnknownProgramStatus),
        }
    }
    if told {
        Ok(())
    } else {
        Err(Skip::ProgramWorking)
    }
}

/// One look at everything, from what changes least to what can change at any moment. The input
/// line comes last: what stands in it would be sent together with our line, and each later
/// question is time in which a key can arrive.
struct Look {
    watched: bool,
    composer: ComposerState,
}
async fn look(
    services: &RexServices,
    session: &SessionRef,
    binding: &VerifiedRexBinding,
    config: &RexFallbackConfig,
) -> Result<Look, Outcome> {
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
    match services.run_of(binding).await {
        BoundRun::StillRuns => {}
        BoundRun::Ended => return Err(Skip::HarnessExitedOrReused.into()),
        BoundRun::Unknown => return Err(Failure::ProcessUnknown.into()),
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
    if RexInteractiveHarness::is_shell(&fg.name) {
        return Err(Skip::ShellInForeground.into());
    }
    if !binding.still_runs(&fg) {
        return Err(Skip::HarnessNameMismatch.into());
    }
    let terminal = services.delivery.terminal_state(target).await?;
    if terminal.canonical {
        return Err(if terminal.echo {
            Skip::CookedShellMode.into()
        } else {
            Skip::PasswordPrompt.into()
        });
    }
    if terminal.keyboard_disabled {
        return Err(Skip::KeyboardDisabled.into());
    }
    rests(&terminal, binding)?;
    match services.open_chat_of(binding).await {
        OpenChat::Is(open) if open != session.session_id => {
            return Err(Skip::OtherChatOpen.into());
        }
        OpenChat::Is(_) | OpenChat::NeverTold => {}
        OpenChat::NoAnswer => return Err(Skip::OpenChatUnknown.into()),
    }
    let composer = services
        .delivery
        .probe_composer(target, binding.harness)
        .await?;
    Ok(Look { watched, composer })
}

impl RexSessionNudgeState {
    pub(super) async fn guard(
        &mut self,
        services: &RexServices,
        session: &SessionRef,
        binding: &VerifiedRexBinding,
        config: &RexFallbackConfig,
    ) -> Result<ReadyPane, Outcome> {
        let Look { watched, composer } = look(services, session, binding, config).await?;
        let line = match composer {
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
        Ok(ReadyPane { line, watched })
    }
}

/// Types our line and answers which one was submitted: an earlier one that still stands there
/// needs only its Enter.
pub(super) async fn submit(
    services: &RexServices,
    session: &SessionRef,
    binding: &VerifiedRexBinding,
    config: &RexFallbackConfig,
    pane: ReadyPane,
    kind: RexNudgeKind,
) -> Result<RexNudgeKind, Outcome> {
    let (rex, target) = (&services.delivery, &binding.target);
    match (pane.line, binding.harness) {
        (ReadyInputLine::HoldsOurLine(typed), _) => {
            rex.type_keys(target, RexKeys::Enter).await?;
            Ok(typed)
        }
        (
            ReadyInputLine::Empty,
            RexInteractiveHarness::Antigravity
            | RexInteractiveHarness::Claude
            | RexInteractiveHarness::Codex,
        ) => {
            rex.type_keys(target, RexKeys::LineAndEnter(kind)).await?;
            Ok(kind)
        }
        // Cursor takes an Enter in the same write as a paste for a line break. So Enter comes in
        // a write of its own, after another look at everything that found our line alone.
        // Otherwise the line stays: a key that removes it could as well remove the owner's text.
        (ReadyInputLine::Empty, RexInteractiveHarness::Cursor) => {
            rex.type_keys(target, RexKeys::Line(kind)).await?;
            let again = look_again(services, session, binding, config, kind).await;
            // Whoever came to the pane meanwhile may be about to type. The next try waits for
            // the quiet time then, as in every pane that somebody looks at.
            if !again.is_some_and(|look| pane.watched || !look.watched) {
                tracing::warn!(
                    block = target.block().as_str(),
                    "our line stays unsent in a Cursor pane"
                );
                return Err(Failure::LineLeftUnsent.into());
            }
            rex.type_keys(target, RexKeys::Enter).await?;
            Ok(kind)
        }
    }
}

/// The look at everything that finds our line alone in the input line.
async fn look_again(
    services: &RexServices,
    session: &SessionRef,
    binding: &VerifiedRexBinding,
    config: &RexFallbackConfig,
    kind: RexNudgeKind,
) -> Option<Look> {
    let ours = ComposerState::HoldsOurLine(kind);
    for _ in 0..LOOKS_FOR_TYPED_LINE {
        let drawn = services
            .delivery
            .probe_composer(&binding.target, binding.harness);
        match drawn.await {
            Ok(composer) if composer == ours => {
                let again = look(services, session, binding, config).await;
                return again.ok().filter(|look| look.composer == ours);
            }
            // Not drawn yet.
            Ok(ComposerState::Empty) => services.clock.sleep_for(LOOK_INTERVAL).await,
            Ok(_) | Err(_) => return None,
        }
    }
    None
}
