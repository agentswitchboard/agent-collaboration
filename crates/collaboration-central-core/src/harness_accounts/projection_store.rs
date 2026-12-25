use super::{
    BatchOutcome, CentralStore, ExtensionProjectionStateWire, GovernanceCaller,
    HarnessAccountKindWire, HarnessAccounts, HarnessMachineTarget, MacCallKind,
    MachineHarnessPageLimit, MachineId, PersonId, ReadOutcome, ReportWorkspaceExtensionProjection,
    ReportWorkspaceExtensionProjectionRefusal, ReportWorkspaceExtensionProjectionReply, SqlValue,
    Statement, StoreFailure, StoreResult, SyncWorkspaceExtensions, SyncWorkspaceExtensionsRefusal,
    SyncWorkspaceExtensionsReply, SyncWorkspaceExtensionsRpc, TargetUnavailable, TurnGuard,
    WorkspaceExtensionProjectionCursor, WorkspaceExtensionProjectionRecordWire,
    WorkspaceExtensionsRefusal, WorkspaceExtensionsReply, WorkspaceId, WorkspaceStores, any, batch,
    ceremony_store, column, corrupt, exact, format_utc_millis, harness_code, integer, number,
    optional, parse_harness, string, text, workspace_extensions,
};
use ExtensionProjectionStateWire as State;
use WorkspaceExtensionsRefusal as Denied;
use WorkspaceExtensionsReply as Reply;
use ceremony_store::public_code;
use workspace_extensions::{refused, stored_time};
const PAGE: &str =
    include_str!("../../../fleet-workspace-service/src/queries/page_extension_projections.sql");
const MACHINE: &str =
    include_str!("../../../fleet-workspace-service/src/queries/machine_extension_projections.sql");
const START: &str =
    include_str!("../../../fleet-workspace-service/src/queries/start_extension_projection.sql");
const REPORT: &str =
    include_str!("../../../fleet-workspace-service/src/queries/report_extension_projection.sql");
const FAIL: &str =
    include_str!("../../../fleet-workspace-service/src/queries/fail_extension_projection.sql");

fn projection(
    id: &WorkspaceId,
    rows: &ReadOutcome,
    r: &[SqlValue],
) -> StoreResult<WorkspaceExtensionProjectionRecordWire> {
    let s = |field| string(rows, r, field);
    let state = match s("state")? {
        "syncing" => State::Syncing,
        "drifted" => State::Drifted,
        "failed" => State::Failed,
        "projected" => State::Projected,
        "unprojected" => State::Unprojected,
        _ => return Err(corrupt("projection.state")),
    };
    let revision = |name| {
        u32::try_from(integer(rows, r, name)?)
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| corrupt(name))
    };
    let target_revision = revision("target_revision")?;
    let observed_revision = match column(rows, r, "observed_revision")? {
        SqlValue::Null => None,
        _ => Some(revision("observed_revision")?),
    };
    let observed_digest = optional(rows, r, "observed_digest")?
        .map(|v| {
            v.to_owned()
                .try_into()
                .map_err(|_| corrupt("observed_digest"))
        })
        .transpose()?;
    let last_error_code = optional(rows, r, "last_error_code")?.map(str::to_owned);
    if last_error_code
        .as_deref()
        .is_some_and(|v| state != State::Failed || !public_code(v))
        || state == State::Projected
            && (observed_revision != Some(target_revision) || observed_digest.is_none())
    {
        return Err(corrupt("projection"));
    }
    Ok(WorkspaceExtensionProjectionRecordWire {
        workspace_id: id.clone(),
        machine_id: s("machine_id")?
            .parse()
            .map_err(|_| corrupt("machine_id"))?,
        harness: parse_harness(s("harness")?)?,
        state,
        target_revision,
        observed_revision,
        observed_digest,
        last_error_code,
        updated_at: stored_time(s("updated_at")?)?,
    })
}
impl<H: CentralStore, S: WorkspaceStores> HarnessAccounts<'_, H, S> {
    pub(super) async fn projection_page(
        &self,
        id: &WorkspaceId,
        machine: Option<MachineId>,
        after: Option<WorkspaceExtensionProjectionCursor>,
        limit: MachineHarnessPageLimit,
    ) -> StoreResult<Reply> {
        if machine
            .as_ref()
            .is_some_and(|m| after.as_ref().is_some_and(|a| &a.machine_id != m))
        {
            return Ok(refused(Denied::InvalidCursor {}));
        }
        let count = u16::from(limit);
        let start = machine
            .as_ref()
            .or_else(|| after.as_ref().map(|a| &a.machine_id));
        let (mut projections, skipped) = super::snapshots::readable_page(
            limit,
            "projection_id",
            text(start.map_or("", MachineId::as_str)),
            text(after.as_ref().map_or("", |a| harness_code(a.harness))),
            |machine_id, harness, count| {
                self.execution.read_workspace(
                    id,
                    Statement {
                        sql: if machine.is_some() { MACHINE } else { PAGE },
                        args: vec![text(id), machine_id, harness, count],
                    },
                )
            },
            |rows, row| projection(id, rows, row),
        )
        .await?;
        if skipped.count() > 0 {
            self.execution
                .observe(fleet_contracts::CentralObservation::UnreadableStoredRows {
                    list: fleet_contracts::StoredList::WorkspaceExtensionProjections,
                    skipped,
                });
        }
        let next = if projections.len() > usize::from(count) {
            projections.pop();
            projections
                .last()
                .map(|p| WorkspaceExtensionProjectionCursor {
                    machine_id: p.machine_id.clone(),
                    harness: p.harness,
                })
        } else {
            None
        };
        Ok(Reply::Projections { projections, next })
    }
    pub(super) async fn start_projection(
        &self,
        caller: &GovernanceCaller,
        id: &WorkspaceId,
        machine: MachineId,
        harness: Option<HarnessAccountKindWire>,
        operation_id: workspace_ids::RequestId,
        turn: TurnGuard<'_>,
    ) -> StoreResult<Reply> {
        let Some(enrollment) = self.enrollment(&machine).await? else {
            return Ok(refused(Denied::MachineNotAllowed {}));
        };
        if &enrollment.owner != caller.person() {
            return Ok(refused(Denied::NotMachineOwner {}));
        }
        if !self.machine_allowed(id, &machine).await? {
            return Ok(refused(Denied::MachineNotAllowed {}));
        }
        let Some(bundle) = self.bundle(id).await? else {
            return Ok(refused(Denied::BundleNotFound {}));
        };
        let target = match self.harness_target(
            &machine,
            &enrollment.id,
            Some(MacCallKind::SyncWorkspaceExtensions),
        ) {
            Err(TargetUnavailable::Offline) => return Ok(refused(Denied::MachineOffline {})),
            Err(TargetUnavailable::Unsupported) => {
                return Ok(refused(Denied::MachineCapabilityUnsupported {}));
            }
            Ok(t) => t,
        };
        use HarnessAccountKindWire::{Antigravity, Claude, Codex, Cursor, Grok};
        let kinds = match harness {
            Some(h) => vec![h],
            None => vec![Codex, Claude, Antigravity, Grok, Cursor],
        };
        let now = text(format_utc_millis(self.execution.now()?));
        let writes = kinds
            .iter()
            .map(|h| {
                Ok(exact(
                    START,
                    vec![
                        text(self.execution.mint::<String>()?),
                        text(id),
                        text(&machine),
                        text(harness_code(*h)),
                        number(bundle.bundle_revision)?,
                        now.clone(),
                    ],
                ))
            })
            .collect::<StoreResult<Vec<_>>>()?;
        match self.execution.batch_workspace(id, batch(writes)).await? {
            BatchOutcome::Applied { .. } => {}
            BatchOutcome::GuardFailed { .. } => return Ok(refused(Denied::RevisionConflict {})),
            _ => return Err(StoreFailure::Unavailable),
        }
        drop(turn);
        let results = futures_util::future::join_all(kinds.into_iter().map(|kind| {
            let call = self.call_harness::<SyncWorkspaceExtensionsRpc>(
                target.clone(),
                SyncWorkspaceExtensions {
                    operation_id: operation_id.clone(),
                    harness: kind,
                    bundle: bundle.clone(),
                },
            );
            async move { (kind, call.await) }
        }))
        .await;
        let mut failures = Vec::new();
        let mut reason = None;
        for (kind, result) in results {
            use SyncWorkspaceExtensionsRefusal as Mac;
            reason = Some(match result {
                Ok(SyncWorkspaceExtensionsReply::Accepted {}) => continue,
                Ok(SyncWorkspaceExtensionsReply::Refused { reason }) => match reason {
                    Mac::RevisionConflict {} => Denied::RevisionConflict {},
                    Mac::MachineCapabilityUnsupported {} => Denied::MachineCapabilityUnsupported {},
                    Mac::InvalidSkillBundle {} => Denied::InvalidSkillBundle {},
                    Mac::NotPermitted {} => Denied::NotPermitted {},
                    Mac::AuthorityLapsed {} => Denied::AuthorityLapsed {},
                },
                Err(_) => Denied::MachineOffline {},
            });
            failures.push(any(
                FAIL,
                vec![
                    text(id),
                    text(&machine),
                    text(harness_code(kind)),
                    number(bundle.bundle_revision)?,
                    text(format_utc_millis(self.execution.now()?)),
                ],
            ));
        }
        if let Some(reason) = reason {
            let _turn = self.execution.take_central_turn().await;
            crate::central_statement_values::applied(
                self.execution.batch_workspace(id, batch(failures)).await?,
            )?;
            return Ok(refused(reason));
        }
        Ok(Reply::SyncRequested {})
    }
    pub(super) async fn report_projection(
        &self,
        target: &HarnessMachineTarget,
        _: &PersonId,
        report: ReportWorkspaceExtensionProjection,
    ) -> StoreResult<ReportWorkspaceExtensionProjectionReply> {
        use ReportWorkspaceExtensionProjectionRefusal as R;
        use ReportWorkspaceExtensionProjectionReply::{Accepted, Refused};
        let p = report.projection;
        let id = &p.workspace_id;
        if p.machine_id != target.machine_id || !self.machine_allowed(id, &p.machine_id).await? {
            return Ok(Refused {
                reason: R::MachineNotAllowed {},
            });
        }
        if self.workspace_standing(id).await?.is_err() {
            return Ok(Refused {
                reason: R::WorkspaceNotFound {},
            });
        }
        let Some(bundle) = self.bundle(id).await? else {
            return Ok(Refused {
                reason: R::RevisionConflict {},
            });
        };
        if bundle.bundle_revision != p.target_revision
            || p.observed_revision
                .is_some_and(|n| n == 0 || n > p.target_revision)
            || p.last_error_code
                .as_deref()
                .is_some_and(|v| p.state != State::Failed || !public_code(v))
        {
            return Ok(Refused {
                reason: R::RevisionConflict {},
            });
        }
        let state = match p.state {
            State::Projected
                if p.observed_revision == Some(p.target_revision)
                    && p.observed_digest.as_ref() == Some(&bundle.digest) =>
            {
                "projected"
            }
            State::Drifted => "drifted",
            State::Failed => "failed",
            _ => {
                return Ok(Refused {
                    reason: R::RevisionConflict {},
                });
            }
        };
        let write = exact(
            REPORT,
            vec![
                text(id),
                text(&p.machine_id),
                text(harness_code(p.harness)),
                number(p.target_revision)?,
                p.observed_revision
                    .map(number)
                    .transpose()?
                    .unwrap_or(SqlValue::Null),
                p.observed_digest
                    .map_or(SqlValue::Null, |d| text(d.as_str())),
                text(state),
                p.last_error_code.map_or(SqlValue::Null, text),
                text(format_utc_millis(self.execution.now()?)),
            ],
        );
        match self
            .execution
            .batch_workspace(id, batch(vec![write]))
            .await?
        {
            BatchOutcome::Applied { .. } => Ok(Accepted {}),
            BatchOutcome::GuardFailed { .. } => Ok(Refused {
                reason: R::RevisionConflict {},
            }),
            _ => Err(StoreFailure::Unavailable),
        }
    }
}
