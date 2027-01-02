use std::{
    future::Future,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use futures_util::future::{BoxFuture, FutureExt, Shared};
use router_clock::{ClockInstant, RuntimeClock, timeout_at};
use state_machine_core::StateMachine;
use tokio::sync::Mutex;

use crate::{
    AccessLease, AccessRequest, BindingGeneration, ConditionalWrite, CredentialStore,
    CredentialStoreError, EnrollmentBinding, EnrollmentContext, EnrollmentEnd, EnrollmentKey,
    EnrollmentMetadata, InvalidReason, KeyedEnrollment, LeaseConfigurationFault, LeaseUnavailable,
    RefreshAnswer, RefreshCredential, RetirementFence, StoredEnrollment, TokenGrant,
    refresh_telemetry::{
        CustodyStep, log_custody_failure, log_refused_enrollment, refusal_kind, store_failure_kind,
    },
    renewal_admission::{
        Admission, CompletionFacts, FlightAvailability, LeaseAdmission, LeaseSettlement,
        LeaseWindow, RenewalFacts, Settlement, StaleGrantRetry,
    },
    renewal_machine::{
        FlightOutcome, FlightPhase, RenewalEffect, RenewalEvent, RenewalMachine, RenewalState,
        WriteAdmission, advance_flight,
    },
    retirement_fence::RetirementAttempt,
    retirement_machine::{
        CleanupDecision, EndingWriteDecision, RetirementEffect, RetirementEvent, RetirementOutcome,
        RetirementRequest, RetirementState, read_effect,
    },
};

const ROTATION_WRITE_TIMEOUT: Duration = Duration::from_secs(4);
const ROTATION_READ_TIMEOUT: Duration = Duration::from_secs(1);
const INITIAL_RETRY_DELAY: Duration = Duration::from_secs(1);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(30);
const SAVE_WARNING_INTERVAL: Duration = Duration::from_secs(300);
const ENDING_READ_RESERVE: Duration = Duration::from_secs(1);
const ENDING_CLEANUP_LIMIT: Duration = Duration::from_secs(2);

/// The sign-in adapter supplies one refresh result for the current credential.
pub trait RefreshSource: Send + Sync {
    fn refresh(&self, credential: &RefreshCredential)
    -> impl Future<Output = RefreshAnswer> + Send;
}

type LeaseResult = Result<AccessLease, LeaseUnavailable>;
type RefreshFuture = Shared<BoxFuture<'static, (BindingGeneration, RefreshCompletion)>>;

struct RefreshFlight {
    task: Option<tokio::task::AbortHandle>,
    key: EnrollmentKey,
    future: RefreshFuture,
}

impl Drop for RefreshFlight {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

#[derive(Clone)]
enum RefreshCompletion {
    Committed(AccessLease),
    Unavailable(Option<ClockInstant>),
    Invalid(LeaseConfigurationFault),
    Ended {
        why: EnrollmentEnd,
        deadline: ClockInstant,
    },
    OversizedReply,
    Recheck,
}

struct RotationProgress {
    started: ClockInstant,
    attempts: u64,
    next_warning: Option<ClockInstant>,
}

impl RotationProgress {
    fn warn(&mut self, now: ClockInstant) {
        tracing::warn!(
            attempts = self.attempts,
            elapsed_seconds = now.saturating_duration_since(self.started).as_secs(),
            "rotated machine login save is still unconfirmed"
        );
        self.next_warning = Some(now.after(SAVE_WARNING_INTERVAL));
    }

    // A reminder must not cancel or restart an in-progress store operation.
    async fn watch<T>(&mut self, clock: &dyn RuntimeClock, work: impl Future<Output = T>) -> T {
        let mut work = std::pin::pin!(work);
        while let Some(deadline) = self.next_warning {
            tokio::select! {
                biased;
                result = &mut work => return result,
                () = clock.sleep_until(deadline) => self.warn(clock.monotonic_now()),
            }
        }
        work.await
    }

    fn saved(&self, now: ClockInstant) {
        if self.next_warning.is_some() {
            tracing::info!(
                attempts = self.attempts,
                elapsed_seconds = now.saturating_duration_since(self.started).as_secs(),
                "rotated machine login saved"
            );
        }
    }
}

#[derive(Default)]
struct RefreshState {
    stopped: bool,
    flight: Option<RefreshFlight>,
    lease: Option<AccessLease>,
    retirements: RetirementFence,
    facts: RenewalFacts,
}

impl RefreshState {
    fn admit(
        &self,
        binding: &EnrollmentBinding,
        request: AccessRequest,
    ) -> Result<(), LeaseUnavailable> {
        if self.stopped {
            return Err(CredentialStoreError::Read.into());
        }
        let (_, effects) = RenewalMachine::transition(
            &RenewalState::Owner(self.facts),
            RenewalEvent::BindingChecked {
                ending: self.retirements.ending(&binding.key()),
                generation: binding.generation,
                request,
            },
        )
        .map_err(|_| CredentialStoreError::Read)?;
        let [RenewalEffect::BindingAdmission(answer)] = effects.as_slice() else {
            return Err(CredentialStoreError::Read.into());
        };
        *answer
    }

    fn observe(&mut self, generation: BindingGeneration) -> bool {
        self.facts.observe(generation)
    }
}

fn lease_window(lease: &AccessLease) -> LeaseWindow {
    LeaseWindow {
        generation: lease.binding_generation,
        usable_until: lease.usable_until,
    }
}

struct RefreshInputs<Store, Source> {
    store: Store,
    source: Source,
    clock: Arc<dyn RuntimeClock + Send + Sync>,
    context: EnrollmentContext,
    retirements: RetirementFence,
    supervised_retirement: AtomicBool,
}

/// Composition makes one refresh owner per configured enrollment scope.
pub struct RefreshOwner<Store, Source> {
    inputs: Arc<RefreshInputs<Store, Source>>,
    state: Arc<Mutex<RefreshState>>,
    supervisor: Option<tokio::runtime::Handle>,
}

impl<Store, Source> Clone for RefreshOwner<Store, Source> {
    fn clone(&self) -> Self {
        Self {
            inputs: self.inputs.clone(),
            state: self.state.clone(),
            supervisor: self.supervisor.clone(),
        }
    }
}

impl<Store, Source> RefreshOwner<Store, Source>
where
    Store: CredentialStore + 'static,
    Source: RefreshSource + 'static,
{
    pub fn new(
        store: Store,
        source: Source,
        clock: Arc<dyn RuntimeClock + Send + Sync>,
        context: EnrollmentContext,
    ) -> Self {
        let retirements = RetirementFence::default();
        Self {
            supervisor: None,
            inputs: Arc::new(RefreshInputs {
                store,
                source,
                clock,
                context,
                retirements: retirements.clone(),
                supervised_retirement: AtomicBool::new(false),
            }),
            state: Arc::new(Mutex::new(RefreshState {
                retirements,
                ..RefreshState::default()
            })),
        }
    }

    /// Keep flights running between generations of the message unit. Direct
    /// lease clients without a supervisor drive their own shared future.
    #[must_use]
    pub fn with_rotation_supervisor(mut self, runtime: tokio::runtime::Handle) -> Self {
        self.supervisor = Some(runtime);
        self
    }

    /// Stop new leases and join the active rotation before the store closes.
    pub async fn shutdown(&self) {
        let flight = {
            let mut state = self.state.lock().await;
            state.stopped = true;
            state.lease = None;
            state.flight.take()
        };
        if let Some(flight) = flight
            && let Some(task) = &flight.task
        {
            task.abort();
            let _ = flight.future.clone().await;
        }
    }

    /// Gives composition synchronous retirement admission without access to refresh work.
    pub fn retirement_fence(&self) -> RetirementFence {
        self.inputs.retirements.clone()
    }

    /// Transfers responsibility for attempting pending entries to the adapter supervisor.
    pub fn supervise_retirement(&self) {
        self.inputs
            .supervised_retirement
            .store(true, Ordering::Release);
    }

    /// Requests a lease for one exact enrollment key.
    pub async fn lease_for(&self, key: &EnrollmentKey, request: AccessRequest) -> LeaseResult {
        self.lease_with_key(Some(key), request).await
    }

    pub async fn lease(&self, request: AccessRequest) -> LeaseResult {
        self.lease_with_key(None, request).await
    }

    async fn lease_with_key(
        &self,
        key: Option<&EnrollmentKey>,
        request: AccessRequest,
    ) -> LeaseResult {
        let mut retry = StaleGrantRetry::Initial;
        loop {
            let binding = self.inputs.read_binding(key).await?;
            let enrollment_id = binding.credential.enrollment_id;
            let flight = {
                let mut state = self.state.lock().await;
                if !state.observe(binding.generation) {
                    continue;
                }
                state.admit(&binding, request)?;
                let now = self.inputs.clock.monotonic_now();
                let key = binding.key();
                // A cancelled waiter cannot collect its finished result. Do not
                // let that orphan block a later, different enrollment forever.
                if state.flight.as_ref().is_some_and(|flight| {
                    flight.key != key
                        && flight
                            .task
                            .as_ref()
                            .is_some_and(tokio::task::AbortHandle::is_finished)
                }) {
                    state.flight = None;
                }
                let flight = match &state.flight {
                    Some(flight) if flight.key == key => FlightAvailability::SameKey,
                    Some(_) => FlightAvailability::OtherKey,
                    None => FlightAvailability::None,
                };
                let (_, effects) = RenewalMachine::transition(
                    &RenewalState::Owner(state.facts),
                    RenewalEvent::LeaseRequested(LeaseAdmission {
                        generation: binding.generation,
                        request,
                        now,
                        cached: state.lease.as_ref().map(lease_window),
                        flight,
                        retry,
                    }),
                )
                .map_err(|_| CredentialStoreError::Read)?;
                let [RenewalEffect::Admission(admission)] = effects.as_slice() else {
                    return Err(CredentialStoreError::Read.into());
                };
                match *admission {
                    Admission::CachedLease => {
                        let lease = state.lease.clone().ok_or(CredentialStoreError::Read)?;
                        return self.deliver(lease);
                    }
                    Admission::Join { retry: remaining } => {
                        retry = remaining;
                        state
                            .flight
                            .as_ref()
                            .ok_or(CredentialStoreError::Read)?
                            .future
                            .clone()
                    }
                    Admission::Start {
                        next,
                        retry: remaining,
                    } => {
                        retry = remaining;
                        let (flight, task) = self.new_refresh(binding, next);
                        state.flight = Some(RefreshFlight {
                            task,
                            key,
                            future: flight.clone(),
                        });
                        flight
                    }
                    Admission::Refuse(error) => return Err(error),
                }
            };

            let (origin, result) = flight.clone().await;
            let (snapshot, state) = if let RefreshCompletion::Ended { why, deadline } = result {
                let snapshot = timeout_at(
                    self.inputs.clock.as_ref(),
                    deadline,
                    self.inputs.read_binding(key),
                )
                .await;
                let state = self.state.lock().await;
                let snapshot = match snapshot {
                    Ok(Ok(binding)) => Ok(binding),
                    Ok(Err(error)) if !matches!(error, LeaseUnavailable::Store(_)) => Err(error),
                    // `read_binding` logged why the store gave no answer.
                    Ok(Err(_)) => Err(LeaseUnavailable::Ended { why }),
                    Err(_) => {
                        log_custody_failure(
                            CustodyStep::ReconcileRotation,
                            store_failure_kind(CredentialStoreError::CleanupTimedOut),
                            Some(enrollment_id),
                        );
                        Err(LeaseUnavailable::Ended { why })
                    }
                };
                (snapshot, state)
            } else {
                let snapshot = self.inputs.read_binding(key).await;
                (snapshot, self.state.lock().await)
            };
            let mut state = state;
            if state
                .flight
                .as_ref()
                .is_some_and(|active| active.future.ptr_eq(&flight))
            {
                state.flight = None;
            }
            let binding = snapshot?;
            if !state.observe(binding.generation) {
                continue;
            }
            state.admit(&binding, request)?;
            let now = self.inputs.clock.monotonic_now();
            let completion = match &result {
                RefreshCompletion::Committed(lease) => {
                    CompletionFacts::Committed(lease_window(lease))
                }
                RefreshCompletion::Invalid(fault) => CompletionFacts::Invalid(*fault),
                RefreshCompletion::Unavailable(until) => CompletionFacts::Unavailable(*until),
                RefreshCompletion::OversizedReply => CompletionFacts::Oversized,
                RefreshCompletion::Ended { .. } | RefreshCompletion::Recheck => {
                    CompletionFacts::Recheck
                }
            };
            let (next, effects) = RenewalMachine::transition(
                &RenewalState::Owner(state.facts),
                RenewalEvent::LeaseSettled(LeaseSettlement {
                    observed: binding.generation,
                    origin,
                    request,
                    now,
                    retry,
                    result: completion,
                }),
            )
            .map_err(|_| CredentialStoreError::Read)?;
            let (RenewalState::Owner(facts), [RenewalEffect::Settlement(settlement)]) =
                (next, effects.as_slice())
            else {
                return Err(CredentialStoreError::Read.into());
            };
            state.facts = facts;
            match (*settlement, result) {
                (Settlement::CacheAndDeliver, RefreshCompletion::Committed(lease)) => {
                    state.lease = Some(lease.clone());
                    return self.deliver(lease);
                }
                (Settlement::CacheAndRetry(remaining), RefreshCompletion::Committed(lease)) => {
                    state.lease = Some(lease);
                    retry = remaining;
                }
                (Settlement::Retry(remaining), _) => retry = remaining,
                (Settlement::Refuse(error), _) => return Err(error),
                // These two effects are emitted only for a committed lease.
                (Settlement::CacheAndDeliver | Settlement::CacheAndRetry(_), _) => {
                    return Err(CredentialStoreError::Read.into());
                }
            }
        }
    }

    fn deliver(&self, lease: AccessLease) -> LeaseResult {
        if let Some(why) = self.inputs.retirements.ending(&lease.key) {
            return Err(LeaseUnavailable::Ended { why });
        }
        Ok(lease)
    }

    pub async fn end_enrollment(
        &self,
        key: &EnrollmentKey,
        why: EnrollmentEnd,
    ) -> Result<ConditionalWrite, CredentialStoreError> {
        self.inputs.retirements.request_definitive(key, why);
        if self.inputs.retirements.pending_attempt(key).is_some() {
            return self.finish_retirement(key).await;
        }
        let deadline = self
            .inputs
            .clock
            .monotonic_now()
            .after(ENDING_CLEANUP_LIMIT);
        let observed = self
            .inputs
            .read_for_cleanup(deadline)
            .await
            .inspect_err(|error| {
                log_custody_failure(
                    CustodyStep::RetireEnrollment,
                    store_failure_kind(*error),
                    Some(key.enrollment_id),
                );
            })?;
        // A direct replay reads the durable row independently of the fence.
        let RetirementEffect::Replay(answer) = read_effect(
            RetirementState::Unfenced,
            RetirementEvent::DirectReplayRead {
                key,
                why,
                observed: &observed,
            },
        )?
        else {
            return Err(CredentialStoreError::Read);
        };
        Ok(answer)
    }

    /// Processes the owner's previously admitted retirement for this exact key.
    pub async fn finish_retirement(
        &self,
        key: &EnrollmentKey,
    ) -> Result<ConditionalWrite, CredentialStoreError> {
        while let Some(attempt) = self.inputs.retirements.pending_attempt(key) {
            let started = self.inputs.clock.monotonic_now();
            let result = self
                .inputs
                .finish_retirement_attempt(key, &attempt, started, &self.state)
                .await?;
            if let Some(current) = self.inputs.retirements.pending_attempt(key)
                && !attempt.same_cleanup(&current)
            {
                continue;
            }
            return Ok(result);
        }
        Ok(ConditionalWrite::Superseded)
    }

    fn new_refresh(
        &self,
        binding: EnrollmentBinding,
        next: BindingGeneration,
    ) -> (RefreshFuture, Option<tokio::task::AbortHandle>) {
        let inputs = Arc::clone(&self.inputs);
        let state = Arc::downgrade(&self.state);
        let origin = binding.generation;
        let rotation = async move {
            let completion = inputs.rotate(binding, next, state).await;
            (origin, completion)
        };
        let Some(runtime) = &self.supervisor else {
            return (rotation.boxed().shared(), None);
        };
        let task = runtime.spawn(rotation);
        let abort = task.abort_handle();
        let result = async move {
            match task.await {
                Ok(result) => result,
                Err(error) => {
                    if error.is_panic() {
                        tracing::error!(reason = "panic", "Machine login refresh task failed");
                    }
                    (origin, RefreshCompletion::Unavailable(None))
                }
            }
        };
        (result.boxed().shared(), Some(abort))
    }
}

impl<Store: CredentialStore, Source: RefreshSource> RefreshInputs<Store, Source> {
    async fn read_binding(
        &self,
        requested: Option<&EnrollmentKey>,
    ) -> Result<EnrollmentBinding, LeaseUnavailable> {
        let unreadable = |error: &CredentialStoreError| {
            log_custody_failure(
                CustodyStep::ReconcileRotation,
                store_failure_kind(*error),
                requested.map(|key| key.enrollment_id),
            );
        };
        let stored = match requested {
            Some(key) => match self.store.read_for_key(key).await.inspect_err(unreadable)? {
                KeyedEnrollment::Snapshot(stored) => stored,
                KeyedEnrollment::DifferentEnrollment => {
                    return Err(LeaseUnavailable::DifferentEnrollment);
                }
            },
            None => self.store.read().await.inspect_err(unreadable)?,
        };
        match stored {
            StoredEnrollment::Empty => Err(LeaseUnavailable::NotEnrolled),
            StoredEnrollment::Ended { why, .. } => Err(LeaseUnavailable::Ended { why }),
            StoredEnrollment::Active(binding) if binding.context == self.context => Ok(binding),
            StoredEnrollment::Active(_) => Err(LeaseConfigurationFault::BindingContext.into()),
        }
    }

    async fn rotate(
        &self,
        binding: EnrollmentBinding,
        next: BindingGeneration,
        state: Weak<Mutex<RefreshState>>,
    ) -> RefreshCompletion {
        let dispatched = self.clock.monotonic_now();
        // An already admitted remote request can settle after retirement.
        let phase = advance_flight(
            FlightPhase::Dispatch,
            RenewalEvent::DispatchChecked {
                fenced: self.retirements.is_fenced(&binding.key()),
            },
        );
        if phase != FlightPhase::Requesting {
            return RefreshCompletion::Recheck;
        }
        let answer = self.source.refresh(&binding.credential).await;
        let phase = advance_flight(
            phase,
            RenewalEvent::RemoteReturned {
                expected: binding.credential.enrollment_id,
                answer: &answer,
            },
        );
        match (phase, answer) {
            (FlightPhase::Writing, RefreshAnswer::Rotated(grant)) => {
                let usable_until = dispatched.after(grant.expires_in);
                self.commit_rotation(binding, next, grant, usable_until, state)
                    .await
            }
            (FlightPhase::Retiring(why), _) => {
                log_refused_enrollment(why, binding.credential.enrollment_id);
                self.finish_binding(binding, why, state).await
            }
            (FlightPhase::Finished(outcome), RefreshAnswer::Rotated(_)) => {
                // The only answer with a login that is not written: it is another enrollment's.
                log_custody_failure(
                    CustodyStep::SaveRotation,
                    refusal_kind(InvalidReason::WrongEnrollment),
                    Some(binding.credential.enrollment_id),
                );
                self.completed(outcome)
            }
            (FlightPhase::Finished(outcome), _) => self.completed(outcome),
            _ => RefreshCompletion::Recheck,
        }
    }

    fn completed(&self, outcome: FlightOutcome) -> RefreshCompletion {
        match outcome {
            FlightOutcome::Unavailable(retry_after) => RefreshCompletion::Unavailable(
                retry_after.map(|delay| self.clock.monotonic_now().after(delay)),
            ),
            FlightOutcome::Invalid(fault) => RefreshCompletion::Invalid(fault),
            FlightOutcome::OversizedReply => RefreshCompletion::OversizedReply,
            // The committed lease is built where the driver still owns its token.
            FlightOutcome::Committed | FlightOutcome::Recheck => RefreshCompletion::Recheck,
        }
    }

    async fn commit_rotation(
        &self,
        previous: EnrollmentBinding,
        generation: BindingGeneration,
        grant: TokenGrant,
        usable_until: ClockInstant,
        state: Weak<Mutex<RefreshState>>,
    ) -> RefreshCompletion {
        let key = previous.key();
        let mut replacement = previous.clone();
        replacement.generation = generation;
        replacement.credential = grant.credential;
        // A rotation names the enrolling person again (`initiative/D135`); an enrollment saved
        // before the owner was recorded takes it here. A grant that names no one keeps what
        // the binding already had.
        if let Some(owner) = grant.owner_person_id {
            replacement.owner_person_id = Some(owner);
        }
        let clock = self.clock.as_ref();
        let mut progress = RotationProgress {
            started: clock.monotonic_now(),
            attempts: 0,
            next_warning: None,
        };
        let mut delay = INITIAL_RETRY_DELAY;
        let mut phase = FlightPhase::Writing;
        loop {
            phase = match phase {
                FlightPhase::Writing => {
                    progress.attempts = progress.attempts.saturating_add(1);
                    let attempt =
                        self.try_rotation_write(&state, &key, previous.generation, &replacement);
                    let next = progress.watch(clock, attempt).await;
                    if progress.next_warning.is_none()
                        && matches!(next, FlightPhase::BackingOff(_) | FlightPhase::Reconciling)
                    {
                        progress.warn(clock.monotonic_now());
                    }
                    next
                }
                FlightPhase::Reconciling => {
                    let read = timeout_at(
                        clock,
                        clock.monotonic_now().after(ROTATION_READ_TIMEOUT),
                        self.store.read_for_key(&key),
                    );
                    let observed = progress
                        .watch(clock, read)
                        .await
                        .unwrap_or(Err(CredentialStoreError::Read))
                        .inspect_err(|error| {
                            log_custody_failure(
                                CustodyStep::ReconcileRotation,
                                store_failure_kind(*error),
                                Some(key.enrollment_id),
                            );
                        })
                        .ok();
                    advance_flight(
                        phase,
                        RenewalEvent::ReconciliationRead {
                            observed: observed.as_ref(),
                            previous: previous.generation,
                            replacement: &replacement,
                        },
                    )
                }
                FlightPhase::BackingOff(_) => {
                    progress.watch(clock, clock.sleep_for(delay)).await;
                    delay = (delay * 2).min(MAX_RETRY_DELAY);
                    advance_flight(
                        phase,
                        RenewalEvent::RetryElapsed {
                            fenced: self.retirements.is_fenced(&key),
                        },
                    )
                }
                FlightPhase::Finished(FlightOutcome::Committed) => {
                    progress.saved(clock.monotonic_now());
                    if let Some(owner) = state.upgrade() {
                        owner.lock().await.observe(generation);
                    }
                    return RefreshCompletion::Committed(AccessLease {
                        token: grant.access_token,
                        usable_until,
                        binding_generation: generation,
                        key,
                    });
                }
                FlightPhase::Finished(outcome) => return self.completed(outcome),
                FlightPhase::Dispatch | FlightPhase::Requesting | FlightPhase::Retiring(_) => {
                    return RefreshCompletion::Recheck;
                }
            };
        }
    }

    async fn try_rotation_write(
        &self,
        state: &Weak<Mutex<RefreshState>>,
        key: &EnrollmentKey,
        previous: BindingGeneration,
        replacement: &EnrollmentBinding,
    ) -> FlightPhase {
        let not_saved = |failure_kind| {
            log_custody_failure(
                CustodyStep::SaveRotation,
                failure_kind,
                Some(key.enrollment_id),
            );
        };
        let clock = self.clock.as_ref();
        let deadline = clock.monotonic_now().after(ROTATION_WRITE_TIMEOUT);
        let Some(owner) = state.upgrade() else {
            return FlightPhase::Finished(FlightOutcome::Recheck);
        };
        // Admission and replace share one deadline. A lock timeout submitted nothing.
        let admission = match timeout_at(clock, deadline, owner.lock()).await {
            Ok(mut guard) => {
                if self.retirements.is_fenced(key) || !guard.observe(previous) {
                    WriteAdmission::FencedOrStale
                } else if clock.monotonic_now() >= deadline {
                    WriteAdmission::LockTimedOut
                } else {
                    WriteAdmission::Admitted
                }
            }
            Err(_) => WriteAdmission::LockTimedOut,
        };
        drop(owner);
        if admission == WriteAdmission::LockTimedOut {
            not_saved("lock_error");
        }
        let phase = advance_flight(FlightPhase::Writing, RenewalEvent::WriteAdmitted(admission));
        if phase != FlightPhase::Writing {
            return phase;
        }
        // Once submitted, a timeout requires a successful ordered read before another write.
        let result = timeout_at(clock, deadline, self.store.replace(previous, replacement))
            .await
            .ok();
        match result {
            Some(Ok(_)) => {}
            Some(Err(error)) => not_saved(store_failure_kind(error)),
            None => not_saved("storage_error"),
        }
        advance_flight(phase, RenewalEvent::WriteReturned(result))
    }

    async fn finish_binding(
        &self,
        binding: EnrollmentBinding,
        why: EnrollmentEnd,
        state: Weak<Mutex<RefreshState>>,
    ) -> RefreshCompletion {
        let key = binding.key();
        let Some(state) = state.upgrade() else {
            return RefreshCompletion::Recheck;
        };
        let attempt = {
            let mut owner = state.lock().await;
            if !owner.observe(binding.generation) {
                return RefreshCompletion::Recheck;
            }
            let Some(attempt) = self
                .retirements
                .record_owner_ending(&key, binding.generation, why)
            else {
                return RefreshCompletion::Recheck;
            };
            attempt
        };

        let started = self.clock.monotonic_now();
        let deadline = started.after(ENDING_CLEANUP_LIMIT);
        if self.supervised_retirement.load(Ordering::Acquire) {
            return RefreshCompletion::Ended { why, deadline };
        }
        match self
            .finish_retirement_attempt(&key, &attempt, started, &state)
            .await
        {
            Ok(ConditionalWrite::Superseded) => RefreshCompletion::Recheck,
            Ok(ConditionalWrite::Applied) | Err(_) => RefreshCompletion::Ended { why, deadline },
        }
    }

    async fn finish_retirement_attempt(
        &self,
        key: &EnrollmentKey,
        attempt: &RetirementAttempt,
        started: ClockInstant,
        state: &Mutex<RefreshState>,
    ) -> Result<ConditionalWrite, CredentialStoreError> {
        let deadline = started.after(ENDING_CLEANUP_LIMIT);
        let not_retired = |failure_kind| {
            log_custody_failure(
                CustodyStep::RetireEnrollment,
                failure_kind,
                Some(key.enrollment_id),
            );
        };
        let lock_timed_out = || {
            not_retired("lock_error");
            CredentialStoreError::CleanupTimedOut
        };
        let _cleanup = timeout_at(self.clock.as_ref(), deadline, attempt.cleanup.lock())
            .await
            .map_err(|_| lock_timed_out())?;
        if !self
            .retirements
            .pending_attempt(key)
            .is_some_and(|current| current.same_cleanup(attempt))
        {
            return Ok(ConditionalWrite::Superseded);
        }
        let outcome = loop {
            let observed = self
                .read_for_cleanup(deadline)
                .await
                .inspect_err(|error| not_retired(store_failure_kind(*error)))?;
            let RetirementEffect::Cleanup(decision) = read_effect(
                RetirementState::pending(attempt.request),
                RetirementEvent::InitialCleanupRead {
                    key,
                    observed: &observed,
                },
            )?
            else {
                return Err(CredentialStoreError::Read);
            };
            match decision {
                CleanupDecision::Settle(outcome) => break outcome,
                CleanupDecision::Remove(generation) => {
                    let observed = timeout_at(self.clock.as_ref(), deadline, state.lock())
                        .await
                        .map_err(|_| lock_timed_out())?
                        .observe(generation);
                    if observed
                        && self
                            .end_binding(key, generation, attempt.request, started)
                            .await?
                            == ConditionalWrite::Applied
                    {
                        break RetirementOutcome::Durable;
                    }
                }
            }
        };
        self.retirements.settle(key, attempt, outcome);
        Ok(match outcome {
            RetirementOutcome::Durable => ConditionalWrite::Applied,
            RetirementOutcome::Superseded | RetirementOutcome::StaleOwnerEnding => {
                ConditionalWrite::Superseded
            }
        })
    }

    async fn read_for_cleanup(
        &self,
        deadline: ClockInstant,
    ) -> Result<EnrollmentMetadata, CredentialStoreError> {
        if self.clock.monotonic_now() >= deadline {
            return Err(CredentialStoreError::CleanupTimedOut);
        }
        timeout_at(self.clock.as_ref(), deadline, self.store.read_metadata())
            .await
            .map_err(|_| CredentialStoreError::CleanupTimedOut)?
    }

    /// Logs every store call that fails, also when a later one then ends the binding.
    async fn end_binding(
        &self,
        key: &EnrollmentKey,
        generation: BindingGeneration,
        request: RetirementRequest,
        started: ClockInstant,
    ) -> Result<ConditionalWrite, CredentialStoreError> {
        let deadline = started.after(ENDING_CLEANUP_LIMIT);
        let write_deadline = started.after(ENDING_CLEANUP_LIMIT - ENDING_READ_RESERVE);
        let not_ended = |error| {
            log_custody_failure(
                CustodyStep::RetireEnrollment,
                store_failure_kind(error),
                Some(key.enrollment_id),
            );
            error
        };
        let log_failed_write = |reply: Option<Result<ConditionalWrite, CredentialStoreError>>| {
            if let Err(error) = reply.unwrap_or(Err(CredentialStoreError::CleanupTimedOut)) {
                not_ended(error);
            }
            reply
        };
        if self.clock.monotonic_now() >= write_deadline {
            return Err(not_ended(CredentialStoreError::CleanupTimedOut));
        }
        let pending = RetirementState::pending(request);
        let removed = timeout_at(
            self.clock.as_ref(),
            write_deadline,
            self.store.remove(generation, request.why),
        )
        .await
        .ok();
        let mut effect = read_effect(
            pending,
            RetirementEvent::RemoveReturned(log_failed_write(removed)),
        )?;
        loop {
            let RetirementEffect::EndingWrite(decision) = effect else {
                return Err(CredentialStoreError::Read);
            };
            effect = match decision {
                EndingWriteDecision::Finished(result) => return result,
                EndingWriteDecision::ReadBack => {
                    let observed =
                        timeout_at(self.clock.as_ref(), deadline, self.store.read_metadata())
                            .await
                            .unwrap_or(Err(CredentialStoreError::CleanupTimedOut))
                            .map_err(not_ended)?;
                    read_effect(
                        pending,
                        RetirementEvent::SubmittedWriteReadback {
                            key,
                            generation,
                            observed: &observed,
                        },
                    )?
                }
                EndingWriteDecision::MarkUnusable => {
                    if self.clock.monotonic_now() >= write_deadline {
                        return Err(not_ended(CredentialStoreError::CleanupTimedOut));
                    }
                    let marked = timeout_at(
                        self.clock.as_ref(),
                        write_deadline,
                        self.store.mark_unusable(generation, request.why),
                    )
                    .await
                    .ok();
                    read_effect(
                        pending,
                        RetirementEvent::MarkUnusableReturned(log_failed_write(marked)),
                    )?
                }
            };
        }
    }
}

#[cfg(test)]
#[path = "refresh_owner_test.rs"]
mod tests;
