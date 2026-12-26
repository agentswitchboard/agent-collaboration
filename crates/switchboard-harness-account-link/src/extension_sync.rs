use crate::{
    Failure,
    service::Service,
    wire_mapping::{ALL, harness, text, time, wire},
};
use central_link_protocol::{
    harness_accounts_mac_rpc::{
        ReportWorkspaceExtensionProjection, ReportWorkspaceExtensionProjectionRefusal,
        ReportWorkspaceExtensionProjectionReply, ReportWorkspaceExtensionProjectionRpc,
        SyncWorkspaceExtensions, SyncWorkspaceExtensionsRefusal, SyncWorkspaceExtensionsReply,
    },
    person_link_rpc::{ExtensionProjectionStateWire, WorkspaceExtensionProjectionRecordWire},
};
use std::{collections::BTreeMap, sync::Arc};
use switchboard_account_contracts::{
    AccountHarnessKind as Kind, AccountProfileStorePort, ProfileAdminStatus, ProjectionId,
    ProjectionReport, ProjectionState, WorkspaceSkillBundle, WorkspaceSkillFile,
    WorkspaceSkillSpec,
};
use switchboard_account_store::ProfileProjection;
use switchboard_message_system::harness_accounts::HarnessAccountCallFault as Fault;
use switchboard_workspace_extensions::skill_projection::{
    SkillProjectionError, sync_workspace_bundle, verified_workspaces, verify_workspace_skill_bundle,
};
use workspace_ids::WorkspaceId;

use crate::{
    discovery::records_damage,
    projection_state::{Batch, Revision, SyncWork},
};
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
        self.queue(kind, SyncWork::Project(BTreeMap::from([(workspace, rev)])));
        Ok(Accepted {})
    }

    async fn local_revisions(&self) -> (Batch, Vec<WorkspaceId>) {
        let root = self.root.clone();
        let mut revisions = Batch::new();
        let mut damaged = Vec::new();
        let Ok(Ok(copies)) = tokio::task::spawn_blocking(move || verified_workspaces(&root)).await
        else {
            tracing::error!("cannot read local workspace revisions");
            return (revisions, damaged);
        };
        for (id, entry) in copies {
            if let Ok(copy) = entry
                && let Ok(number) = u32::try_from(copy.bundle.revision)
            {
                revisions.insert(
                    id,
                    Revision {
                        number,
                        digest: copy.bundle.expected_digest,
                    },
                );
            } else {
                tracing::error!(
                    workspace = id.as_str(),
                    "workspace copy failed verification"
                );
                damaged.push(id);
            }
        }
        (revisions, damaged)
    }

    // A damaged manifest cannot identify its own revision. Only a stored
    // projection can name a target in a failure report in that case.
    async fn record_damaged_copies(
        self: &Arc<Self>,
        kind: Kind,
        damaged: &[WorkspaceId],
        profiles: &[switchboard_account_contracts::AccountProfile],
        rows: &[ProfileProjection],
    ) {
        for id in damaged {
            let mut latest = None;
            for row in rows.iter().filter(|row| &row.workspace_id == id) {
                if !profiles.iter().any(|p| {
                    p.profile_id == row.profile_id
                        && p.owner_person_id == self.owner
                        && p.admin_status != ProfileAdminStatus::Retired
                }) {
                    continue;
                }
                let Ok(number) = u32::try_from(row.report.revision) else {
                    continue;
                };
                latest = latest.max(Some(number));
                let mut failed = row.clone();
                failed.report.state = ProjectionState::Failed;
                failed.report.observed_digest = None;
                failed.error_code = Some(Failure::Sync.code().to_owned());
                failed.updated_at_ms = self.now();
                if self
                    .accounts
                    .store()
                    .upsert_projection(&failed)
                    .await
                    .is_err()
                {
                    tracing::error!(workspace = id.as_str(), "failed to store workspace failure");
                }
            }
            if let Some(number) = latest {
                self.report_sync(kind, id, number, Err(Failure::Sync));
            }
        }
    }

    pub async fn bootstrap_sync(self: &Arc<Self>) {
        let (revisions, damaged) = self.local_revisions().await;
        for (id, revision) in &revisions {
            self.discovery
                .reset(id, u64::from(revision.number), Kind::Claude);
        }
        for kind in ALL {
            if matches!(kind, Kind::GrokBuild | Kind::Cursor) {
                for (id, revision) in &revisions {
                    self.report_sync(kind, id, revision.number, Err(Failure::UnsupportedHarness));
                }
                continue;
            }
            let store = self.accounts.store();
            let (Ok(profiles), Ok(rows)) = (
                store.list_profiles(kind).await,
                store.list_projections(kind).await,
            ) else {
                self.queue(kind, SyncWork::Project(revisions.clone()));
                continue;
            };
            self.record_damaged_copies(kind, &damaged, &profiles, &rows)
                .await;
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
                    self.report_sync(kind, id, rev.number, Ok(&rev.digest));
                } else {
                    stale.insert(id.clone(), rev.clone());
                }
            }
            self.queue(kind, SyncWork::Project(stale));
        }
    }

    pub async fn after_save(self: &Arc<Self>, kind: Kind) {
        let (revisions, damaged) = self.local_revisions().await;
        if !damaged.is_empty() {
            let store = self.accounts.store();
            if let (Ok(profiles), Ok(rows)) = (
                store.list_profiles(kind).await,
                store.list_projections(kind).await,
            ) {
                self.record_damaged_copies(kind, &damaged, &profiles, &rows)
                    .await;
            }
        }
        if revisions.is_empty() {
            self.wake.notify_one();
        } else {
            self.queue(kind, SyncWork::Project(revisions));
        }
    }

    /// The Host found a damaged copy while it was running.
    async fn record_new_damage(self: &Arc<Self>, kind: Kind) {
        let (_, mut damaged) = self.local_revisions().await;
        let store = self.accounts.store();
        let (Ok(profiles), Ok(rows)) = (
            store.list_profiles(kind).await,
            store.list_projections(kind).await,
        ) else {
            return;
        };
        damaged.retain(|id| {
            rows.iter()
                .any(|row| &row.workspace_id == id && !records_damage(row))
        });
        self.record_damaged_copies(kind, &damaged, &profiles, &rows)
            .await;
    }

    pub(crate) fn queue(self: &Arc<Self>, kind: Kind, work: SyncWork) {
        if matches!(&work, SyncWork::Project(batch) if batch.is_empty()) {
            return;
        }
        let Ok(mut pending) = self.sync_queue.pending.lock() else {
            return;
        };
        if let Some(queue) = pending.get_mut(&kind) {
            queue.push_back(work);
            return;
        }
        pending.insert(kind, Default::default());
        let service = self.clone();
        self.tasks.spawn(async move {
            let mut work = work;
            loop {
                if service.shutdown.is_cancelled() {
                    break;
                }
                tokio::select! {
                    biased;
                    () = service.shutdown.cancelled() => return,
                    () = async {
                        match &work {
                            SyncWork::Project(batch) => service.project(kind, batch).await,
                            SyncWork::RecordDamage => service.record_new_damage(kind).await,
                        }
                    } => {}
                }
                let Ok(mut pending) = service.sync_queue.pending.lock() else {
                    break;
                };
                let Some(next) = pending.get_mut(&kind) else {
                    break;
                };
                let Some(queued) = next.pop_front() else {
                    pending.remove(&kind);
                    break;
                };
                work = queued;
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
            use futures_util::{StreamExt, stream::FuturesUnordered};
            let mut pending = FuturesUnordered::new();
            for profile in profiles.into_iter().filter(|p| {
                p.admin_status != ProfileAdminStatus::Retired && p.owner_person_id == self.owner
            }) {
                let profile_id = profile.profile_id;
                pending.push(async move { (profile_id, self.accounts.sync(profile).await) });
            }
            // Central keeps the aggregate row syncing until every profile has answered.
            while let Some((profile_id, result)) = pending.next().await {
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
                    let failure = if matches!(&result, Err(Failure::Busy)) {
                        Some(Failure::Busy)
                    } else {
                        success.is_none().then_some(Failure::Sync)
                    };
                    if let Some(error) = failure {
                        if error == Failure::Busy {
                            faults.insert(id.clone(), error);
                        } else {
                            faults.entry(id.clone()).or_insert(error);
                        }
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
            self.report_sync(
                kind,
                id,
                rev.number,
                faults.get(id).copied().map_or(Ok(rev.digest.as_str()), Err),
            );
        }
        self.wake.notify_one();
    }
    #[cfg(test)]
    pub(crate) fn queue_failed_syncs_for_test(self: &Arc<Self>, id: &WorkspaceId) {
        self.report_sync(Kind::Codex, id, 1, Err(Failure::Busy));
        self.report_sync(Kind::Codex, id, 2, Err(Failure::Sync));
    }

    fn report_sync(
        self: &Arc<Self>,
        kind: Kind,
        id: &WorkspaceId,
        target_revision: u32,
        result: Result<&str, Failure>,
    ) {
        use ReportWorkspaceExtensionProjectionRefusal as Denied;
        use ReportWorkspaceExtensionProjectionReply::Refused;
        let Ok(updated_at) = time(self.now()) else {
            return;
        };
        let Ok(observed_digest) = result.ok().map(text).transpose() else {
            return;
        };
        let ok = result.is_ok();
        let projection = WorkspaceExtensionProjectionRecordWire {
            workspace_id: id.clone(),
            machine_id: self.machine.clone(),
            harness: wire(kind),
            target_revision,
            observed_revision: ok.then_some(target_revision),
            observed_digest,
            state: if ok {
                ExtensionProjectionStateWire::Projected
            } else {
                ExtensionProjectionStateWire::Failed
            },
            last_error_code: result.err().map(|e| e.code().to_owned()),
            updated_at,
        };
        // Each result owns its place until Central answers. A later sync may
        // finish locally but cannot cancel or overtake an earlier report.
        let (sent, done) = tokio::sync::oneshot::channel();
        let previous = self
            .sync_queue
            .reports
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert((kind, id.clone()), done);
        let service = self.clone();
        self.tasks.spawn(async move{
            if let Some(previous) = previous {
                tokio::select! { () = service.shutdown.cancelled() => return, _ = previous => {} }
            }
            tokio::select!{
                ()=service.shutdown.cancelled()=>{},
                reply=service.report::<ReportWorkspaceExtensionProjectionRpc>(ReportWorkspaceExtensionProjection{projection},|r|matches!(r,Refused{reason:Denied::AuthorityLapsed{}}))=>{
                    if let Some((Refused{reason},_))=reply && !matches!(reason,Denied::RevisionConflict{}){tracing::error!("workspace projection refused");}
                }
            }
            let _ = sent.send(());
        });
    }
}
