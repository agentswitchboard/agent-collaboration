use crate::{
    Failure,
    service::Service,
    wire_mapping::{ALL, harness, text, time, wire},
};
use central_link_protocol::{harness_accounts_mac_rpc::*, person_link_rpc::*};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use switchboard_account_contracts::{
    AccountHarnessKind as Kind, AccountProfileStorePort, ProfileAdminStatus, ProjectionId,
    ProjectionReport, ProjectionState, WorkspaceSkillBundle, WorkspaceSkillFile,
    WorkspaceSkillSpec,
};
use switchboard_account_store::ProfileProjection;
use switchboard_credential_custody::skill_projection::{
    SkillProjectionError, project_workspaces, sync_workspace_bundle, verify_workspace_skill_bundle,
};
use switchboard_message_system::harness_accounts::HarnessAccountCallFault as Fault;
use tokio_util::sync::CancellationToken;
use workspace_ids::WorkspaceId;

#[derive(Clone)]
struct Revision {
    number: u32,
    digest: String,
}
type Batch = BTreeMap<WorkspaceId, Revision>;
#[derive(Default)]
pub(crate) struct SyncQueue {
    pending: Mutex<BTreeMap<Kind, Batch>>,
    reports: Mutex<BTreeMap<(Kind, WorkspaceId), (u32, CancellationToken)>>,
}

impl Service {
    pub async fn sync_bundle(
        self: Arc<Self>,
        request: SyncWorkspaceExtensions,
    ) -> Result<SyncWorkspaceExtensionsReply, Fault> {
        use SyncWorkspaceExtensionsRefusal as Denied;
        use SyncWorkspaceExtensionsReply::{Accepted, Refused};
        let b = request.bundle;
        let kind = harness(request.harness);
        let workspace = b.workspace_id;
        let bundle = WorkspaceSkillBundle {
            revision: u64::from(b.bundle_revision),
            expected_digest: b.digest.into(),
            skills: b
                .skills
                .into_iter()
                .map(|entry| WorkspaceSkillSpec {
                    name: entry.name,
                    relative_files: entry
                        .relative_files
                        .into_iter()
                        .map(|file| WorkspaceSkillFile {
                            path: file.path,
                            content: file.content,
                        })
                        .collect(),
                })
                .collect(),
        };
        if bundle.revision == 0 || verify_workspace_skill_bundle(&bundle).is_err() {
            return Ok(Refused {
                reason: Denied::InvalidSkillBundle {},
            });
        }
        let rev = Revision {
            number: b.bundle_revision,
            digest: bundle.expected_digest.clone(),
        };
        let root = self.root.clone();
        let id = workspace.clone();
        match tokio::task::spawn_blocking(move || sync_workspace_bundle(&root, &id, &bundle))
            .await
            .map_err(|_| Fault)?
        {
            Err(SkillProjectionError::RevisionConflict) => {
                return Ok(Refused {
                    reason: Denied::RevisionConflict {},
                });
            }
            Err(_) => return Err(Fault),
            Ok(_) => {}
        }
        self.discovery
            .reset(&workspace, u64::from(rev.number), kind);
        self.queue(kind, BTreeMap::from([(workspace, rev)]));
        Ok(Accepted {})
    }

    async fn local_revisions(&self) -> Batch {
        let root = self.root.clone();
        let read = tokio::task::spawn_blocking(move || {
            // Verify the machine copy under the existing reader contract. A
            // damaged workspace cannot suppress replay of its healthy siblings.
            project_workspaces(&root, |entry| {
                Ok(ProjectionReport {
                    state: ProjectionState::Projected,
                    revision: entry.bundle.revision,
                    observed_digest: Some(entry.bundle.expected_digest),
                })
            })
        })
        .await;
        let Ok(Ok(copies)) = read else {
            tracing::error!("cannot read local workspace revisions");
            return Batch::new();
        };
        copies
            .into_iter()
            .filter_map(|(id, entry)| {
                let Ok(report) = entry else {
                    tracing::error!("workspace copy failed verification");
                    return None;
                };
                Some((
                    id,
                    Revision {
                        number: report.revision.try_into().ok()?,
                        digest: report.observed_digest?,
                    },
                ))
            })
            .collect()
    }
    pub async fn bootstrap_sync(self: &Arc<Self>) {
        let revisions = self.local_revisions().await;
        for (id, revision) in &revisions {
            self.discovery
                .reset(id, u64::from(revision.number), Kind::Claude);
        }
        for kind in ALL {
            if matches!(kind, Kind::GrokBuild | Kind::Cursor) {
                for (id, revision) in &revisions {
                    self.report_sync(kind, id, revision, Some(Failure::UnsupportedHarness));
                }
                continue;
            }
            let store = self.accounts.store();
            let (Ok(profiles), Ok(rows)) = (
                store.list_profiles(kind).await,
                store.list_projections(kind).await,
            ) else {
                self.queue(kind, revisions.clone());
                continue;
            };
            let mut stale = Batch::new();
            for (id, rev) in &revisions {
                let current = profiles
                    .iter()
                    .filter(|p| {
                        p.owner_person_id == self.owner
                            && p.admin_status != ProfileAdminStatus::Retired
                    })
                    .all(|p| {
                        rows.iter().any(|row| {
                            row.profile_id == p.profile_id
                                && &row.workspace_id == id
                                && row.report.state == ProjectionState::Projected
                                && row.report.revision == u64::from(rev.number)
                                && row.report.observed_digest.as_ref() == Some(&rev.digest)
                        })
                    });
                if current {
                    // The row survived startup. Central may never have received its report.
                    self.report_sync(kind, id, rev, None);
                } else {
                    stale.insert(id.clone(), rev.clone());
                }
            }
            self.queue(kind, stale);
        }
    }

    pub async fn after_save(self: &Arc<Self>, kind: Kind) {
        let revisions = self.local_revisions().await;
        if revisions.is_empty() {
            self.wake.notify_one();
        } else {
            self.queue(kind, revisions);
        }
    }
    fn queue(self: &Arc<Self>, kind: Kind, revisions: Batch) {
        if revisions.is_empty() {
            return;
        }
        let Ok(mut pending) = self.sync_queue.pending.lock() else {
            return;
        };
        if let Some(batch) = pending.get_mut(&kind) {
            for (id, rev) in revisions {
                if !batch.get(&id).is_some_and(|old| old.number > rev.number) {
                    batch.insert(id, rev);
                }
            }
            return;
        }
        pending.insert(kind, Batch::new());
        let service = self.clone();
        self.tasks.spawn(async move {
            let mut batch = revisions;
            loop {
                if service.shutdown.is_cancelled() {
                    break;
                }
                service.project(kind, &batch).await;
                let Ok(mut pending) = service.sync_queue.pending.lock() else {
                    break;
                };
                let Some(next) = pending.get_mut(&kind) else {
                    break;
                };
                if next.is_empty() {
                    pending.remove(&kind);
                    break;
                }
                batch = std::mem::take(next);
            }
        });
    }

    async fn project(self: &Arc<Self>, kind: Kind, batch: &Batch) {
        let store = self.accounts.store();
        let mut faults: BTreeMap<WorkspaceId, Failure> = BTreeMap::new();
        if matches!(kind, Kind::GrokBuild | Kind::Cursor) {
            for id in batch.keys() {
                faults.insert(id.clone(), Failure::UnsupportedHarness);
            }
        } else if let Ok(profiles) = store.list_profiles(kind).await {
            for profile in profiles.into_iter().filter(|p| {
                p.admin_status != ProfileAdminStatus::Retired && p.owner_person_id == self.owner
            }) {
                if self.shutdown.is_cancelled() {
                    return;
                }
                let profile_id = profile.profile_id;
                let result = self.accounts.sync(profile).await;
                for (id, rev) in batch {
                    let success = result
                        .as_ref()
                        .ok()
                        .and_then(|rows| rows.get(id))
                        .and_then(|r| r.as_ref().ok())
                        .filter(|r| {
                            r.state == ProjectionState::Projected
                                && r.revision == u64::from(rev.number)
                                && r.observed_digest.as_ref() == Some(&rev.digest)
                        });
                    let failure = if success.is_some() {
                        None
                    } else if matches!(&result, Err(Failure::Busy)) {
                        Some(Failure::Busy)
                    } else {
                        Some(Failure::Sync)
                    };
                    if let Some(error) = failure {
                        faults
                            .entry(id.clone())
                            .and_modify(|old| {
                                if error != Failure::Busy {
                                    *old = error
                                }
                            })
                            .or_insert(error);
                    }
                    let Ok(random) = self.random() else {
                        faults.insert(id.clone(), Failure::Sync);
                        continue;
                    };
                    let at = self.now();
                    let row = ProfileProjection {
                        id: ProjectionId::new_v7(at.unsigned_abs(), random),
                        profile_id,
                        workspace_id: id.clone(),
                        report: success.cloned().unwrap_or(ProjectionReport {
                            state: ProjectionState::Failed,
                            revision: u64::from(rev.number),
                            observed_digest: None,
                        }),
                        error_code: failure.map(|f| f.code().to_owned()),
                        updated_at_ms: at,
                    };
                    if store.upsert_projection(&row).await.is_err() {
                        faults.insert(id.clone(), Failure::Sync);
                    }
                }
            }
        } else {
            for id in batch.keys() {
                faults.insert(id.clone(), Failure::Sync);
            }
        }
        for (id, rev) in batch {
            self.report_sync(kind, id, rev, faults.get(id).copied());
        }
        self.wake.notify_one();
    }
    fn report_sync(
        self: &Arc<Self>,
        kind: Kind,
        id: &WorkspaceId,
        rev: &Revision,
        error: Option<Failure>,
    ) {
        use ReportWorkspaceExtensionProjectionRefusal as Denied;
        use ReportWorkspaceExtensionProjectionReply::Refused;
        let Ok(updated_at) = time(self.now()) else {
            return;
        };
        let Ok(digest) = text(rev.digest.clone()) else {
            return;
        };
        let ok = error.is_none();
        let projection = WorkspaceExtensionProjectionRecordWire {
            workspace_id: id.clone(),
            machine_id: self.machine.clone(),
            harness: wire(kind),
            target_revision: rev.number,
            observed_revision: ok.then_some(rev.number),
            observed_digest: ok.then_some(digest),
            state: if ok {
                ExtensionProjectionStateWire::Projected
            } else {
                ExtensionProjectionStateWire::Failed
            },
            last_error_code: error.map(|e| e.code().to_owned()),
            updated_at,
        };
        let stop = self.shutdown.child_token();
        let Ok(mut reports) = self.sync_queue.reports.lock() else {
            return;
        };
        let key = (kind, id.clone());
        if reports.get(&key).is_some_and(|(n, _)| *n > rev.number) {
            return;
        }
        if let Some((_, old)) = reports.insert(key, (rev.number, stop.clone())) {
            old.cancel();
        }
        let service = self.clone();
        self.tasks.spawn(async move{
            tokio::select!{
                ()=stop.cancelled()=>{},
                reply=service.report::<ReportWorkspaceExtensionProjectionRpc>(ReportWorkspaceExtensionProjection{projection},|r|matches!(r,Refused{reason:Denied::AuthorityLapsed{}}))=>{
                    if let Some((Refused{reason},_))=reply && !matches!(reason,Denied::RevisionConflict{}){tracing::error!("workspace projection refused");}
                }
            }
        });
    }
}
