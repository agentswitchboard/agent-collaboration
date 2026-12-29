//! Central owns enrollment-scoped public keys, snapshots and ceremony state.
//! The workspace owns bundle and projection rows. Mac calls carry secrets only in transit.
mod ceremony_store;
mod onboarding;
mod projection_store;
mod skill_digest;
mod snapshots;
#[cfg(feature = "test-support")]
mod test_support;
mod workspace_extensions;

use crate::{
    GovernanceCaller, ValidatedMachineConnection, WorkspaceRuntime,
    harness_transport::{HarnessMacTransport, TargetUnavailable},
    workspace_governance_store::caller::second_factor_window,
};
use central_link_protocol::{
    CentralCall, CentralCallReply, CorrelationId, LinkCallRefusal, MacCallKind, MacLinkRpc,
    TypedCallResult,
    harness_accounts_mac_rpc::{
        ApplyMachineProfilePolicy, ApplyMachineProfilePolicyRefusal,
        ApplyMachineProfilePolicyReply, ApplyMachineProfilePolicyRpc, BeginMachineOnboarding,
        BeginMachineOnboardingReply, BeginMachineOnboardingRpc, CancelMachineOnboarding,
        CancelMachineOnboardingRpc, HarnessMachineTarget, OnboardingSettlementWire,
        PublishMachineHarnessSnapshot, PublishMachineHarnessSnapshotRefusal,
        PublishMachineHarnessSnapshotReply, RegisterMachineHandoffKey,
        RegisterMachineHandoffKeyRefusal, RegisterMachineHandoffKeyReply,
        ReportMachineOnboardingChallenge, ReportMachineOnboardingChallengeRefusal,
        ReportMachineOnboardingChallengeReply, ReportWorkspaceExtensionProjection,
        ReportWorkspaceExtensionProjectionRefusal, ReportWorkspaceExtensionProjectionReply,
        SettleMachineOnboardingCeremony, SettleMachineOnboardingCeremonyRefusal,
        SettleMachineOnboardingCeremonyReply, SubmitMachineOnboardingEnvelope,
        SubmitMachineOnboardingEnvelopeReply, SubmitMachineOnboardingEnvelopeRpc,
        SyncWorkspaceExtensions, SyncWorkspaceExtensionsRefusal, SyncWorkspaceExtensionsReply,
        SyncWorkspaceExtensionsRpc,
    },
    person_link_rpc::{
        CeremonyIdWire, ExtensionProjectionStateWire, HandoffAlgorithmWire, HarnessAccountKindWire,
        ListMachineHarnessSnapshots, ListMachineHarnessSnapshotsRefusal,
        ListMachineHarnessSnapshotsReply, MACHINE_PAGE_BODY_BUDGET_BYTES,
        MachineHandoffPublicKeyWire, MachineHarnessPageLimit, MachineHarnessSnapshotCursor,
        MachineHarnessSnapshotWire, MachineKeyIdWire, MachineOnboardingOp,
        MachineOnboardingRefusal, MachineOnboardingReply, OnboardingCeremonyStateWire,
        OnboardingChallengeWire, OnboardingMethodWire, ReadWorkspaceHarnessUsage,
        ReadWorkspaceHarnessUsageRefusal, ReadWorkspaceHarnessUsageReply, SetMachineProfilePolicy,
        SetMachineProfilePolicyRefusal, SetMachineProfilePolicyReply, SkillDigestWire,
        WorkspaceExtensionBundleWire, WorkspaceExtensionProjectionCursor,
        WorkspaceExtensionProjectionRecordWire, WorkspaceExtensionsOp, WorkspaceExtensionsRefusal,
        WorkspaceExtensionsReply, WorkspaceSkillEntryWire,
    },
};
use central_person_link::PersonFrame;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, ReadOutcome, SafeInteger, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use fleet_identity_protocol::{EnrollmentId, UnixMillis};
use fleet_rpc::{CallFailure, Envelope};
use fleet_runtime::TurnGuard;
use fleet_runtime_ports::{
    CentralStore, WorkspaceStores,
    guarded_statements::{any, exact, text},
    stored_values::{column, encode_json, format_utc_millis, json, string},
    workspace_decode_error::corrupt,
};
use std::sync::Arc;
use workspace_ids::{MachineId, PersonId, WorkspaceId};

type StoreResult<T> = Result<T, StoreFailure>;
fn number(value: impl Into<i64>) -> StoreResult<SqlValue> {
    SafeInteger::new(value.into())
        .map(SqlValue::Integer)
        .map_err(|_| corrupt("harness.integer"))
}
fn integer(rows: &ReadOutcome, row: &[SqlValue], name: &str) -> StoreResult<i64> {
    match column(rows, row, name)? {
        SqlValue::Integer(v) => Ok(v.get()),
        _ => Err(corrupt(name)),
    }
}
fn optional<'a>(
    rows: &ReadOutcome,
    row: &'a [SqlValue],
    name: &str,
) -> StoreResult<Option<&'a str>> {
    match column(rows, row, name)? {
        SqlValue::Null => Ok(None),
        SqlValue::Text(v) => Ok(Some(v)),
        _ => Err(corrupt(name)),
    }
}
fn harness_code(kind: HarnessAccountKindWire) -> &'static str {
    use HarnessAccountKindWire::{Antigravity, Claude, Codex, Cursor, Grok};
    match kind {
        Codex => "codex",
        Claude => "claude",
        Grok => "grok",
        Cursor => "cursor",
        Antigravity => "antigravity",
    }
}
fn parse_harness(code: &str) -> StoreResult<HarnessAccountKindWire> {
    serde_json::from_value(serde_json::Value::String(code.into())).map_err(|_| corrupt("harness"))
}
fn batch(statements: Vec<GuardedStatement>) -> StatementBatch {
    StatementBatch {
        statements,
        alarm: AlarmUpdate::Unchanged,
    }
}

struct Enrollment {
    id: EnrollmentId,
    owner: PersonId,
}
const ENROLLMENT: &str = include_str!("queries/active_enrollment.sql");

impl<H: CentralStore, S: WorkspaceStores> WorkspaceRuntime<H, S> {
    pub fn with_harness_transport(mut self, transport: Arc<dyn HarnessMacTransport>) -> Self {
        self.harness_mac = Some(transport);
        self
    }
}

/// One admitted call. Keep the ceremony, page and projection models local
/// to this service, with the same organization turn and physical Mac link.
pub(crate) struct HarnessAccounts<'a, H: CentralStore, S: WorkspaceStores> {
    execution: &'a fleet_runtime::FleetRuntime<H, S>,
    harness_mac: Option<&'a dyn HarnessMacTransport>,
}

impl<'a, H: CentralStore, S: WorkspaceStores> HarnessAccounts<'a, H, S> {
    pub(crate) fn new(runtime: &'a WorkspaceRuntime<H, S>) -> Self {
        Self {
            execution: &runtime.execution,
            harness_mac: runtime.harness_mac.as_deref(),
        }
    }
    async fn enrollment(&self, machine: &MachineId) -> StoreResult<Option<Enrollment>> {
        let rows = self
            .execution
            .statement_host()
            .read(Statement {
                sql: ENROLLMENT,
                args: vec![text(machine)],
            })
            .await?;
        match rows.rows.as_slice() {
            [] => Ok(None),
            [r] => Ok(Some(Enrollment {
                id: string(&rows, r, "approval_id")?
                    .to_owned()
                    .try_into()
                    .map_err(|_| corrupt("approval_id"))?,
                owner: string(&rows, r, "approved_by_person_id")?
                    .parse()
                    .map_err(|_| corrupt("approved_by_person_id"))?,
            })),
            _ => Err(corrupt("active enrollment")),
        }
    }
    fn harness_target(
        &self,
        machine: &MachineId,
        enrollment: &EnrollmentId,
        kind: Option<MacCallKind>,
    ) -> Result<HarnessMachineTarget, TargetUnavailable> {
        let target = self
            .harness_mac
            .ok_or(TargetUnavailable::Offline)?
            .current(self.execution.organization(), machine, kind)?;
        if &target.enrollment_id != enrollment
            || &target.machine_id != machine
            || &target.organization_id != self.execution.organization()
        {
            return Err(TargetUnavailable::Offline);
        }
        Ok(target)
    }
    async fn call_harness<R: MacLinkRpc<Target = HarnessMachineTarget>>(
        &self,
        target: HarnessMachineTarget,
        body: R::Request,
    ) -> Result<R::Reply, CallFailure> {
        let call = R::request(Envelope {
            target: target.clone(),
            body,
        });
        let answer = self
            .harness_mac
            .ok_or(CallFailure::NeverReached)?
            .send(call)
            .await?;
        match crate::finish_mac_call::<R>(&target, answer)? {
            TypedCallResult::Answered { reply } => Ok(reply.body),
            TypedCallResult::Refused { .. } => Err(CallFailure::NeverReached),
        }
    }

    pub(crate) async fn handle_harness_machine(
        &self,
        machine: &ValidatedMachineConnection,
        call: CentralCall,
    ) -> StoreResult<TypedCallResult<CentralCallReply>> {
        self.harness_machine_held(machine.machine_id(), machine.enrollment_id(), call)
            .await
    }
    async fn harness_machine_held(
        &self,
        machine: &MachineId,
        active: &EnrollmentId,
        call: CentralCall,
    ) -> StoreResult<TypedCallResult<CentralCallReply>> {
        let Some(enrollment) = self.enrollment(machine).await? else {
            return Ok(TypedCallResult::Refused {
                reason: LinkCallRefusal::NotPermitted,
            });
        };
        let Ok(current) = self.harness_target(machine, active, None) else {
            return Ok(TypedCallResult::Refused {
                reason: LinkCallRefusal::WrongTarget,
            });
        };
        if current.enrollment_id != enrollment.id {
            return Ok(TypedCallResult::Refused {
                reason: LinkCallRefusal::NotPermitted,
            });
        }
        macro_rules! apply {
            ($request:ident,$reply:ident,$handler:ident) => {{
                if $request.target != current {
                    return Ok(TypedCallResult::Refused {
                        reason: LinkCallRefusal::WrongTarget,
                    });
                }
                let body = self
                    .$handler(&current, &enrollment.owner, $request.body)
                    .await?;
                CentralCallReply::$reply(Envelope {
                    target: current,
                    body,
                })
            }};
        }
        let reply = match call {
            CentralCall::RegisterMachineHandoffKey(r) => {
                apply!(r, RegisterMachineHandoffKey, register_handoff)
            }
            CentralCall::PublishMachineHarnessSnapshot(r) => {
                apply!(r, PublishMachineHarnessSnapshot, publish_snapshot)
            }
            CentralCall::ReportMachineOnboardingChallenge(r) => {
                apply!(r, ReportMachineOnboardingChallenge, report_challenge)
            }
            CentralCall::SettleMachineOnboardingCeremony(r) => {
                apply!(r, SettleMachineOnboardingCeremony, settle_ceremony)
            }
            CentralCall::ReportWorkspaceExtensionProjection(r) => {
                apply!(r, ReportWorkspaceExtensionProjection, report_projection)
            }
            _ => {
                return Ok(TypedCallResult::Refused {
                    reason: LinkCallRefusal::WrongTarget,
                });
            }
        };
        Ok(TypedCallResult::Answered { reply })
    }

    pub(crate) async fn handle_harness_person(
        &self,
        caller: &GovernanceCaller,
        frame: PersonFrame,
        turn: TurnGuard<'_>,
    ) -> StoreResult<(CorrelationId, TypedCallResult<CentralCallReply>)> {
        macro_rules! answer {
            ($correlation:ident,$request:ident,$reply:ident,$result:expr) => {{
                let result = match $result {
                    Ok(body) => TypedCallResult::Answered {
                        reply: CentralCallReply::$reply(Envelope {
                            target: $request.target,
                            body,
                        }),
                    },
                    Err(StoreFailure::AnswerLost) => return Err(StoreFailure::AnswerLost),
                    Err(_) => TypedCallResult::Refused {
                        reason: LinkCallRefusal::CentralFault,
                    },
                };
                Ok(($correlation, result))
            }};
        }
        match frame {
            PersonFrame::ListMachineHarnessSnapshots {
                correlation,
                request,
            } => answer!(
                correlation,
                request,
                ListMachineHarnessSnapshots,
                self.list_snapshots(caller, request.body).await
            ),
            PersonFrame::ReadWorkspaceHarnessUsage {
                correlation,
                request,
            } => answer!(
                correlation,
                request,
                ReadWorkspaceHarnessUsage,
                self.workspace_usage(caller, request.body).await
            ),
            PersonFrame::SetMachineProfilePolicy {
                correlation,
                request,
            } => answer!(
                correlation,
                request,
                SetMachineProfilePolicy,
                self.change_policy(caller, request.body, turn).await
            ),
            PersonFrame::MachineOnboarding {
                correlation,
                request,
            } => answer!(
                correlation,
                request,
                MachineOnboarding,
                self.onboarding(caller, request.body, turn).await
            ),
            PersonFrame::WorkspaceExtensions {
                correlation,
                request,
            } => answer!(
                correlation,
                request,
                WorkspaceExtensions,
                self.extensions(caller, request.body, turn).await
            ),
            _ => Err(StoreFailure::Unavailable),
        }
    }

    async fn change_policy(
        &self,
        caller: &GovernanceCaller,
        policy: SetMachineProfilePolicy,
        turn: TurnGuard<'_>,
    ) -> StoreResult<SetMachineProfilePolicyReply> {
        use SetMachineProfilePolicyRefusal as Denied;
        let refused = |reason| SetMachineProfilePolicyReply::Refused { reason };
        if !caller.has_fresh_passkey() {
            return Ok(refused(Denied::SecondFactorRequired {
                within_seconds: second_factor_window()?,
            }));
        }
        let Some(active) = self.enrollment(&policy.machine_id).await? else {
            return Ok(refused(Denied::MachineNotFound {}));
        };
        if &active.owner != caller.person() {
            return Ok(refused(Denied::NotMachineOwner {}));
        }
        if let Some(floor) = policy.weekly_quota_floor_bps.flatten() {
            if floor > 1500 {
                return Ok(refused(Denied::InvalidWeeklyQuotaFloor {}));
            }
            if floor > 0 && policy.harness == HarnessAccountKindWire::Cursor {
                return Ok(refused(Denied::CursorFloorUnsupported {}));
            }
        }
        let target = match self.harness_target(
            &policy.machine_id,
            &active.id,
            Some(MacCallKind::ApplyMachineProfilePolicy),
        ) {
            Err(TargetUnavailable::Offline) => return Ok(refused(Denied::MachineOffline {})),
            Err(TargetUnavailable::Unsupported) => {
                return Ok(refused(Denied::MachineCapabilityUnsupported {}));
            }
            Ok(target) => target,
        };
        let profile_id = policy.profile_id.clone();
        drop(turn);
        use ApplyMachineProfilePolicyRefusal as Mac;
        Ok(
            match self
                .call_harness::<ApplyMachineProfilePolicyRpc>(
                    target,
                    ApplyMachineProfilePolicy { policy },
                )
                .await
            {
                Ok(ApplyMachineProfilePolicyReply::Accepted {}) => {
                    SetMachineProfilePolicyReply::Applied { profile_id }
                }
                Ok(ApplyMachineProfilePolicyReply::Refused { reason }) => refused(match reason {
                    Mac::ProfileNotFound {} => Denied::ProfileNotFound {},
                    Mac::InvalidWeeklyQuotaFloor {} => Denied::InvalidWeeklyQuotaFloor {},
                    Mac::CursorFloorUnsupported {} => Denied::CursorFloorUnsupported {},
                    Mac::NotPermitted {} => Denied::NotPermitted {},
                    Mac::AuthorityLapsed {} => Denied::AuthorityLapsed {},
                }),
                Err(CallFailure::NeverReached) => refused(Denied::MachineOffline {}),
                Err(CallFailure::VocabularyTooOld) => {
                    refused(Denied::MachineCapabilityUnsupported {})
                }
                Err(CallFailure::AnswerLost) => return Err(StoreFailure::AnswerLost),
            },
        )
    }
}
