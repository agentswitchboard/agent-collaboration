//! Exercise refusal and precedence on the same committed SQLite loans as real decisions.
use super::{
    approval_atomicity_person::{person_attachment, retained_only_attachment, socket_attachment},
    approval_lease_upgrade::{LiveRun, person_command},
    approval_store_cases::fixture_with_owner,
    fixtures::{key, operation_id, person_id, provider, time},
    native_approval_store::{FIXTURE_WORKSPACE, NativeApprovalStoreFixture},
    native_session_approval_fixture::NativeSessionApprovalFixture,
};
use approval_request_protocol::{
    ActivateApprovalLeaseAckReply, ApprovalDestination, ApprovalLeaseDurationPreset,
    ApprovalLeaseTarget, ApprovalLeaseTargetKind, ApprovalLeaseView, DecidedBy, Ending,
    GrantApprovalLeaseReply, GrantApprovalLeaseRequest, PassOnApprovalReply, PassOnApprovalRequest,
    RevokeApprovalLeaseReply, RevokeApprovalLeaseRequest,
};
use fleet_approvals::{
    ActorApprovalSessionFacts, ApprovalApplyingStore, ApprovalHolderAdmission, LeaseAnswer,
};
use fleet_signin::{
    admit_person_link_approval,
    approval_person_commands::{
        ApprovalLeaseCommand, ApprovalLeaseListRequest, ApprovalLeaseOperation as Op,
        ApprovalPersonOperation,
    },
    person_proof::{AdmissionRefusal, PersonSocketAttachment},
};

fn workspace_target() -> ApprovalLeaseTarget {
    ApprovalLeaseTarget::WorkspaceRoot {
        workspace_id: FIXTURE_WORKSPACE.parse().unwrap(),
    }
}

fn grant(target: ApprovalLeaseTarget, operation: u16) -> Op {
    Op::Grant(GrantApprovalLeaseRequest {
        target,
        duration_preset: ApprovalLeaseDurationPreset::OneHour,
        operation_id: operation_id(operation),
    })
}

fn revoke(lease: &ApprovalLeaseView, operation: u16) -> Op {
    Op::Revoke(RevokeApprovalLeaseRequest {
        approval_grant_lease_id: lease.approval_grant_lease_id.clone(),
        operation_id: operation_id(operation),
    })
}

async fn issue(
    fixture: &NativeApprovalStoreFixture,
    run: &LiveRun,
    web: &PersonSocketAttachment,
    target: ApprovalLeaseTarget,
    operation: u16,
) -> ApprovalLeaseView {
    let LeaseAnswer::Grant(GrantApprovalLeaseReply::Granted { lease }) =
        person_command(fixture, run, web, grant(target, operation)).await
    else {
        panic!("expected a new grant")
    };
    lease
}

#[tokio::test]
async fn retained_only_web_caller_cannot_grant_revoke_or_list() {
    let (fixture, scope, _) = fixture_with_owner().await;
    let run = LiveRun(scope);
    let web = person_attachment(&fixture, &run.0).await;
    let lease = issue(&fixture, &run, &web, workspace_target(), 801).await;
    let missing = retained_only_attachment(&fixture, &run.0);
    for operation in [
        grant(workspace_target(), 802),
        revoke(&lease, 803),
        Op::List(ApprovalLeaseListRequest {
            workspace_id: Some(lease.workspace_id.clone()),
            include_ended: true,
            cursor: None,
            limit: Default::default(),
        }),
    ] {
        let command = ApprovalPersonOperation::Lease(ApprovalLeaseCommand {
            organization: run.0.organization_id.clone(),
            operation,
        });
        let (result, evidence) = fixture
            .apply_on_loan(None, async |loan, _, _| {
                assert!(matches!(
                    admit_person_link_approval(&missing, command, loan).await?,
                    Err(AdmissionRefusal::NotPermitted)
                ));
                Ok(())
            })
            .await;
        result.unwrap();
        assert!(evidence.sql_writes.is_empty());
    }
}

#[tokio::test]
async fn workspace_refusals_issue_no_approval_writes() {
    use super::approval_atomicity_person::apply_person;
    use fleet_approvals::PersonApprovalStoreReply;

    let (fixture, scope, _) = fixture_with_owner().await;
    let run = LiveRun(scope);
    let web = person_attachment(&fixture, &run.0).await;
    let lease = issue(&fixture, &run, &web, workspace_target(), 841).await;
    for (change, ordinal) in [
        (
            "UPDATE workspace_members SET role='workspace_member' WHERE person_id='019ac19f-aa00-7000-8000-00000000000b'",
            842,
        ),
        (
            "DELETE FROM workspace_members WHERE person_id='019ac19f-aa00-7000-8000-00000000000b'",
            844,
        ),
    ] {
        fixture.alter_fixture(change).await;
        for operation in [
            grant(workspace_target(), ordinal),
            revoke(&lease, ordinal + 1),
        ] {
            let granting = matches!(operation, Op::Grant(_));
            let command = ApprovalPersonOperation::Lease(ApprovalLeaseCommand {
                organization: run.0.organization_id.clone(),
                operation,
            });
            let (result, evidence) = apply_person(&fixture, None, &web, &command).await;
            let (proof, applied) = result.unwrap();
            let PersonApprovalStoreReply::Lease(pending) = applied.reply else {
                panic!("expected a lease reply")
            };
            let answer = pending.take_fixture_reply(&proof).unwrap();
            if granting {
                assert!(matches!(
                    answer,
                    LeaseAnswer::Grant(GrantApprovalLeaseReply::NotPermitted {})
                ));
            } else {
                assert!(matches!(
                    answer,
                    LeaseAnswer::Revoke(RevokeApprovalLeaseReply::NotVisible {})
                ));
            }
            assert!(evidence.sql_writes.is_empty());
        }
    }
}

async fn family_web(family: &NativeSessionApprovalFixture) -> (LiveRun, PersonSocketAttachment) {
    family.store.provision_organization().await;
    let run = LiveRun(family.holder_scope().clone());
    let web = socket_attachment(&family.store, &run.0, "web", &["approval:decide"]);
    (run, web)
}

async fn parent_target(family: &NativeSessionApprovalFixture) -> ApprovalLeaseTarget {
    let pool = family.store.reopen_pool().await;
    let parent: String = sqlx::query_scalar(
        "SELECT d.parent_session_id FROM actor_delegates d
         JOIN actor_machine_sessions s ON s.central_session_id=d.delegate_session_id
         WHERE d.delegate_session_id=? AND s.session_state='active' AND s.session_kind='delegate'",
    )
    .bind(family.requester.session_id.as_str())
    .fetch_one(&pool)
    .await
    .unwrap();
    pool.close().await;
    ApprovalLeaseTarget::TopSession {
        workspace_id: FIXTURE_WORKSPACE.parse().unwrap(),
        session_id: parent.parse().unwrap(),
    }
}

#[tokio::test]
async fn active_child_delegate_is_ineligible_but_its_parent_can_be_targeted() {
    let family = NativeSessionApprovalFixture::open().await;
    let (run, web) = family_web(&family).await;
    let parent = parent_target(&family).await;
    let child = ApprovalLeaseTarget::TopSession {
        workspace_id: FIXTURE_WORKSPACE.parse().unwrap(),
        session_id: family.requester.session_id.clone(),
    };
    assert!(matches!(
        person_command(&family.store, &run, &web, grant(child, 811)).await,
        LeaseAnswer::Grant(GrantApprovalLeaseReply::TargetNotEligible {})
    ));
    assert!(
        family
            .store
            .inspect_rows("SELECT approval_grant_lease_id FROM approval_grant_leases")
            .await
            .is_empty()
    );
    let issued = issue(&family.store, &run, &web, parent.clone(), 812).await;
    assert_eq!(issued.target, parent);
}

#[tokio::test]
async fn revoke_replay_cannot_be_redirected_to_a_second_live_grant() {
    let family = NativeSessionApprovalFixture::open().await;
    let (run, web) = family_web(&family).await;
    let store = &family.store;
    let first = issue(store, &run, &web, workspace_target(), 821).await;
    let second = issue(store, &run, &web, parent_target(&family).await, 822).await;
    assert!(matches!(
        person_command(store, &run, &web, revoke(&first, 823)).await,
        LeaseAnswer::Revoke(RevokeApprovalLeaseReply::Revoked { .. })
    ));
    let before = store
        .inspect_rows(
            "SELECT json_array(approval_grant_lease_id,state,ended_at_ms,ended_reason,updated_at)
        FROM approval_grant_leases ORDER BY approval_grant_lease_id",
        )
        .await;
    assert!(matches!(
        person_command(store, &run, &web, revoke(&second, 823)).await,
        LeaseAnswer::Revoke(RevokeApprovalLeaseReply::OperationConflict {})
    ));
    assert_eq!(store.inspect_rows("SELECT json_array(approval_grant_lease_id,state,ended_at_ms,ended_reason,updated_at)
        FROM approval_grant_leases ORDER BY approval_grant_lease_id").await, before);
    assert!(matches!(
        person_command(store, &run, &web, revoke(&second, 824)).await,
        LeaseAnswer::Revoke(RevokeApprovalLeaseReply::Revoked { lease }) if lease.approval_grant_lease_id == second.approval_grant_lease_id
    ));
}

async fn arm(family: &NativeSessionApprovalFixture, run: &LiveRun, lease: &ApprovalLeaseView) {
    let holder = ApprovalHolderAdmission::for_fixture_scope(&run.0);
    let (result, _) = family
        .store
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut store = ApprovalApplyingStore::new(
                &commit,
                loan,
                &ActorApprovalSessionFacts,
                &family.store.clock,
                ids,
            )
            .with_lease_capabilities(run);
            store
                .acknowledge_lease(&holder, lease.approval_grant_lease_id.clone())
                .await
        })
        .await;
    let (proof, ack) = result.unwrap();
    assert_eq!(
        ack.take_fixture_reply(&proof).unwrap(),
        ActivateApprovalLeaseAckReply::Armed {}
    );
}

async fn assert_child_escalation(
    family: &NativeSessionApprovalFixture,
    run: &LiveRun,
    ordinal: u16,
    expected: DecidedBy,
) {
    let holder = ApprovalHolderAdmission::for_fixture_scope(&run.0);
    let request = key(&run.0.run, ordinal);
    let ask = provider(&request, &family.requester, "Child request");
    let (raised, _) = family
        .store
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut store = ApprovalApplyingStore::new(
                &commit,
                loan,
                &ActorApprovalSessionFacts,
                &family.store.clock,
                ids,
            )
            .with_lease_capabilities(run);
            store.raise_from_holder(&holder, Box::new(ask)).await?;
            Ok(store.finish_effects())
        })
        .await;
    let (proof, pending) = raised.unwrap();
    let initial = pending.release(&proof).unwrap();
    assert!(initial.endings.is_empty());
    assert_eq!(initial.notices.len(), 1);

    let (passed, _) = family
        .store
        .apply_on_loan(None, async |loan, commit, ids| {
            let parent = family
                .authenticate(
                    loan,
                    &mut central_engine_model::Context {
                        now: time(0),
                        ids: &mut *ids,
                    },
                )
                .await?;
            let mut store = ApprovalApplyingStore::new(
                &commit,
                loan,
                &ActorApprovalSessionFacts,
                &family.store.clock,
                ids,
            )
            .with_lease_capabilities(run);
            let reply = store
                .pass_on_as_session(
                    &parent,
                    PassOnApprovalRequest {
                        request_id: request.request_id.clone(),
                        operation_id: operation_id(ordinal + 100),
                    },
                )
                .await?;
            Ok((reply, store.finish_effects()))
        })
        .await;
    let (proof, (reply, effects)) = passed.unwrap();
    assert!(matches!(reply.take_fixture_reply(&proof).unwrap(),
        PassOnApprovalReply::PassedOnAndDecided { to: ApprovalDestination::People {}, by, .. } if by == expected));
    let mut endings = effects.release(&proof).unwrap().endings;
    assert_eq!(endings.len(), 1);
    let delivery = endings.pop().unwrap().take_for_holder(&holder).unwrap();
    assert_eq!(delivery.request_id(), &request.request_id);
    assert!(matches!(delivery.into_ending(), Ending::Decided { by, .. } if by == expected));
}

#[tokio::test]
async fn parent_pass_prefers_armed_top_session_then_uses_workspace_after_revocation() {
    let family = NativeSessionApprovalFixture::open().await;
    let (run, web) = family_web(&family).await;
    let root = issue(&family.store, &run, &web, workspace_target(), 831).await;
    let top = issue(&family.store, &run, &web, parent_target(&family).await, 832).await;
    arm(&family, &run, &root).await;
    arm(&family, &run, &top).await;
    assert_child_escalation(
        &family,
        &run,
        833,
        DecidedBy::ApprovalLease {
            approval_grant_lease_id: top.approval_grant_lease_id.clone(),
            issuer_person_id: person_id(11),
            target_kind: ApprovalLeaseTargetKind::TopSession,
        },
    )
    .await;
    assert!(matches!(
        person_command(&family.store, &run, &web, revoke(&top, 834)).await,
        LeaseAnswer::Revoke(RevokeApprovalLeaseReply::Revoked { .. })
    ));
    assert_child_escalation(
        &family,
        &run,
        835,
        DecidedBy::ApprovalLease {
            approval_grant_lease_id: root.approval_grant_lease_id,
            issuer_person_id: person_id(11),
            target_kind: ApprovalLeaseTargetKind::WorkspaceRoot,
        },
    )
    .await;
}
