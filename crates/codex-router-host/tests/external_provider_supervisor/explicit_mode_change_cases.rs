use super::*;
/// Oracle: the Lead's V6 ruling, "an explicit mode change during the session
/// updates the recorded mode, so a restore never reverts a deliberate
/// change": a session created in default whose mode is then changed to auto
/// records auto, the mode a restore puts back, and show reports it.
#[cfg(unix)]
#[tokio::test]
async fn an_applied_explicit_mode_change_becomes_the_recorded_mode() -> TestResult {
    let fixture = ModeFixture::start("claude", &[]).await?;
    let target = fixture.create_in("default").await?;
    let recorded_at_create = fixture.recorded_mode(&target).await?;

    let changed = fixture.set_mode(&target, "auto").await;
    let recorded_after_change = fixture.recorded_mode(&target).await?;
    let inspected = fixture
        .backend
        .inspect_session(ProviderSessionInspectRequest {
            target: target.clone(),
        })
        .await
        .map_err(|error| format!("{error:?}"))?;
    fixture.backend.shutdown().await.map_err(str::to_owned)?;

    if let Err(error) = changed {
        return Err(format!("the agent applied the change: {error:?}").into());
    }
    ensure_eq!(recorded_at_create.as_deref(), Some("default"));
    ensure_eq!(recorded_after_change.as_deref(), Some("auto"));
    ensure_eq!(inspected.requested_mode.as_deref(), Some("auto"));
    Ok(())
}

/// Oracle: the Lead's V6 ruling, "refused or unknown leaves it": an explicit
/// mode change the agent refuses leaves the session's recorded mode as it
/// was.
#[cfg(unix)]
#[tokio::test]
async fn a_refused_explicit_mode_change_leaves_the_recorded_mode() -> TestResult {
    let fixture = ModeFixture::start("claude", &["reject-mode"]).await?;
    let target = fixture.create_in("default").await?;
    let recorded_before = fixture.recorded_mode(&target).await?;

    let changed = fixture.set_mode(&target, "plan").await;
    let recorded_after = fixture.recorded_mode(&target).await?;
    fixture.backend.shutdown().await.map_err(str::to_owned)?;

    if changed.is_ok() {
        return Err("the agent refused the change, but set_mode succeeded".into());
    }
    if recorded_before.is_none() {
        return Err("the create recorded a mode".into());
    }
    ensure_eq!(recorded_after, recorded_before);
    Ok(())
}

/// An unoffered auto leaves the named record untouched. The same session
/// accepts input, then a confirmed change survives reopening the store.
#[cfg(unix)]
#[tokio::test]
async fn a_no_wire_mode_change_keeps_the_saved_mode_and_allows_input() -> TestResult {
    let fixture = ModeFixture::start(
        "claude",
        &[
            "advertise-restore",
            "advertise-close",
            "restored-in-auto",
            "narrow-restore-modes",
            "plain-prompts",
        ],
    )
    .await?;
    let target = fixture.create_in("acceptEdits").await?;
    fixture.close(&target).await?;
    fixture.reopen(&target).await?;
    let restored = fixture.load(&target).await?;
    ensure!(matches!(
        restored,
        ConversationOperationWaitOutput::Available { .. }
    ));

    let no_wire = fixture.set_mode(&target, "auto").await;
    let accept = fixture
        .backend
        .settings_accept(collaboration_protocol::ProviderSettingsAcceptRequest {
            target: target.clone(),
            actor: fixture.creator.clone().into(),
        })
        .await;
    let before_confirmed = fixture.recorded_mode(&target).await?;
    let mode_sets_before_confirmed = fixture.mode_values_seen()?;
    let prompt_id = OperationId::generate();
    operation(
        fixture
            .backend
            .prompt(ConversationPromptRequest {
                delivery: collaboration_protocol::MessageDelivery::Auto,
                input_id: None,
                operation_id: prompt_id.clone(),
                target: target.clone(),
                generation: Some(generation()?),
                requested_by: fixture.creator.clone().into(),
                approver: fixture.creator.clone().into(),
                prompt: MessageContent::HumanUser {
                    text: MessageText::try_from("after restore".to_owned())?,
                },
            })
            .await,
    )?;
    let prompted = operation(wait(&fixture.backend, prompt_id).await)?.output;
    let agent: Value = serde_json::from_slice(&std::fs::read(&fixture.receipt)?)?;
    let repaired = fixture.set_mode(&target, "plan").await;
    let mode_sets_after_confirmed = fixture.mode_values_seen()?;
    fixture.backend.shutdown().await.map_err(str::to_owned)?;

    no_wire.map_err(|error| format!("auto Keep failed: {error}"))?;
    ensure!(accept.is_ok());
    ensure!(matches!(
        prompted,
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::PromptCompleted { .. }
        }
    ));
    ensure_eq!(agent["prompts"], json!([target.session_id]));
    let after_confirmed = fixture.recorded_mode(&target).await?;
    ensure_eq!(before_confirmed.as_deref(), Some("acceptEdits"));
    ensure_eq!(mode_sets_before_confirmed, ["acceptEdits"]);
    repaired.map_err(|error| format!("advertised repair failed: {error}"))?;
    ensure_eq!(after_confirmed.as_deref(), Some("plan"));
    ensure_eq!(mode_sets_after_confirmed, ["acceptEdits", "plan"]);
    Ok(())
}

/// Oracle: the Lead's V6b ruling: explicit mode changes on one session are
/// recorded in the order the agent applied them. Change A (plan) is applied
/// and held before its record write. Change B (acceptEdits) is submitted and
/// waits for the session's turn without reaching the agent. A is released,
/// then B runs. The record and show end at B (wrong build: without the turn,
/// B applies and records while A is held, and A's late write leaves the
/// record at A).
#[cfg(unix)]
#[tokio::test]
async fn explicit_mode_changes_are_recorded_in_the_order_the_agent_applied_them() -> TestResult {
    let fixture = ModeFixture::start("claude", &[]).await?;
    let target = fixture.create_in("default").await?;
    let (a_held, release_a) = fixture
        .backend
        .pause_explicit_mode_record_of(&target, "plan");
    let b_waits = fixture
        .backend
        .notice_next_explicit_mode_wait(&target)
        .ok_or("the binding is known")?;

    // A is applied and held before its record write.
    let change_a = fixture.set_mode(&target, "plan");
    tokio::pin!(change_a);
    tokio::select! {
        biased;
        held = a_held => held.map_err(|_| "A's pause was dropped")?,
        ended = &mut change_a => {
            return Err(format!("A ended instead of holding before its write: {ended:?}").into());
        }
    }
    // B either waits for the session's turn or, with no turn, runs to its end.
    let change_b = fixture.set_mode(&target, "acceptEdits");
    tokio::pin!(change_b);
    let b_ended_while_a_held = tokio::select! {
        biased;
        waiting = b_waits => {
            waiting.map_err(|_| "B's wait notice was dropped")?;
            None
        }
        ended = &mut change_b => Some(ended),
    };
    let reached_agent_while_a_held = fixture.mode_values_seen()?;
    let _released = release_a.send(());
    let ended_a = change_a.await;
    let ended_b = match b_ended_while_a_held {
        Some(ended) => ended,
        None => change_b.await,
    };
    let recorded = fixture.recorded_mode(&target).await?;
    let inspected = fixture
        .backend
        .inspect_session(ProviderSessionInspectRequest {
            target: target.clone(),
        })
        .await
        .map_err(|error| format!("{error:?}"))?;
    fixture.backend.shutdown().await.map_err(str::to_owned)?;

    ensure!(ended_a.is_ok());
    ensure!(ended_b.is_ok());
    ensure_eq!(recorded.as_deref(), Some("acceptEdits"));
    ensure_eq!(inspected.requested_mode.as_deref(), Some("acceptEdits"));
    ensure!(!reached_agent_while_a_held.contains(&"acceptEdits".to_owned()));
    Ok(())
}

impl ModeFixture {
    async fn close(&self, target: &SessionRef) -> TestResult<()> {
        let operation_id = OperationId::generate();
        operation(
            self.backend
                .close(ConversationCloseRequest {
                    operation_id: operation_id.clone(),
                    target: target.clone(),
                    generation: Some(generation()?),
                    requested_by: self.creator.clone().into(),
                    approver: self.creator.clone().into(),
                })
                .await,
        )?;
        operation(wait(&self.backend, operation_id).await)?;
        Ok(())
    }

    async fn reopen(&self, target: &SessionRef) -> TestResult<()> {
        let operation_id = OperationId::generate();
        operation(
            self.backend
                .reopen(collaboration_protocol::ConversationReopenRequest {
                    operation_id: operation_id.clone(),
                    target: target.clone(),
                    generation: Some(generation()?),
                    requested_by: self.creator.clone().into(),
                    approver: self.creator.clone().into(),
                })
                .await,
        )?;
        ensure!(matches!(
            operation(wait(&self.backend, operation_id).await)?.output,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::Reopened { target: reopened }
            } if &reopened == target
        ));
        Ok(())
    }

    /// Loads `target` and answers the settlement's output.
    async fn load(&self, target: &SessionRef) -> TestResult<ConversationOperationWaitOutput> {
        let operation_id = OperationId::generate();
        operation(
            self.backend
                .load(ConversationLoadRequest {
                    operation_id: operation_id.clone(),
                    target: target.clone(),
                    generation: Some(generation()?),
                    working_directory: working_directory()?,
                    requested_by: self.creator.clone().into(),
                    approver: self.creator.clone().into(),
                    requested_policy: policy(),
                })
                .await,
        )?;
        Ok(operation(wait(&self.backend, operation_id).await)?.output)
    }

    /// The mode the agent reports the session in now.
    async fn live_mode(&self, target: &SessionRef) -> TestResult<Option<String>> {
        Ok(self
            .backend
            .inspect_session(ProviderSessionInspectRequest {
                target: target.clone(),
            })
            .await
            .map_err(|error| format!("{error:?}"))?
            .settings_catalog
            .and_then(|catalog| catalog.current_mode))
    }
}

/// T5. A confirmed change to plan is held in the store lane. A close retires
/// the run while that accepted write is held. The later restore reads and
/// preserves the saved mode.
#[cfg(unix)]
#[tokio::test]
async fn a_restore_waits_for_an_applied_mode_change_still_being_recorded() -> TestResult {
    let fixture = ModeFixture::start("claude", &["advertise-restore", "advertise-close"]).await?;
    let target = fixture.create_in("default").await?;
    let (a_held, release_a) = fixture
        .backend
        .pause_explicit_mode_record_of(&target, "plan");

    let change_a = fixture.set_mode(&target, "plan");
    tokio::pin!(change_a);
    tokio::select! {
        biased;
        held = a_held => held.map_err(|_| "A's pause was dropped")?,
        ended = &mut change_a => {
            return Err(format!("A ended instead of holding before its write: {ended:?}").into());
        }
    }
    let close = fixture.close(&target);
    tokio::pin!(close);
    tokio::select! {
        biased;
        retired = fixture.backend.wait_for_session_retirement_fixture(&target) => retired?,
        ended = &mut close => return Err(format!("close settled before the earlier write: {ended:?}").into()),
    };
    let mode_before_release = fixture.recorded_mode(&target).await?;
    let _released = release_a.send(());
    let ended_a = change_a.await;
    close.await?;
    fixture.reopen(&target).await?;
    let reloaded = fixture.load(&target).await?;
    let recorded = fixture.recorded_mode(&target).await?;
    let live = fixture.live_mode(&target).await?;
    fixture.backend.shutdown().await.map_err(str::to_owned)?;

    if let Err(error) = ended_a {
        return Err(format!("the agent applied A: {error}").into());
    }
    ensure!(matches!(
        reloaded,
        ConversationOperationWaitOutput::Available { .. }
    ));
    ensure_eq!(mode_before_release.as_deref(), Some("default"));
    ensure_eq!(recorded.as_deref(), Some("plan"));
    ensure_eq!(live.as_deref(), Some("plan"));
    Ok(())
}

/// R5: dropping B at the mode-turn wait sends no B request and leaves A's
/// confirmed mode in the record. A later load of the still-live session
/// joins the same mode turn, making the absence of B's write observable.
#[cfg(all(unix, feature = "test-support"))]
#[tokio::test]
async fn a_mode_change_cancelled_while_waiting_sends_nothing() -> TestResult {
    let fixture = ModeFixture::start("claude", &["advertise-restore"]).await?;
    let target = fixture.create_in("default").await?;
    let (a_held, release_a) = fixture
        .backend
        .pause_explicit_mode_record_of(&target, "plan");
    let mut change_a = Box::pin(fixture.set_mode(&target, "plan"));
    tokio::select! {
        held = a_held => held.map_err(|_| "A's record pause was dropped")?,
        result = &mut change_a => return Err(format!("A settled before its record pause: {result:?}").into()),
    }

    let b_waiting = fixture
        .backend
        .notice_next_explicit_mode_wait(&target)
        .ok_or("the binding is known")?;
    let mut change_b = Box::pin(fixture.set_mode(&target, "acceptEdits"));
    tokio::select! {
        waiting = b_waiting => waiting.map_err(|_| "B's mode-turn wait notice was dropped")?,
        result = &mut change_b => return Err(format!("B settled before taking the turn: {result:?}").into()),
    }
    drop(change_b);
    release_a.send(()).map_err(|_| "release A's record write")?;
    change_a
        .await
        .map_err(|error| format!("A did not settle: {error}"))?;

    let barrier = fixture.load(&target).await;
    let recorded = fixture.recorded_mode(&target).await?;
    let mode_values = fixture.mode_values_seen()?;
    fixture.backend.shutdown().await.map_err(str::to_owned)?;

    let refused_load = barrier.expect_err("the load reaches the still-live cell");
    ensure!(refused_load.to_string().contains("Busy"));
    ensure_eq!(mode_values, ["default", "plan"]);
    ensure_eq!(recorded.as_deref(), Some("plan"));
    Ok(())
}

/// Oracle: review F3, "the admitted change keeps ownership through its
/// settlement (it survives a caller drop)" (wrong build: the change runs in
/// its caller's future). A change to plan is applied and held before its
/// record write, and its caller stops waiting. Released, its record is still
/// written: a later change, held at the same point once applied, finds the
/// record at plan.
#[cfg(unix)]
#[tokio::test]
async fn an_applied_mode_change_is_recorded_after_its_caller_stops_waiting() -> TestResult {
    let fixture = ModeFixture::start("claude", &[]).await?;
    let target = fixture.create_in("default").await?;
    let (a_held, release_a) = fixture
        .backend
        .pause_explicit_mode_record_of(&target, "plan");

    {
        let change_a = fixture.set_mode(&target, "plan");
        tokio::pin!(change_a);
        tokio::select! {
            biased;
            held = a_held => held.map_err(|_| "A's pause was dropped")?,
            ended = &mut change_a => {
                return Err(format!("A ended instead of holding before its write: {ended:?}").into());
            }
        }
        // A's caller stops waiting here.
    }
    let (b_held, release_b) = fixture
        .backend
        .pause_explicit_mode_record_of(&target, "acceptEdits");
    let _released_a = release_a.send(());
    let change_b = fixture.set_mode(&target, "acceptEdits");
    tokio::pin!(change_b);
    tokio::select! {
        biased;
        held = b_held => held.map_err(|_| "B's pause was dropped")?,
        ended = &mut change_b => {
            return Err(format!("B ended instead of holding before its write: {ended:?}").into());
        }
    }
    let recorded_once_a_settled = fixture.recorded_mode(&target).await?;
    let _released_b = release_b.send(());
    let ended_b = change_b.await;
    fixture.backend.shutdown().await.map_err(str::to_owned)?;

    if let Err(error) = ended_b {
        return Err(format!("the agent applied B: {error}").into());
    }
    ensure_eq!(recorded_once_a_settled.as_deref(), Some("plan"));
    Ok(())
}
