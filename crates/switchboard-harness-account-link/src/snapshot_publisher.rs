use crate::{
    Failure, PoolRequest,
    reports::{backoff, retry_on_link},
    service::{Delivery, Service},
    wire_mapping::{self, ALL, text},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use central_link_protocol::{
    harness_accounts_mac_rpc::{
        PublishMachineHarnessSnapshot, PublishMachineHarnessSnapshotRefusal,
        PublishMachineHarnessSnapshotReply, PublishMachineHarnessSnapshotRpc,
        RegisterMachineHandoffKey, RegisterMachineHandoffKeyRefusal,
        RegisterMachineHandoffKeyReply, RegisterMachineHandoffKeyRpc,
    },
    person_link_rpc::{
        MachineHandoffPublicKeyWire, MachineHarnessSnapshotWire, harness_snapshot_fits,
    },
};

use std::sync::Arc;
use switchboard_account_contracts::{AccountHarnessKind, CeremonyId, ExhaustionScope};
use switchboard_message_system::harness_accounts::AccountRegistration;

use crate::publisher_state::{CHECK_INTERVAL, Publisher, Trigger};

/// Central checks the key first and then measures and stores the snapshot without it.
fn fits_central(snapshot: &mut MachineHarnessSnapshotWire) -> bool {
    let key = snapshot.handoff_key.take();
    let fits = serde_json::to_vec(&*snapshot).is_ok_and(|bytes| harness_snapshot_fits(bytes.len()));
    snapshot.handoff_key = key;
    fits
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
            self.work_activity(link).ok_or(Failure::Custody)?,
            None,
        )
        .await
        {
            Delivery::Reply(Reply::Accepted {}) => Ok(Some(key)),
            Delivery::Reconnect
            | Delivery::Reply(Reply::Refused {
                reason: RegisterMachineHandoffKeyRefusal::AuthorityLapsed {},
            }) => Err(Failure::Custody),
            Delivery::Reply(Reply::Refused { .. }) | Delivery::Retry(_) | Delivery::Stop => {
                tracing::error!("handoff key registration refused");
                Ok(None)
            }
        }
    }

    async fn snapshot(
        self: &Arc<Self>,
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

    fn snapshot_fault(&self, kind: AccountHarnessKind, reason: Option<String>) {
        let mut faults = self
            .snapshot_faults
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(reason) = reason {
            faults.insert(kind, reason);
        } else {
            faults.remove(&kind);
        }
    }

    fn retry_snapshot(
        &self,
        link: &AccountRegistration,
        publisher: &mut Publisher,
        kind: AccountHarnessKind,
        reason: &str,
    ) -> Option<()> {
        let retry = publisher.pending.entry(kind).or_default();
        retry.failures += 1;
        let state = if backoff(retry.failures).is_some() {
            "retry scheduled"
        } else {
            "circuit open, waiting for Central activity or a change"
        };
        self.snapshot_fault(
            kind,
            Some(format!(
                "{reason} after {} attempts ({state})",
                retry.failures
            )),
        );
        if let Some(delay) = backoff(retry.failures) {
            retry.at = Some(self.clock.monotonic_now() + delay);
        } else {
            tracing::warn!(
                ?kind,
                attempts = retry.failures,
                "Snapshot still owed. Waiting for Central activity or a change"
            );
            retry.at = None;
            retry.parked = Some(self.work_activity(link)?);
        }
        Some(())
    }

    // None ends this link. A successful publish is the only reason a
    // completed check should schedule a follow-up.
    pub(crate) async fn publish_sample(
        &self,
        link: &AccountRegistration,
        publisher: &mut Publisher,
        trigger: Trigger,
        kind: AccountHarnessKind,
        sample: Result<MachineHarnessSnapshotWire, Failure>,
    ) -> Option<bool> {
        use PublishMachineHarnessSnapshotReply as Reply;
        if let Some(retry) = publisher.pending.get(&kind)
            && (retry.parked.is_some()
                || retry.at.is_some_and(|at| at > self.clock.monotonic_now()))
        {
            return Some(false);
        }
        let mut snapshot = match sample {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.retry_snapshot(link, publisher, kind, error.code())?;
                return Some(false);
            }
        };
        if !fits_central(&mut snapshot) {
            for profile in &mut snapshot.profiles {
                profile.extension_discoveries.clear();
            }
            if publisher.warned.insert(kind) {
                tracing::warn!(?kind, "omitted oversized skill discovery");
            }
        }
        publisher.observe_reset(kind, &snapshot, self.clock.as_ref());
        if !publisher.should_publish(kind, &snapshot, trigger, self.clock.monotonic_now()) {
            publisher.pending.remove(&kind);
            self.snapshot_fault(kind, None);
            return Some(false);
        }
        // Leave the previous baseline intact if disconnect cancels the await.
        publisher.pending.entry(kind).or_default();
        let request = PublishMachineHarnessSnapshot {
            snapshot: snapshot.clone(),
        };
        match self
            .send::<PublishMachineHarnessSnapshotRpc>(link, request)
            .await
            .0
        {
            Delivery::Reply(Reply::Accepted {}) => {
                self.snapshot_fault(kind, None);
                publisher.accept(kind, snapshot, self.clock.monotonic_now());
                return Some(true);
            }
            Delivery::Retry(reason) => self.retry_snapshot(link, publisher, kind, reason)?,
            Delivery::Reconnect
            | Delivery::Reply(Reply::Refused {
                reason: PublishMachineHarnessSnapshotRefusal::AuthorityLapsed {},
            }) => {
                self.snapshot_fault(kind, Some("snapshot needs new Central registration".into()));
                return None;
            }
            Delivery::Reply(Reply::Refused { reason }) => {
                self.snapshot_fault(kind, Some(format!("Central refused snapshot ({reason:?})")));
                publisher.pending.remove(&kind);
            }
            Delivery::Stop => {
                self.snapshot_fault(kind, Some("Central call refused or frame invalid".into()));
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
        if trigger == Trigger::Check {
            publisher.checking = false;
        }
        #[cfg(test)]
        self.completed_publication_passes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    async fn publish_cached(
        self: &Arc<Self>,
        link: &AccountRegistration,
        publisher: &mut Publisher,
        trigger: Trigger,
        key: Option<&MachineHandoffPublicKeyWire>,
    ) -> Option<()> {
        let mut sent = false;
        for kind in ALL {
            if trigger == Trigger::Retry && !publisher.pending.contains_key(&kind) {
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
        self: &Arc<Self>,
        link: &AccountRegistration,
        publisher: &mut Publisher,
        key: Option<&MachineHandoffPublicKeyWire>,
    ) -> Option<()> {
        let mut sent = false;
        // Cached publication also needs a reader. Keep polling every refresh
        // that may hold one while we publish, and cancel them on disconnect.
        let mut refreshes = tokio::task::JoinSet::new();
        for kind in ALL {
            let service = self.clone();
            let link = link.clone();
            let key = key.cloned();
            refreshes.spawn(async move { (kind, service.snapshot(&link, kind, true, key).await) });
        }
        let mut interrupted = false;
        while !refreshes.is_empty() {
            let (kind, mut sample) = tokio::select! {
                Some(result) = refreshes.join_next() => match result {
                    Ok(result)=>result,
                    Err(error)=>{tracing::error!(%error,"quota refresh stopped before publication");return None;}
                },
                trigger = publisher.next(self.clock.as_ref(), &self.wake) => {
                    self.publish_cached(link, publisher, trigger, key).await?;
                    interrupted = true;
                    continue;
                }
            };
            // A cached pass may already have published a newer revision.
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
        self: &Arc<Self>,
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
            match publisher.next(self.clock.as_ref(), &self.wake).await {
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
