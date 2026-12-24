use crate::{
    Failure, PoolRequest,
    reports::{Delivery, backoff, retry_on_link},
    service::Service,
    wire_mapping::{self, ALL, text},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use central_link_protocol::{harness_accounts_mac_rpc::*, person_link_rpc::*};
use router_clock::ClockInstant;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};
use switchboard_account_contracts::{AccountHarnessKind, CeremonyId, ExhaustionScope};
use switchboard_message_system::harness_accounts::AccountRegistration;

const CHECK_INTERVAL: Duration = Duration::from_secs(300);
const COALESCE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Trigger {
    Registration,
    Change,
    Check,
    Retry,
}

/// The socket is temporary. Only a change of target invalidates its accepted rows.
#[derive(Default)]
struct Publisher {
    target: Option<HarnessMachineTarget>,
    accepted: BTreeMap<AccountHarnessKind, MachineHarnessSnapshotWire>,
    usage_after: BTreeMap<AccountHarnessKind, ClockInstant>,
    check: Option<ClockInstant>,
    checking: bool,
    change: Option<ClockInstant>,
    resets: BTreeMap<AccountHarnessKind, ClockInstant>,
    retry: Option<ClockInstant>,
    failures: u32,
    pending: BTreeSet<AccountHarnessKind>,
    warned: BTreeSet<AccountHarnessKind>,
}

impl Publisher {
    fn register(&mut self, target: &HarnessMachineTarget, now: ClockInstant) {
        if self.target.is_none() || self.checking || self.resets.values().any(|at| *at <= now) {
            self.arm(now);
        }
        self.checking = false;
        if self.target.as_ref() != Some(target) {
            self.target = Some(target.clone());
            self.accepted.clear();
            self.usage_after.clear();
            self.resets.clear();
            self.pending.clear();
        }
        self.retry = None;
        self.failures = 0;
        self.change = None;
    }

    fn arm(&mut self, at: ClockInstant) {
        self.check = Some(self.check.map_or(at, |due| due.min(at)));
    }

    fn observe_reset(
        &mut self,
        kind: AccountHarnessKind,
        snapshot: &MachineHarnessSnapshotWire,
        service: &Service,
    ) {
        self.resets.remove(&kind);
        let pool = &snapshot.exhaustion;
        if pool.usable_count == 0
            && pool.blocked_count > 0
            && let Some(reset) = pool.earliest_reset_at_ms
        {
            let left = reset.0.saturating_sub(service.now());
            if left > 0 {
                self.resets.insert(
                    kind,
                    service.clock.monotonic_now() + Duration::from_millis(left.unsigned_abs()),
                );
            }
        }
    }

    async fn next(&mut self, service: &Service) -> Trigger {
        loop {
            let now = service.clock.monotonic_now();
            // A refresh may be waiting on provider I/O. Keep processing
            // events and retries, but never start a second refresh over it.
            let (check, reset) = if self.checking {
                (None, None)
            } else {
                (self.check, self.resets.values().copied().min())
            };
            let due = |at: Option<ClockInstant>| at.is_some_and(|at| at <= now);
            if due(check) || due(reset) {
                if due(check) {
                    self.check = None;
                }
                self.resets.retain(|_, at| *at > now);
                self.checking = true;
                return Trigger::Check;
            }
            if due(self.change) {
                self.change = None;
                return Trigger::Change;
            }
            if due(self.retry) {
                self.retry = None;
                return Trigger::Retry;
            }
            let deadline = [check, reset, self.change, self.retry]
                .into_iter()
                .flatten()
                .min();
            tokio::select! {
                () = service.wake.notified() => {
                    let now = service.clock.monotonic_now();
                    self.change.get_or_insert(now + COALESCE);
                    self.arm(now + CHECK_INTERVAL);
                }
                () = async {
                    match deadline {
                        Some(at) => service.clock.sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => {}
            }
        }
    }

    fn should_publish(
        &mut self,
        kind: AccountHarnessKind,
        candidate: &MachineHarnessSnapshotWire,
        trigger: Trigger,
        now: ClockInstant,
    ) -> bool {
        let Some(old) = self.accepted.get(&kind) else {
            return true;
        };
        if wire_mapping::state_changed(old, candidate) {
            return true;
        }
        if !wire_mapping::usage_changed(old, candidate) {
            return false;
        }
        if self.pending.contains(&kind) {
            return true;
        }
        // A reconnect must not pull a pending usage check forward.
        if matches!(trigger, Trigger::Change | Trigger::Retry)
            || (trigger == Trigger::Registration && self.check.is_some())
        {
            return false;
        }
        if let Some(&after) = self.usage_after.get(&kind)
            && now < after
        {
            self.arm(after);
            return false;
        }
        true
    }

    fn accept(
        &mut self,
        kind: AccountHarnessKind,
        candidate: MachineHarnessSnapshotWire,
        now: ClockInstant,
    ) {
        if self
            .accepted
            .get(&kind)
            .is_some_and(|previous| !wire_mapping::state_changed(previous, &candidate))
        {
            self.usage_after.insert(kind, now + CHECK_INTERVAL);
        }
        self.accepted.insert(kind, candidate);
        self.pending.remove(&kind);
    }
}

impl Service {
    fn public_key(
        &self,
        link: &AccountRegistration,
    ) -> Result<MachineHandoffPublicKeyWire, Failure> {
        Ok(MachineHandoffPublicKeyWire {
            enrollment_id: link.target.enrollment_id.clone(),
            kid: text(self.identity.kid())?,
            ml_dsa_65_public_key_b64: text(STANDARD.encode(self.identity.public_key_bytes()))?,
        })
    }
    async fn register_key(
        &self,
        link: &AccountRegistration,
    ) -> Result<Option<MachineHandoffPublicKeyWire>, Failure> {
        use RegisterMachineHandoffKeyReply as Reply;
        let key = self.public_key(link)?;
        let id = String::from(CeremonyId::new_v7(
            self.now().unsigned_abs(),
            self.random()?,
        ));
        let body = RegisterMachineHandoffKey {
            operation_id: id.parse().map_err(|_| Failure::Custody)?,
            key: key.clone(),
        };
        let mut lost = false;
        match retry_on_link(
            self.clock.as_ref(),
            || self.send::<RegisterMachineHandoffKeyRpc>(link, body.clone()),
            &mut lost,
            None,
        )
        .await
        {
            Delivery::Reply(Reply::Accepted {}) => Ok(Some(key)),
            Delivery::Reconnect
            | Delivery::Reply(Reply::Refused {
                reason: RegisterMachineHandoffKeyRefusal::AuthorityLapsed {},
            }) => Err(Failure::Custody),
            Delivery::Reply(Reply::Refused { .. }) | Delivery::Retry | Delivery::Stop => {
                tracing::error!("handoff key registration refused");
                Ok(None)
            }
        }
    }

    async fn snapshot(
        &self,
        link: &AccountRegistration,
        kind: AccountHarnessKind,
        refresh: bool,
        key: Option<MachineHandoffPublicKeyWire>,
    ) -> Result<MachineHarnessSnapshotWire, Failure> {
        let scope = ExhaustionScope {
            machine_id: self.machine.clone(),
            owner_person_id: self.owner.clone(),
            harness: kind,
        };
        let request = PoolRequest {
            scope: &scope,
            requester: &self.owner,
            limit_id: None,
            active_sessions: &[],
        };
        let status = self.accounts.snapshot(request, refresh).await?;
        wire_mapping::snapshot(&link.target, status, key, self.discoveries(kind).await)
    }

    // None ends this link. A successful publish is the only reason a
    // completed check should schedule a follow-up.
    async fn publish_sample(
        &self,
        link: &AccountRegistration,
        publisher: &mut Publisher,
        trigger: Trigger,
        kind: AccountHarnessKind,
        sample: Result<MachineHarnessSnapshotWire, Failure>,
    ) -> Option<bool> {
        use PublishMachineHarnessSnapshotReply as Reply;
        let Ok(mut snapshot) = sample else {
            publisher.pending.insert(kind);
            return Some(false);
        };
        if !serde_json::to_vec(&snapshot).is_ok_and(|bytes| harness_snapshot_fits(bytes.len())) {
            for profile in &mut snapshot.profiles {
                profile.extension_discoveries.clear();
            }
            if publisher.warned.insert(kind) {
                tracing::warn!(?kind, "omitted oversized skill discovery");
            }
        }
        publisher.observe_reset(kind, &snapshot, self);
        if !publisher.should_publish(kind, &snapshot, trigger, self.clock.monotonic_now()) {
            publisher.pending.remove(&kind);
            return Some(false);
        }
        // Leave the previous baseline intact if disconnect cancels the await.
        publisher.pending.insert(kind);
        let request = PublishMachineHarnessSnapshot {
            snapshot: snapshot.clone(),
        };
        match self
            .send::<PublishMachineHarnessSnapshotRpc>(link, request)
            .await
            .0
        {
            Delivery::Reply(Reply::Accepted {}) => {
                publisher.accept(kind, snapshot, self.clock.monotonic_now());
                return Some(true);
            }
            Delivery::Retry => {}
            Delivery::Reconnect
            | Delivery::Reply(Reply::Refused {
                reason: PublishMachineHarnessSnapshotRefusal::AuthorityLapsed {},
            }) => return None,
            Delivery::Reply(Reply::Refused { .. }) | Delivery::Stop => {
                publisher.pending.remove(&kind);
                tracing::error!(?kind, "snapshot refused");
            }
        }

        Some(false)
    }

    fn finish_pass(&self, publisher: &mut Publisher, trigger: Trigger, sent: bool) {
        let now = self.clock.monotonic_now();
        if sent && matches!(trigger, Trigger::Check | Trigger::Retry) {
            publisher.arm(now + CHECK_INTERVAL);
        }
        if publisher.pending.is_empty() {
            publisher.retry = None;
            publisher.failures = 0;
        } else if publisher.retry.is_none() {
            publisher.retry = Some(now + backoff(publisher.failures));
            publisher.failures = publisher.failures.saturating_add(1);
        }
        if trigger == Trigger::Check {
            publisher.checking = false;
        }
        #[cfg(test)]
        self.completed_publication_passes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    async fn publish_cached(
        &self,
        link: &AccountRegistration,
        publisher: &mut Publisher,
        trigger: Trigger,
        key: Option<&MachineHandoffPublicKeyWire>,
    ) -> Option<()> {
        let mut sent = false;
        for kind in ALL {
            if trigger == Trigger::Retry && !publisher.pending.contains(&kind) {
                continue;
            }
            let sample = self.snapshot(link, kind, false, key.cloned()).await;
            sent |= self
                .publish_sample(link, publisher, trigger, kind, sample)
                .await?;
        }
        self.finish_pass(publisher, trigger, sent);
        Some(())
    }

    async fn check_quota(
        &self,
        link: &AccountRegistration,
        publisher: &mut Publisher,
        key: Option<&MachineHandoffPublicKeyWire>,
    ) -> Option<()> {
        let mut sent = false;
        for kind in ALL {
            let refresh = self.snapshot(link, kind, true, key.cloned());
            tokio::pin!(refresh);
            let mut interrupted = false;
            let mut sample = loop {
                tokio::select! {
                    sample = &mut refresh => break sample,
                    trigger = publisher.next(self) => {
                        self.publish_cached(link, publisher, trigger, key).await?;
                        interrupted = true;
                    }
                }
            };
            // The read might have sampled an older revision before the
            // intervening event. Read the refreshed cache in publication order.
            if interrupted {
                sample = self.snapshot(link, kind, false, key.cloned()).await;
            }
            sent |= self
                .publish_sample(link, publisher, Trigger::Check, kind, sample)
                .await?;
        }
        self.finish_pass(publisher, Trigger::Check, sent);
        Some(())
    }

    async fn publish_registered(
        &self,
        link: AccountRegistration,
        publisher: &mut Publisher,
    ) -> Option<()> {
        let key = self.register_key(&link).await.ok()?;
        self.key_registered
            .send_replace(key.as_ref().map(|_| link.clone()));
        publisher.register(&link.target, self.clock.monotonic_now());
        self.publish_cached(&link, publisher, Trigger::Registration, key.as_ref())
            .await?;
        self.ready.send_replace(Some(link.clone()));
        loop {
            match publisher.next(self).await {
                Trigger::Check => self.check_quota(&link, publisher, key.as_ref()).await?,
                trigger => {
                    self.publish_cached(&link, publisher, trigger, key.as_ref())
                        .await?
                }
            }
        }
    }

    pub async fn publish_loop(self: Arc<Self>) {
        let mut links = self.registered.subscribe();
        let mut publisher = Publisher::default();
        self.bootstrap_sync().await;
        loop {
            let link = links.borrow_and_update().clone();
            if let Some(link) = link {
                tokio::select! {
                    result = links.changed() => if result.is_err() { return },
                    _ = self.publish_registered(link, &mut publisher) => {
                        if links.changed().await.is_err() {
                            return;
                        }
                    }
                }
                self.ready.send_replace(None);
                self.key_registered.send_replace(None);
            } else if links.changed().await.is_err() {
                return;
            }
        }
    }
}
