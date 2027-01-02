use super::{
    Arc, ArmedDeadline, CancellationToken, DueDeadline, ModelAuthorization, OwnerAddress,
    OwnerApprovalLifecycleEvent, OwnerCallerWakes, OwnerCommandRefusal, OwnerEffect, OwnerEvent,
    OwnerIngress, OwnerMailboxEvent, OwnerOutbox, OwnerTaskError, PoisonError, PublicationBatch,
    PublicationFact, SessionOwnerPorts, SessionOwnerRefusal, SessionOwnerRejection,
    SessionOwnerReply, SessionOwnerTask, SessionPublication, SessionStoreRequest, SettingWaitScope,
    Submission, SubmissionFence, VecDeque, oneshot, wait_for_deadline,
};

impl SessionOwnerTask {
    #[cfg(any(test, feature = "test-support"))]
    pub async fn run(
        self,
        ports: impl SessionOwnerPorts,
        shutdown: CancellationToken,
    ) -> Result<(), OwnerTaskError> {
        self.run_with_intake(ports, shutdown, CancellationToken::new())
            .await
    }

    pub(crate) async fn run_with_intake(
        mut self,
        mut ports: impl SessionOwnerPorts,
        shutdown: CancellationToken,
        intake_ended: CancellationToken,
    ) -> Result<(), OwnerTaskError> {
        let mut due: Option<DueDeadline> = None;
        loop {
            let next_due = self.deadlines.first_key_value().map(|(time, _)| *time);
            let clock = Arc::clone(&self.clock);
            tokio::select! {
                biased;
                () = self.retirement.cancelled() => return Ok(()),
                () = shutdown.cancelled() => return Ok(()),
                () = intake_ended.cancelled() => {
                    self.completions.close();
                    self.completion_port.draining = true;
                    while let Some(message) = self.completions.recv().await {
                        message.process(|owner, ingress| self.process_ingress(owner, ingress, &mut ports))?;
                    }
                    return Ok(());
                }
                () = wait_for_deadline(clock.as_ref(), next_due), if due.is_none() => {
                    // Capture the prefix before processing its priority cancel:
                    // new arrivals cannot postpone the alarm.
                    let priority = self.take_priority_cancel();
                    due = self.pop_deadline().map(|alarm| DueDeadline {
                        alarm,
                        messages: self.completions.queued_messages(),
                    });
                    if let Some(submission) = priority {
                        self.process_command(submission, &mut ports)?;
                    }
                }
                Some(message) = self.completions.recv() => {
                    if let Some(cut) = &mut due {
                        cut.messages -= 1;
                    } else if let Some(submission) = self.take_priority_cancel() {
                        self.process_command(submission, &mut ports)?;
                    }
                    message.process(|owner, ingress| self.process_ingress(owner, ingress, &mut ports))?;
                }
            }
            if let Some(cut) = due.take_if(|cut| cut.messages == 0)
                && self.machine.has_pending_deadline(&cut.alarm.deadline)
            {
                self.process(
                    OwnerMailboxEvent {
                        owner: cut.alarm.address,
                        event: OwnerEvent::Deadline(cut.alarm.deadline),
                    },
                    None,
                    &mut ports,
                )?;
            }
        }
    }

    pub(super) fn take_priority_cancel(&self) -> Option<Submission> {
        let cancel = {
            let mut commands = self.commands.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut commands.priority).upgrade()?
        };
        cancel.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    pub(super) fn process_command(
        &mut self,
        submission: Submission,
        ports: &mut impl SessionOwnerPorts,
    ) -> Result<(), OwnerTaskError> {
        self.commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .queued -= 1;
        // Dropping the unaccepted decision reports OwnerStopped to the caller.
        if self.completion_port.draining {
            return Ok(());
        }
        let Submission {
            address,
            command,
            accepted,
            fence,
        } = submission;
        if let Some(refusal) = fence.and_then(|fence| self.fence_refusal(&fence)) {
            let _reader_gone = accepted.send(Err(refusal));
            return Ok(());
        }
        self.process(
            OwnerMailboxEvent {
                owner: address,
                event: OwnerEvent::Command(command),
            },
            Some(accepted),
            ports,
        )
    }

    pub(super) fn process_ingress(
        &mut self,
        owner: OwnerAddress,
        ingress: OwnerIngress,
        ports: &mut impl SessionOwnerPorts,
    ) -> Result<(), OwnerTaskError> {
        match ingress {
            OwnerIngress::Command(submission) => self.process_command(submission, ports),
            OwnerIngress::PriorityCancel(cancel) => {
                let pending = cancel.lock().unwrap_or_else(PoisonError::into_inner).take();
                match pending {
                    Some(submission) => self.process_command(submission, ports),
                    None => Ok(()),
                }
            }
            OwnerIngress::Event(event) => {
                self.process(OwnerMailboxEvent { owner, event }, None, ports)
            }
            #[cfg(any(test, feature = "test-support"))]
            OwnerIngress::Marker(marker) => {
                let _caller_gone = marker.send(());
                Ok(())
            }
        }
    }

    /// Why a fenced submission taken from the mailbox may no longer be admitted:
    /// its fence tripped, or this owner no longer confirms the model it was
    /// authorized for.
    pub(super) fn fence_refusal(&self, fence: &SubmissionFence) -> Option<OwnerCommandRefusal> {
        if fence.cancelled.is_cancelled() {
            return Some(OwnerCommandRefusal {
                rejection: SessionOwnerRejection::IgnoredLate,
                snapshot: Box::new(self.machine.snapshot()),
                fenced: true,
            });
        }
        if matches!(fence.model, ModelAuthorization::AnyModel) {
            return None;
        }
        let snapshot = self.machine.snapshot();
        (!fence.model.admits(snapshot.confirmed_model())).then(|| OwnerCommandRefusal {
            rejection: SessionOwnerRejection::Refused(SessionOwnerRefusal::SettingContextChanged),
            snapshot: Box::new(snapshot),
            fenced: false,
        })
    }

    pub(super) fn process(
        &mut self,
        event: OwnerMailboxEvent,
        accepted: Option<oneshot::Sender<Result<(), OwnerCommandRefusal>>>,
        ports: &mut impl SessionOwnerPorts,
    ) -> Result<(), OwnerTaskError> {
        let mut ready = VecDeque::from([(event, accepted)]);
        while let Some((event, accepted)) = ready.pop_front() {
            let observed_at_ms = self.clock.utc_now().timestamp_millis();
            let outbox = match self.machine.handle(event, observed_at_ms) {
                Ok(outbox) => outbox,
                Err(reason) => {
                    if let Some(accepted) = accepted {
                        let _reader_gone = accepted.send(Err(OwnerCommandRefusal {
                            rejection: reason,
                            snapshot: Box::new(self.machine.snapshot()),
                            fenced: false,
                        }));
                    }
                    continue;
                }
            };
            self.execute_outbox(outbox, accepted, ports, |event| {
                ready.push_back((event, None));
            })?;
        }
        Ok(())
    }

    pub(super) fn execute_outbox(
        &mut self,
        outbox: OwnerOutbox,
        accepted: Option<oneshot::Sender<Result<(), OwnerCommandRefusal>>>,
        ports: &mut impl SessionOwnerPorts,
        mut enqueue: impl FnMut(OwnerMailboxEvent),
    ) -> Result<(), OwnerTaskError> {
        let committed_at = self.clock.monotonic_now();
        let address = outbox.owner;
        let mut caller_wakes = OwnerCallerWakes::new();
        // Emit authoritative close BEFORE generic generation retirement (`CallbackMembership`)
        // and BEFORE `Store(RecordTerminal)` completes so approval waits transition to
        // `SessionClosed` as soon as `CloseDone` commits.
        for effect in &outbox.effects {
            if let OwnerEffect::Publish(PublicationBatch::Commit { facts, .. }) = effect {
                for fact in facts {
                    if let PublicationFact::Live(SessionPublication::Closed(generation)) = fact {
                        if self.last_active_generation == Some(*generation) {
                            self.last_active_generation = None;
                        }
                        if let Some(observer) = &self.lifecycle_observer {
                            observer(OwnerApprovalLifecycleEvent::RunClosed {
                                incarnation: address.incarnation,
                                generation: *generation,
                            });
                        }
                    }
                }
            }
        }
        let snapshot = self.machine.snapshot();
        if let Some(generation) = snapshot.lifecycle.approval_run_generation()
            && self.last_active_generation != Some(generation)
        {
            self.last_active_generation = Some(generation);
            if let Some(observer) = &self.lifecycle_observer {
                observer(OwnerApprovalLifecycleEvent::RunActivated {
                    incarnation: address.incarnation,
                    generation,
                });
            }
        }
        // A close that saves after the setup read must already see this run.
        // Other transitions, especially turn ends, still publish after effects.
        if matches!(
            snapshot.lifecycle,
            provider_session_machines::session_lifecycle_machine::SessionLifecycle::Loading { .. }
        ) && self.snapshots.borrow().lifecycle != snapshot.lifecycle
        {
            self.snapshots.send_replace(snapshot.clone());
        }
        for effect in outbox.effects {
            let event = match effect {
                OwnerEffect::Arm { deadline, budget } => {
                    self.deadlines
                        .entry(committed_at.after(budget))
                        .or_default()
                        .push_back(ArmedDeadline { address, deadline });
                    None
                }
                OwnerEffect::Store(SessionStoreRequest::MarkDispatch(mark)) => {
                    let deadline = committed_at.after(mark.budget);
                    ports.execute_dispatch_mark(
                        address,
                        mark,
                        deadline,
                        &self.completion_port,
                        &mut caller_wakes,
                    )?
                }
                other => {
                    if matches!(
                        &other,
                        OwnerEffect::Reply(
                            SessionOwnerReply::SettingFinished { .. }
                                | SessionOwnerReply::ModelFastFinished { .. }
                        )
                    ) {
                        caller_wakes.settings = Some(snapshot.last_known_settings());
                    }
                    if let Some(wait) = SettingWaitScope::for_effect(&other) {
                        let mut scoped = self.completion_port.clone();
                        scoped.wait = Arc::downgrade(&wait.resource);
                        self.setting_wait = Some(wait);
                        ports.execute(address, other, &scoped, &mut caller_wakes)?
                    } else {
                        ports.execute(address, other, &self.completion_port, &mut caller_wakes)?
                    }
                }
            };
            if let Some(event) = event {
                enqueue(OwnerMailboxEvent {
                    owner: address,
                    event,
                });
            }
        }
        self.setting_wait
            .take_if(|wait| !wait.active(&self.machine));
        self.deadlines.retain(|_, alarms| {
            alarms.retain(|alarm| self.machine.has_pending_deadline(&alarm.deadline));
            !alarms.is_empty()
        });
        self.snapshots.send_if_modified(|published| {
            if *published == snapshot {
                return false;
            }
            *published = snapshot;
            true
        });
        caller_wakes.publish();
        if let Some(accepted) = accepted {
            let _reader_gone = accepted.send(Ok(()));
        }
        Ok(())
    }

    pub(super) fn pop_deadline(&mut self) -> Option<ArmedDeadline> {
        let mut first = self.deadlines.first_entry()?;
        let alarm = first.get_mut().pop_front();
        if first.get().is_empty() {
            first.remove();
        }
        alarm
    }
}
