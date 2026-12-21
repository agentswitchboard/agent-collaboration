//! One applying turn owns a verified stamp and its guarded effects.
use crate::{
    organization_authority::{
        OfferStamp, ReplayStanding, StampApplication, StampMachine, StampMutation, StampRefusal,
        StoredStampRead, StoredStatementFacts, VerifiedFleetOrganizationStatement,
    },
    organization_change::{
        OrganizationChangeKind, OrganizationChangeOrigin, OrganizationChangeRecord,
    },
    stamp_standing_cache::{StampStanding, StandingCache},
    stamp_store::{StampStore, StampWrite},
};
use central_storage::{AlarmUpdate, BatchOutcome, EngineAlarmPlan, StatementBatch, StoreFailure};
use fleet_contracts::{
    DigestFailure, FleetOrganizationStatementRefusal, OrganizationStatementDigestReply,
    ProvisionFailure, ProvisionOrganization, ProvisionOrganizationResult,
    ReadOrganizationStatementDigest, StoredStatementRefusal,
};
use fleet_runtime::FleetRuntime;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use futures_util::future::BoxFuture;
use state_machine_core::TransitionError;
use std::sync::Arc;

/// A stored facts read on the shared port may lack configured trust.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum StoredStampVerificationFailure {
    #[error("Fleet organization statement trust configuration is invalid")]
    InvalidConfiguration,
    #[error(transparent)]
    Verification(#[from] StoredStatementRefusal),
}

pub trait StampVerification: Send + Sync {
    fn verify_statement<'a>(
        &'a self,
        statement: &'a str,
    ) -> BoxFuture<'a, Result<VerifiedFleetOrganizationStatement, FleetOrganizationStatementRefusal>>;

    fn verify_stored_statement_facts<'a>(
        &'a self,
        statement: &'a str,
    ) -> BoxFuture<'a, Result<StoredStatementFacts, StoredStampVerificationFailure>>;
}

/// The committed stamp decision, kept off the provisioning wire.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OrganizationProvisioningOutcome {
    Initialized,
    Replaced,
    RepairReplay,
}

pub trait OrganizationRosterRecorder: Send + Sync {
    fn record_provisioned_organization<'a>(
        &'a self,
        organization_id: &'a fleet_identity_protocol::OrganizationId,
    ) -> BoxFuture<'a, Result<(), StoreFailure>>;
}

pub struct SignInService<'owner, Host: CentralStore, Stores: WorkspaceStores> {
    execution: &'owner FleetRuntime<Host, Stores>,
    store: &'owner dyn StampStore,
    standing: &'owner StandingCache,
    roster: Option<Arc<dyn OrganizationRosterRecorder>>,
    verify: Option<Arc<dyn StampVerification>>,
}

impl<'owner, H: CentralStore, S: WorkspaceStores> SignInService<'owner, H, S> {
    pub fn for_owning_runtime(
        execution: &'owner FleetRuntime<H, S>,
        store: &'owner dyn StampStore,
        standing: &'owner StandingCache,
        verify: Option<Arc<dyn StampVerification>>,
    ) -> Self {
        Self {
            execution,
            store,
            standing,
            verify,
            roster: None,
        }
    }

    #[must_use]
    pub fn with_organization_roster_recorder(
        mut self,
        recorder: Option<Arc<dyn OrganizationRosterRecorder>>,
    ) -> Self {
        self.roster = recorder;
        self
    }

    pub async fn prepare_standing(&self) -> Result<(), StoreFailure> {
        let authority = self.standing;
        if let Some(observed_under) = authority.needs_check() {
            let stored = self.store.read_stamp().await?;
            if let StoredStampRead::Stamped(stamp) = &stored
                && stamp.organization_id() != self.execution.organization()
            {
                return Err(fleet_runtime_ports::workspace_decode_error::corrupt(
                    "signin_organization_identity.id",
                ));
            }
            let verified = match &stored {
                StoredStampRead::Unprovisioned => None,
                StoredStampRead::Stamped(stamp) => {
                    let check = self.verify.as_deref().ok_or(StoreFailure::Unavailable)?;
                    Some(check.verify_statement(stamp.statement()).await)
                }
            };
            authority.record_stamp_observation(
                observed_under,
                &stored,
                verified
                    .as_ref()
                    .map(|result| result.as_ref().map_err(|reason| *reason)),
            );
        }
        Ok(())
    }
    pub async fn provision_organization(
        &self,
        request: &ProvisionOrganization,
    ) -> Result<ProvisionOrganizationResult, ProvisionFailure> {
        self.provision_organization_with_outcome(request).await?;
        Ok(ProvisionOrganizationResult::Provisioned {})
    }

    pub async fn provision_organization_with_outcome(
        &self,
        request: &ProvisionOrganization,
    ) -> Result<OrganizationProvisioningOutcome, ProvisionFailure> {
        use OrganizationProvisioningOutcome as Outcome;
        use ProvisionFailure as Failure;
        if &request.organization_id != self.execution.organization() {
            return Err(Failure::OrganizationMismatch);
        }
        self.prepare_standing().await?;
        let check = self.verify.as_deref().ok_or(Failure::Unavailable)?;
        let verified = check
            .verify_statement(request.organization_statement.as_str())
            .await
            .map_err(|reason| {
                self.execution.observe(
                    fleet_contracts::CentralObservation::OrganizationStatementRefused {
                        organization: self.execution.organization().clone(),
                        refusal: reason,
                    },
                );
                match reason {
                    FleetOrganizationStatementRefusal::OrganizationMismatch => {
                        Failure::OrganizationMismatch
                    }
                    FleetOrganizationStatementRefusal::VerificationUnavailable(_)
                    | FleetOrganizationStatementRefusal::InvalidConfiguration => {
                        Failure::Unavailable
                    }
                    FleetOrganizationStatementRefusal::Malformed
                    | FleetOrganizationStatementRefusal::WrongTokenType
                    | FleetOrganizationStatementRefusal::UnsupportedAlgorithm
                    | FleetOrganizationStatementRefusal::BadSignature
                    | FleetOrganizationStatementRefusal::WrongPurpose
                    | FleetOrganizationStatementRefusal::UnsupportedVersion
                    | FleetOrganizationStatementRefusal::WrongIssuer
                    | FleetOrganizationStatementRefusal::WrongAudience
                    | FleetOrganizationStatementRefusal::LifetimeExceedsPolicy
                    | FleetOrganizationStatementRefusal::Expired
                    | FleetOrganizationStatementRefusal::NotYetValid => Failure::InvalidStatement,
                }
            })?;
        #[cfg(feature = "test-support")]
        self.execution
            .pause_points()
            .reached_central(fleet_runtime::PausePoint::BeforeSignInSample)
            .await;
        let _turn = self.execution.take_central_turn().await;
        self.prepare_standing().await?;
        let now = self.execution.clock().now();
        verified.require_valid_at(now).map_err(|reason| {
            self.execution.observe(
                fleet_contracts::CentralObservation::OrganizationStatementRefused {
                    organization: self.execution.organization().clone(),
                    refusal: reason.into(),
                },
            );
            Failure::InvalidStatement
        })?;
        let stored_trusted = self.standing.cached_standing_at(now) != StampStanding::Refused;
        let stored = self.store.read_stamp().await?;
        let replay = if stored_trusted {
            ReplayStanding::TrustedAt(now)
        } else {
            ReplayStanding::Refused
        };
        let application = StampMachine::applying_plan(
            &stored,
            OfferStamp {
                verified: &verified,
                compact: request.organization_statement.as_str(),
                replay,
            },
        )
        .map_err(|reason| match reason {
            TransitionError::Domain(StampRefusal::OrganizationMismatch) => {
                Failure::OrganizationMismatch
            }
            TransitionError::Domain(StampRefusal::StaleOrganizationStatement) => {
                Failure::StaleStatement
            }
            TransitionError::Domain(StampRefusal::MalformedStoredStatement)
            | TransitionError::NotAllowed { .. }
            | TransitionError::Stale => Failure::Unavailable,
        })?;
        // A verified entry can outlive a failed local write. A committed stamp
        // must never precede its global entry, including on alarm repair.
        if let Some(roster) = &self.roster {
            roster
                .record_provisioned_organization(self.execution.organization())
                .await
                .map_err(|_| Failure::Unavailable)?;
        }
        let stamp = match application {
            StampApplication::Write(stamp) => stamp,
            StampApplication::RepairReplay => {
                let repair = async {
                    require_applied_alarm_repair(
                        self.execution
                            .statement_host()
                            .run_batch(StatementBatch {
                                statements: vec![],
                                alarm: AlarmUpdate::Engine(EngineAlarmPlan::Recompute),
                            })
                            .await?,
                    )
                }
                .await;
                repair.map_err(|error| match error {
                    StoreFailure::Unavailable | StoreFailure::AnswerLost => Failure::OutcomeUnknown,
                    StoreFailure::Corrupt { .. } | StoreFailure::AlarmUnpublishable { .. } => {
                        Failure::Unavailable
                    }
                })?;
                self.standing.invalidate_cached_standing();
                return Ok(Outcome::RepairReplay);
            }
        };
        let (outcome, kind, request_id) = match &stamp {
            StampMutation::Initialize(accepted) => (
                Outcome::Initialized,
                OrganizationChangeKind::OrganizationProvisioned,
                accepted.organization_id().as_str().to_owned(),
            ),
            StampMutation::Replace { accepted, .. } => (
                Outcome::Replaced,
                OrganizationChangeKind::StampRenewed,
                accepted.digest().as_str().to_owned(),
            ),
        };
        let record = OrganizationChangeRecord {
            id: uuid::Uuid::parse_str(&self.execution.ids().new_id().to_string())
                .map_err(|_| Failure::Unavailable)?,
            request_id: request_id.try_into()?,
            kind,
            origin: OrganizationChangeOrigin::SignInProvisioning {},
            target_id: stamp
                .accepted_organization_stamp()
                .organization_id()
                .as_str()
                .to_owned(),
            created_at_millis: now
                .unix_millis()
                .try_into()
                .map_err(|_| Failure::Unavailable)?,
        };

        let write = StampWrite {
            mutation: stamp,
            now_ms: now.unix_millis(),
            issued_seconds: verified.issued_at().0,
            expires_seconds: verified.expires_at().0,
            audit: record,
        };
        #[cfg(feature = "test-support")]
        self.execution
            .pause_points()
            .reached_central(fleet_runtime::PausePoint::AfterSignInSample)
            .await;
        match self.store.write_stamp(write).await? {
            BatchOutcome::Applied { .. } => {}
            // A rejected statement keeps main's store-outage answer on this path.
            BatchOutcome::StatementRejected { .. } => return Err(Failure::Unavailable),
            _ => return Err(Failure::StaleStatement),
        }
        self.standing.invalidate_cached_standing();
        #[cfg(feature = "test-support")]
        if self.execution.test_faults().take_lost_provisioning_reply() {
            return Err(Failure::OutcomeUnknown);
        }
        Ok(outcome)
    }
    pub async fn read_statement_digest(
        &self,
        request: &ReadOrganizationStatementDigest,
    ) -> Result<OrganizationStatementDigestReply, DigestFailure> {
        use DigestFailure as Failure;
        if &request.organization_id != self.execution.organization() {
            return Err(Failure::OrganizationMismatch);
        }
        let StoredStampRead::Stamped(stamp) = self
            .store
            .read_stamp()
            .await
            .map_err(|_| Failure::Unavailable)?
        else {
            return Err(Failure::Unprovisioned);
        };
        if stamp.organization_id() != self.execution.organization() {
            return Err(Failure::Unavailable);
        }
        let check = self.verify.as_deref().ok_or(Failure::Unavailable)?;
        let verified = check
            .verify_stored_statement_facts(stamp.statement())
            .await
            .map_err(|reason| match reason {
                StoredStampVerificationFailure::InvalidConfiguration
                | StoredStampVerificationFailure::Verification(_) => Failure::Unavailable,
            })?;
        Ok(verified.into())
    }
}
fn require_applied_alarm_repair(outcome: BatchOutcome) -> Result<(), StoreFailure> {
    match outcome {
        BatchOutcome::Applied { .. } => Ok(()),
        BatchOutcome::GuardFailed { .. }
        | BatchOutcome::ConstraintViolated { .. }
        | BatchOutcome::StatementRejected { .. } => Err(StoreFailure::Unavailable),
    }
}
