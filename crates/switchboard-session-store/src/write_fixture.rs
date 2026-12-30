//! One real store write at a time. Prepare prerequisites separately so a setup
//! write cannot take credit for the operation under test.
#![expect(
    clippy::expect_used,
    reason = "Invalid fixture data must fail the calling test"
)]

use crate::ProviderOperationStore;
use collaboration_protocol::{
    OperationId, ProviderIdentity, ProviderOperationEffect, ProviderOperationKind,
    ProviderReconciliationState, ProviderRequestedPolicy, RouterAccess, SessionRef,
};
use switchboard_session_store_contracts::{
    ProviderOperationAdmission, ProviderRegistrationAttachment, ProviderRegistrationCreator,
    ProviderRegistrationLaunch, ProviderSessionBinding, ProviderSessionEnding,
    ProviderSessionRecord, StoredEndCause, StoredHarness, StoredSessionKind,
    StoredSessionSettlement,
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum WriteKind {
    Record,
    RecordExisting,
    SettleOperation,
    SettleExisting,
    Mode,
    Launch,
    Register,
    EndUnbound,
    EndEnrollment,
    SettleRegistration,
    PinProvider,
    PinCentral,
    Parent,
    Admit,
    AdmitTarget,
    AdmitQueued,
    Dispatch,
    GuardedDispatch,
    Unmark,
    Target,
    Terminal,
    Reconcile,
    NotReconcilable,
    Confirm,
    Prune,
}

impl WriteKind {
    pub const ALL: &'static [Self] = &[
        Self::Record,
        Self::RecordExisting,
        Self::SettleOperation,
        Self::SettleExisting,
        Self::Mode,
        Self::Launch,
        Self::Register,
        Self::EndUnbound,
        Self::EndEnrollment,
        Self::SettleRegistration,
        Self::PinProvider,
        Self::PinCentral,
        Self::Parent,
        Self::Admit,
        Self::AdmitTarget,
        Self::AdmitQueued,
        Self::Dispatch,
        Self::GuardedDispatch,
        Self::Unmark,
        Self::Target,
        Self::Terminal,
        Self::Reconcile,
        Self::NotReconcilable,
        Self::Confirm,
        Self::Prune,
    ];

    pub fn writes_session(self) -> bool {
        match self {
            Self::Record
            | Self::RecordExisting
            | Self::SettleOperation
            | Self::SettleExisting
            | Self::Mode
            | Self::Launch
            | Self::Register
            | Self::EndUnbound
            | Self::EndEnrollment
            | Self::SettleRegistration
            | Self::PinProvider
            | Self::PinCentral
            | Self::Parent => true,
            Self::Admit
            | Self::AdmitTarget
            | Self::AdmitQueued
            | Self::Dispatch
            | Self::GuardedDispatch
            | Self::Unmark
            | Self::Target
            | Self::Terminal
            | Self::Reconcile
            | Self::NotReconcilable
            | Self::Confirm
            | Self::Prune => false,
        }
    }
}

pub fn prompt_admission(target: &SessionRef, index: u32) -> ProviderOperationAdmission {
    ProviderOperationAdmission {
        operation_id: OperationId::try_from(format!("019abcde-f001-7a23-8b45-0001{index:08x}"))
            .expect("operation id"),
        operation_kind: ProviderOperationKind::ConversationPrompt,
        binding: serde_json::from_value(serde_json::json!({
            "kind": "externalProvider",
            "binding": {
                "endpoint": target.endpoint,
                "bindingId": "fixture-claude-binding",
                "runtime": {"provider": "claudeCode", "runtimeName": "fixture-provider"},
                "transport": "stdioAcp",
                "generation": {
                    "serviceEpoch": "019abcde-f001-7a23-8b45-6789abcdef21",
                    "generation": 7
                },
                "capabilities": [{"name": "prompt", "status": "supported", "evidence": "advertised"}]
            }
        })).expect("binding"),
        admitted_at_ms: 1,
    }
}

pub struct WriteCase {
    kind: WriteKind,
    record: ProviderSessionRecord,
    attachment: ProviderRegistrationAttachment,
    binding: ProviderSessionBinding,
    admission: ProviderOperationAdmission,
}

fn launch() -> ProviderRegistrationLaunch {
    ProviderRegistrationLaunch {
        central_grant_origin: false,
        agent_program: StoredHarness::Claude,
        session_kind: StoredSessionKind::Ordinary {},
        creator: ProviderRegistrationCreator::RouterOperator,
    }
}

impl WriteCase {
    pub async fn prepare(
        store: &mut ProviderOperationStore,
        kind: WriteKind,
        index: u32,
        target: SessionRef,
        attachment: ProviderRegistrationAttachment,
        binding: ProviderSessionBinding,
    ) -> Self {
        let mut admission = prompt_admission(&target, index);
        let owner = ProviderIdentity::try_human("fixture-owner".to_owned()).expect("owner");
        let mut record = ProviderSessionRecord {
            desired_state: Default::default(),
            target,
            working_directory: "/fixture/project".to_owned().try_into().expect("directory"),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: owner.clone(),
            approver: owner,
            antigravity_account_id: None,
            updated_at_ms: 10,
            resume: Default::default(),
        };
        if matches!(kind, WriteKind::RecordExisting | WriteKind::SettleExisting) {
            store
                .record_session(&record)
                .await
                .expect("original session");
            record.resume.requested_mode = Some("updated-mode".into());
            record.updated_at_ms = 20;
        }
        let target = &record.target;
        match kind {
            WriteKind::Record
            | WriteKind::RecordExisting
            | WriteKind::Launch
            | WriteKind::Admit
            | WriteKind::AdmitTarget
            | WriteKind::AdmitQueued => {}
            WriteKind::Mode | WriteKind::PinProvider | WriteKind::Parent => {
                store.record_session(&record).await.expect("record")
            }
            WriteKind::Register
            | WriteKind::EndUnbound
            | WriteKind::EndEnrollment
            | WriteKind::SettleRegistration
            | WriteKind::PinCentral => {
                store
                    .record_provider_launch(&record, &attachment, &launch())
                    .await
                    .expect("launch");
                if !matches!(kind, WriteKind::Register | WriteKind::EndUnbound) {
                    store
                        .save_provider_registration(target, &attachment, &binding, 20)
                        .await
                        .expect("register");
                }
            }
            WriteKind::SettleOperation
            | WriteKind::SettleExisting
            | WriteKind::Dispatch
            | WriteKind::GuardedDispatch
            | WriteKind::Unmark
            | WriteKind::Target
            | WriteKind::Terminal
            | WriteKind::Reconcile
            | WriteKind::NotReconcilable
            | WriteKind::Confirm
            | WriteKind::Prune => {
                if kind == WriteKind::SettleOperation {
                    admission.operation_kind = ProviderOperationKind::ConversationCreate;
                } else if kind == WriteKind::SettleExisting {
                    admission.operation_kind = ProviderOperationKind::ConversationLoad;
                }
                let dispatched = matches!(
                    kind,
                    WriteKind::SettleOperation
                        | WriteKind::SettleExisting
                        | WriteKind::Unmark
                        | WriteKind::Confirm
                        | WriteKind::Terminal
                        | WriteKind::Prune
                );
                store
                    .admit_with_target(
                        admission.clone(),
                        matches!(kind, WriteKind::Confirm | WriteKind::SettleExisting)
                            .then_some(target),
                        dispatched.then_some(2),
                        None,
                        || true,
                    )
                    .await
                    .expect("admission")
                    .expect("committed");
                if kind == WriteKind::Prune {
                    finish_prompt(store, &admission.operation_id).await;
                }
            }
        }
        Self {
            kind,
            record,
            attachment,
            binding,
            admission,
        }
    }

    pub async fn apply(self, store: &mut ProviderOperationStore) {
        let target = &self.record.target;
        let id = self.admission.operation_id.clone();
        let central_session_id = self.binding.central_session_id.clone();
        let profile = Uuid::parse_str("019abcde-f001-7a23-8b45-6789abcdef26").expect("profile");
        match self.kind {
            WriteKind::Record | WriteKind::RecordExisting => {
                store.record_session(&self.record).await.expect("record")
            }
            WriteKind::SettleOperation | WriteKind::SettleExisting => store
                .settle_session_operation(&id, &self.record)
                .await
                .expect("settle"),
            WriteKind::Mode => store
                .record_session_mode(target, "new-mode", 30)
                .await
                .expect("mode"),
            WriteKind::Launch => store
                .record_provider_launch(&self.record, &self.attachment, &launch())
                .await
                .expect("launch"),
            WriteKind::Register => store
                .save_provider_registration(target, &self.attachment, &self.binding, 30)
                .await
                .expect("register"),
            WriteKind::EndUnbound | WriteKind::EndEnrollment | WriteKind::SettleRegistration => {
                let ending = if self.kind == WriteKind::EndUnbound {
                    ProviderSessionEnding::Unbound
                } else if self.kind == WriteKind::EndEnrollment {
                    ProviderSessionEnding::EnrollmentEnded { central_session_id }
                } else {
                    ProviderSessionEnding::Settled {
                        central_session_id,
                        settlement: StoredSessionSettlement::Ended {
                            cause: StoredEndCause::GivenUp {},
                            time: "2026-12-03T11:30:00.000Z"
                                .to_owned()
                                .try_into()
                                .expect("time"),
                        },
                    }
                };
                assert!(
                    store
                        .settle_provider_registration(target, &self.attachment, &ending, 30)
                        .await
                        .expect("end")
                );
            }
            WriteKind::PinProvider => {
                assert_eq!(
                    store
                        .pin_account_profile_if_absent(target, profile)
                        .await
                        .expect("pin"),
                    profile
                );
            }
            WriteKind::PinCentral => {
                let central = central_session_id.as_str().parse().expect("central id");
                assert_eq!(
                    store
                        .pin_account_profile_by_central_session_if_absent(central, profile)
                        .await
                        .expect("pin"),
                    profile
                );
            }
            WriteKind::Parent => store
                .set_parent_central_session_id(target, &central_session_id)
                .await
                .expect("parent"),
            WriteKind::Admit => {
                store.admit(self.admission).await.expect("admit");
            }
            WriteKind::AdmitTarget => {
                store
                    .admit_with_target(self.admission, Some(target), None, None, || true)
                    .await
                    .expect("admit")
                    .expect("commit");
            }
            WriteKind::AdmitQueued => {
                store
                    .admit_queued_prompt_at_dispatch(self.admission, target, 2)
                    .await
                    .expect("queued");
            }
            WriteKind::Dispatch => {
                store
                    .mark_may_have_dispatched(&id, 2)
                    .await
                    .expect("dispatch");
            }
            WriteKind::GuardedDispatch => {
                store
                    .mark_may_have_dispatched_if(&id, 2, || true)
                    .await
                    .expect("dispatch")
                    .expect("commit");
            }
            WriteKind::Unmark => {
                store.unmark_undispatched(&id, 3).await.expect("unmark");
            }
            WriteKind::Target => {
                store.record_target(&id, target, 3).await.expect("target");
            }
            WriteKind::Terminal => finish_prompt(store, &id).await,
            WriteKind::Reconcile => {
                let record = store.inspect(&id).await.expect("read").expect("operation");
                store
                    .reconcile_unowned_operation(record, 3)
                    .await
                    .expect("reconcile");
            }
            WriteKind::NotReconcilable => {
                store
                    .record_not_reconcilable(&id, 3)
                    .await
                    .expect("unresolved");
            }
            WriteKind::Confirm => {
                store
                    .confirm_recorded_target(&id, 3)
                    .await
                    .expect("confirm");
            }
            WriteKind::Prune => {
                assert!(
                    store
                        .prune_terminal_before(5, &Default::default())
                        .await
                        .expect("prune")
                        > 0
                );
            }
        }
        if matches!(
            self.kind,
            WriteKind::RecordExisting | WriteKind::SettleExisting
        ) {
            let saved = store
                .session_record(target)
                .await
                .expect("read updated session")
                .expect("existing session");
            assert_eq!(saved.resume.requested_mode.as_deref(), Some("updated-mode"));
        }
    }
}

pub async fn finish_prompt(store: &mut ProviderOperationStore, id: &OperationId) {
    store
        .record_terminal(
            id,
            ProviderOperationEffect::Applied,
            ProviderReconciliationState::Confirmed,
            None,
            4,
        )
        .await
        .expect("finish");
}

#[cfg(test)]
#[path = "session_write_counter_test.rs"]
mod tests;

/// Persist a healthy session and damage only the unknown create before a cold read.
pub async fn seed_damaged_create(
    store: &mut ProviderOperationStore,
    binding: &collaboration_protocol::ProviderBindingIdentity,
    broken_binding: bool,
    endpoint: Option<&str>,
    session: Option<&str>,
) -> ProviderSessionRecord {
    let owner = ProviderIdentity::try_human("fixture-owner".to_owned()).expect("owner");
    let record = ProviderSessionRecord {
        target: SessionRef {
            endpoint: binding.endpoint.clone(),
            session_id: "healthy".to_owned().try_into().expect("session ID"),
        },
        desired_state: Default::default(),
        working_directory: "/fixture/project".to_owned().try_into().expect("directory"),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: owner.clone(),
        approver: owner,
        antigravity_account_id: None,
        updated_at_ms: 10,
        resume: Default::default(),
    };
    store
        .record_session(&record)
        .await
        .expect("healthy session");
    let id = OperationId::generate();
    let create = ProviderOperationAdmission {
        operation_id: id.clone(),
        operation_kind: ProviderOperationKind::ConversationCreate,
        binding: collaboration_protocol::ConversationBindingIdentity::ExternalProvider {
            binding: binding.clone(),
        },
        admitted_at_ms: 1,
    };
    store
        .admit_with_target(create, None, Some(2), None, || true)
        .await
        .expect("admit create")
        .expect("committed");
    let damaged = sqlx::query("UPDATE provider_operations SET binding_json=CASE WHEN ? THEN '{}' ELSE binding_json END,
        target_service_id=?, target_endpoint_id=?, target_session_id=? WHERE operation_id=? AND effect='unknown'")
        .bind(broken_binding).bind(endpoint.map(|_|String::from(binding.endpoint.service_id.clone())))
        .bind(endpoint).bind(session).bind(id.as_str()).execute(store.connection_mut().await.expect("writer")).await.expect("damage create");
    assert_eq!(damaged.rows_affected(), 1);
    record
}
