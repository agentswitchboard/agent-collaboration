use super::{
    BatchOutcome, CentralStore, EnrollmentId, GovernanceCaller, HarnessAccountKindWire,
    HarnessAccounts, HarnessMachineTarget, ListMachineHarnessSnapshots,
    ListMachineHarnessSnapshotsRefusal, ListMachineHarnessSnapshotsReply,
    MACHINE_PAGE_BODY_BUDGET_BYTES, MachineHandoffPublicKeyWire, MachineHarnessPageLimit,
    MachineHarnessSnapshotCursor, MachineHarnessSnapshotWire, MachineId, PersonId,
    PublishMachineHarnessSnapshot, PublishMachineHarnessSnapshotRefusal,
    PublishMachineHarnessSnapshotReply, ReadOutcome, ReadWorkspaceHarnessUsage,
    ReadWorkspaceHarnessUsageRefusal, ReadWorkspaceHarnessUsageReply, RegisterMachineHandoffKey,
    RegisterMachineHandoffKeyRefusal, RegisterMachineHandoffKeyReply, SqlValue, Statement,
    StoreFailure, StoreResult, WorkspaceExtensionsRefusal, WorkspaceId, WorkspaceStores, any,
    batch, corrupt, encode_json, exact, format_utc_millis, harness_code, integer, json, number,
    optional, string, text,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use fleet_runtime_ports::SkippedStoredRows;
use sha2::{Digest, Sha512};

const REGISTER: &str = include_str!("queries/register_key.sql");
const KEY: &str = include_str!("queries/read_key.sql");
const PUBLISH: &str = include_str!("queries/publish_snapshot.sql");

const PAGE_BY_MACHINE: &str = include_str!("queries/page_snapshots_by_machine.sql");
const PAGE: &str = include_str!("queries/page_snapshots.sql");
const USAGE: &str = include_str!("queries/page_workspace_usage.sql");

fn valid_key(key: &MachineHandoffPublicKeyWire) -> bool {
    let Ok(bytes) = STANDARD.decode(key.ml_dsa_65_public_key_b64.as_str()) else {
        return false;
    };
    bytes.len() == 1952
        && Sha512::digest(bytes)
            .first_chunk::<16>()
            .is_some_and(|prefix| {
                key.kid.as_str() == format!("mldsa65-sha512-{:032x}", u128::from_be_bytes(*prefix))
            })
}
fn read_key(
    rows: &ReadOutcome,
    r: &[SqlValue],
    id: &EnrollmentId,
) -> StoreResult<Option<MachineHandoffPublicKeyWire>> {
    let key = match (
        optional(rows, r, "kid")?,
        optional(rows, r, "ml_dsa_65_public_key_b64")?,
    ) {
        (None, None) => return Ok(None),
        (Some(kid), Some(pk)) => MachineHandoffPublicKeyWire {
            enrollment_id: id.clone(),
            kid: kid.to_owned().try_into().map_err(|_| corrupt("kid"))?,
            ml_dsa_65_public_key_b64: pk
                .to_owned()
                .try_into()
                .map_err(|_| corrupt("public_key"))?,
        },
        _ => return Err(corrupt("handoff_key")),
    };
    valid_key(&key)
        .then_some(Some(key))
        .ok_or_else(|| corrupt("handoff_key"))
}
fn decode_snapshot(rows: &ReadOutcome, r: &[SqlValue]) -> StoreResult<MachineHarnessSnapshotWire> {
    let s = |name| string(rows, r, name);
    let mut value: MachineHarnessSnapshotWire = json(s("snapshot_json")?, "snapshot_json")?;
    let owner = s("owner_person_id")?;
    if owner != s("approved_by_person_id")?
        || value
            .profiles
            .iter()
            .any(|profile| profile.owner_person_id.as_str() != owner)
    {
        return Err(corrupt("owner_person_id"));
    }
    if value.machine_id.as_str() != s("machine_id")?
        || value.enrollment_id.as_str() != s("enrollment_id")?
        || value.router_run_id.as_str() != s("router_run_id")?
        || harness_code(value.harness) != s("harness")?
        || value.snapshot_revision.as_str() != integer(rows, r, "snapshot_revision")?.to_string()
        || value.observed_at_ms.0 != integer(rows, r, "observed_at_ms")?
        || value.handoff_key.is_some()
    {
        return Err(corrupt("snapshot_json"));
    }
    value.handoff_key = read_key(rows, r, &value.enrollment_id)?;
    Ok(value)
}
/// Keep one readable row of lookahead. Only the internal cursor may refer
/// to a damaged row, including one whose harness tag cannot be parsed.
pub(super) async fn readable_page<T, F>(
    limit: MachineHarnessPageLimit,
    id_column: &str,
    mut machine: SqlValue,
    mut harness: SqlValue,
    read: impl Fn(SqlValue, SqlValue, SqlValue) -> F,
    decode: impl Fn(&ReadOutcome, &[SqlValue]) -> StoreResult<T>,
) -> StoreResult<(Vec<T>, SkippedStoredRows)>
where
    F: Future<Output = StoreResult<ReadOutcome>>,
{
    let target = usize::from(u16::from(limit)) + 1;
    let mut page = Vec::new();
    let mut skipped = SkippedStoredRows::default();
    // Always refill a full page, even when only the lookahead is missing.
    let count = number(i64::from(u16::from(limit)) + 1)?;
    loop {
        let rows = read(machine, harness, count.clone()).await?;
        for row in &rows.rows {
            let id = string(&rows, row, id_column)?;
            if let Some(value) = skipped.readable(id, decode(&rows, row))? {
                page.push(value);
                if page.len() == target {
                    return Ok((page, skipped));
                }
            }
        }
        if rows.rows.len() < target {
            return Ok((page, skipped));
        }
        let last = rows.rows.last().ok_or(StoreFailure::Unavailable)?;
        machine = super::column(&rows, last, "machine_id")?.clone();
        harness = super::column(&rows, last, "harness")?.clone();
    }
}

struct SnapshotPage {
    machine: Option<MachineId>,
    harness: Option<HarnessAccountKindWire>,
    workspace: Option<WorkspaceId>,
    after: Option<MachineHarnessSnapshotCursor>,
    limit: MachineHarnessPageLimit,
}
impl<H: CentralStore, S: WorkspaceStores> HarnessAccounts<'_, H, S> {
    pub(super) async fn registered_key(
        &self,
        machine: &MachineId,
        enrollment: &EnrollmentId,
    ) -> StoreResult<Option<MachineHandoffPublicKeyWire>> {
        let rows = self
            .execution
            .statement_host()
            .read(Statement {
                sql: KEY,
                args: vec![
                    text(self.execution.organization().as_str()),
                    text(machine),
                    text(enrollment.as_str()),
                ],
            })
            .await?;
        rows.rows
            .first()
            .map_or(Ok(None), |r| read_key(&rows, r, enrollment))
    }
    pub(super) async fn register_handoff(
        &self,
        target: &HarnessMachineTarget,
        _: &PersonId,
        request: RegisterMachineHandoffKey,
    ) -> StoreResult<RegisterMachineHandoffKeyReply> {
        use RegisterMachineHandoffKeyReply::{Accepted, Refused};
        let key = request.key;
        if key.enrollment_id != target.enrollment_id || !valid_key(&key) {
            return Ok(Refused {
                reason: RegisterMachineHandoffKeyRefusal::InvalidHandoffKey {},
            });
        }
        let write = any(
            REGISTER,
            vec![
                text(self.execution.mint::<String>()?),
                text(target.organization_id.as_str()),
                text(&target.machine_id),
                text(target.enrollment_id.as_str()),
                text(key.kid.as_str()),
                text(key.ml_dsa_65_public_key_b64.as_str()),
                text(format_utc_millis(self.execution.now()?)),
            ],
        );
        crate::central_statement_values::applied(
            self.execution
                .statement_host()
                .run_batch(batch(vec![write]))
                .await?,
        )?;
        if self
            .registered_key(&target.machine_id, &target.enrollment_id)
            .await?
            .as_ref()
            == Some(&key)
        {
            self.interrupt_previous_run(target).await?;
            Ok(Accepted {})
        } else {
            Ok(Refused {
                reason: RegisterMachineHandoffKeyRefusal::HandoffKeyAlreadyRegistered {},
            })
        }
    }
    pub(super) async fn publish_snapshot(
        &self,
        target: &HarnessMachineTarget,
        owner: &PersonId,
        request: PublishMachineHarnessSnapshot,
    ) -> StoreResult<PublishMachineHarnessSnapshotReply> {
        use PublishMachineHarnessSnapshotReply::{Accepted, Refused};
        let invalid = Refused {
            reason: PublishMachineHarnessSnapshotRefusal::InvalidSnapshot {},
        };
        let mut v = request.snapshot;
        if v.machine_id != target.machine_id
            || v.enrollment_id != target.enrollment_id
            || v.router_run_id != target.router_run_id
            || v.profiles
                .iter()
                .any(|profile| &profile.owner_person_id != owner)
        {
            return Ok(invalid);
        }
        let Some(revision) = v
            .snapshot_revision
            .as_str()
            .parse::<i64>()
            .ok()
            .and_then(|r| number(r).ok())
        else {
            return Ok(invalid);
        };
        if let Some(key) = v.handoff_key.take()
            && self
                .registered_key(&v.machine_id, &v.enrollment_id)
                .await?
                .as_ref()
                != Some(&key)
        {
            return Ok(invalid);
        }
        let encoded = encode_json(&v, "snapshot_json")?;
        if !matches!(&encoded,SqlValue::Text(body) if central_link_protocol::person_link_rpc::harness_snapshot_fits(body.len()) && serde_json::from_str::<MachineHarnessSnapshotWire>(body).is_ok())
        {
            return Ok(invalid);
        }
        let write = exact(
            PUBLISH,
            vec![
                text(self.execution.mint::<String>()?),
                text(target.organization_id.as_str()),
                text(&v.machine_id),
                text(v.enrollment_id.as_str()),
                text(v.router_run_id.as_str()),
                text(harness_code(v.harness)),
                text(owner),
                revision,
                number(v.observed_at_ms.0)?,
                encoded,
                text(format_utc_millis(self.execution.now()?)),
            ],
        );
        match self
            .execution
            .statement_host()
            .run_batch(batch(vec![write]))
            .await?
        {
            BatchOutcome::Applied { .. } => Ok(Accepted {}),
            BatchOutcome::GuardFailed { .. } => Ok(Refused {
                reason: PublishMachineHarnessSnapshotRefusal::StaleSnapshot {},
            }),
            _ => Err(StoreFailure::Unavailable),
        }
    }
    async fn snapshot_page(
        &self,
        caller: &GovernanceCaller,
        page: SnapshotPage,
    ) -> StoreResult<Vec<MachineHarnessSnapshotWire>> {
        let cursor = page.after.as_ref();
        let selected = page.harness.map_or("", harness_code);
        let (sql, filters) = if let Some(workspace) = page.workspace {
            (USAGE, vec![text(workspace)])
        } else if let Some(machine) = page.machine {
            (PAGE_BY_MACHINE, vec![text(machine), text(selected)])
        } else {
            (PAGE, vec![text(selected)])
        };
        let (rows, skipped) = readable_page(
            page.limit,
            "snapshot_id",
            text(cursor.map_or("", |c| c.machine_id.as_str())),
            text(cursor.map_or("", |c| harness_code(c.harness))),
            |machine, harness, count| {
                let mut args = vec![
                    text(caller.organization().as_str()),
                    machine,
                    harness,
                    text(caller.person()),
                ];
                args.extend(filters.iter().cloned());
                args.push(count);
                self.execution
                    .statement_host()
                    .read(Statement { sql, args })
            },
            decode_snapshot,
        )
        .await?;
        if skipped.count() > 0 {
            self.execution
                .observe(fleet_contracts::CentralObservation::UnreadableStoredRows {
                    list: fleet_contracts::StoredList::MachineAccountSnapshots,
                    skipped,
                });
        }
        Ok(rows)
    }
    pub(super) async fn list_snapshots(
        &self,
        caller: &GovernanceCaller,
        request: ListMachineHarnessSnapshots,
    ) -> StoreResult<ListMachineHarnessSnapshotsReply> {
        if request.after.as_ref().is_some_and(|c| {
            request
                .machine_id
                .as_ref()
                .is_some_and(|m| m != &c.machine_id)
                || request.harness.is_some_and(|h| h != c.harness)
        }) {
            return Ok(ListMachineHarnessSnapshotsReply::Refused {
                reason: ListMachineHarnessSnapshotsRefusal::InvalidCursor {},
            });
        }
        let limit = request.limit;
        let rows = self
            .snapshot_page(
                caller,
                SnapshotPage {
                    machine: request.machine_id,
                    harness: request.harness,
                    workspace: None,
                    after: request.after,
                    limit,
                },
            )
            .await?;
        ListMachineHarnessSnapshotsReply::fill_within(
            rows,
            false,
            limit,
            MACHINE_PAGE_BODY_BUDGET_BYTES,
        )
        .map_err(|_| StoreFailure::Unavailable)
    }
    pub(super) async fn workspace_usage(
        &self,
        caller: &GovernanceCaller,
        request: ReadWorkspaceHarnessUsage,
    ) -> StoreResult<ReadWorkspaceHarnessUsageReply> {
        use ReadWorkspaceHarnessUsageRefusal as R;
        if let Err(reason) = self
            .workspace_access_for_harness(
                caller,
                &request.workspace_id,
                workspace_model::workspace_membership::WorkspacePermission::UseMachines,
            )
            .await?
        {
            return Ok(ReadWorkspaceHarnessUsageReply::Refused {
                reason: match reason {
                    WorkspaceExtensionsRefusal::WorkspaceArchived {} => R::WorkspaceArchived {},
                    WorkspaceExtensionsRefusal::WorkspaceNotFound {} => R::WorkspaceNotFound {},
                    _ => R::NotPermitted {},
                },
            });
        }
        let limit = request.limit;
        let rows = self
            .snapshot_page(
                caller,
                SnapshotPage {
                    machine: None,
                    harness: None,
                    workspace: Some(request.workspace_id),
                    after: request.after,
                    limit,
                },
            )
            .await?;
        ReadWorkspaceHarnessUsageReply::fill_within(
            rows,
            false,
            limit,
            MACHINE_PAGE_BODY_BUDGET_BYTES,
        )
        .map_err(|_| StoreFailure::Unavailable)
    }
}

#[cfg(test)]
#[path = "readable_page_test.rs"]
mod tests;
