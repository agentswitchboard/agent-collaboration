use super::{
    approval_atomicity_person::person_attachment,
    approval_store_cases::{first_holder, raise_and_commit, register, snapshot},
    fixtures::{key, operation_id, provider, session},
    native_approval_store::{FIXTURE_WORKSPACE, NativeApprovalStoreFixture, StoredSessionFacts},
};
use approval_request_protocol::{
    ActivateApprovalLeaseAckReply, ApprovalLeaseDurationPreset as Preset, ApprovalLeaseTarget,
    DecidedBy, Ending, GrantApprovalLeaseReply, GrantApprovalLeaseRequest, ProviderAnswer,
    RevokeApprovalLeaseReply, RevokeApprovalLeaseRequest,
};
use fleet_approvals::{
    ApprovalApplyingStore, ApprovalHolderAdmission, ApprovalHolderScope, ApprovalRunCapabilities,
    LeaseAnswer, PersonApprovalStoreReply, apply_person_with_capabilities,
};
use fleet_signin::{
    admit_person_link_approval,
    approval_person_commands::{
        ApprovalLeaseCommand, ApprovalLeaseOperation as Op, ApprovalPersonOperation,
    },
    person_proof::PersonSocketAttachment,
};

pub(super) struct LiveRun(pub(super) ApprovalHolderScope);
impl ApprovalRunCapabilities for LiveRun {
    fn eligible_runs(&self) -> Vec<ApprovalHolderScope> {
        vec![self.0.clone()]
    }
    fn supports_lease(&self, scope: &ApprovalHolderScope) -> bool {
        scope == &self.0
    }
}

pub(super) async fn person_command(
    fixture: &NativeApprovalStoreFixture,
    run: &LiveRun,
    web: &PersonSocketAttachment,
    operation: Op,
) -> LeaseAnswer {
    let command = ApprovalPersonOperation::Lease(ApprovalLeaseCommand {
        organization: run.0.organization_id.clone(),
        operation,
    });
    let (outcome, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let admission = admit_person_link_approval(web, command, loan)
                .await?
                .unwrap();
            let result = apply_person_with_capabilities(admission, &commit, ids, Some(run))
                .await?
                .unwrap();
            Ok(result.reply)
        })
        .await;
    let (proof, PersonApprovalStoreReply::Lease(reply)) = outcome.unwrap() else {
        panic!("wrong reply")
    };
    reply.take_fixture_reply(&proof).unwrap()
}

pub(super) async fn allow_run(fixture: &NativeApprovalStoreFixture) {
    fixture.alter_fixture("INSERT INTO login_machines(machine_id,label,state,created_at,updated_at) VALUES ('019ac19f-aa00-7000-8000-00000000a101','holder','active','1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z');
        INSERT INTO login_machine_allowances(allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at)
        VALUES ('019ac19f-aa00-7000-8000-00000000a109','019ac19f-aa00-7000-8000-00000000a101','019ac19f-aa00-7000-8000-00000000a1f0','active','019ac19f-aa00-7000-8000-00000000a110','automatic','1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z');").await;
}

#[tokio::test]
async fn upgrade_preserves_waiting_asks_and_only_arms_new_requests_after_ack() {
    let fixture = NativeApprovalStoreFixture::open_through(44).await;
    let run = LiveRun(first_holder());
    let holder = ApprovalHolderAdmission::for_fixture_scope(&run.0);
    let requester = session(&run.0.run.enrollment, 0xa104);
    register(&fixture, &run.0).await;
    fixture
        .store_session(&run.0.organization_id, &requester, None, true)
        .await;
    let web = person_attachment(&fixture, &run.0).await;
    let request = |n| {
        provider(
            &key(&run.0.run, n),
            &requester,
            "Unfiltered provider approval",
        )
    };
    let (original, _) = raise_and_commit(&fixture, &run.0, &request(1)).await;
    let before = snapshot(&fixture).await;
    let pool = fixture.reopen_pool().await;
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM approval_lifecycle_requests),
        (SELECT count(*) FROM approval_requests),(SELECT count(*) FROM approval_router_runs)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (1, 1, 1));
    fleet_storage_schema::workspace_migrations::central_migrator()
        .run(&pool)
        .await
        .unwrap();
    pool.close().await;
    assert_eq!(before, snapshot(&fixture).await);
    assert_eq!(
        original,
        raise_and_commit(&fixture, &run.0, &request(1)).await.0
    );
    allow_run(&fixture).await;
    let grant = |duration_preset| {
        Op::Grant(GrantApprovalLeaseRequest {
            target: ApprovalLeaseTarget::WorkspaceRoot {
                workspace_id: FIXTURE_WORKSPACE.parse().unwrap(),
            },
            duration_preset,
            operation_id: operation_id(401),
        })
    };
    let LeaseAnswer::Grant(GrantApprovalLeaseReply::Granted { lease }) =
        person_command(&fixture, &run, &web, grant(Preset::OneHour)).await
    else {
        panic!("grant refused")
    };
    fixture.clock.set_millis(2);
    assert!(
        matches!(person_command(&fixture,&run,&web,grant(Preset::OneHour)).await,LeaseAnswer::Grant(GrantApprovalLeaseReply::Granted{lease:replayed}) if replayed==lease)
    );
    assert!(matches!(
        person_command(&fixture, &run, &web, grant(Preset::EightHours)).await,
        LeaseAnswer::Grant(GrantApprovalLeaseReply::OperationConflict {})
    ));
    let raise = async |number| {
        let (result, _) = fixture
            .apply_on_loan(None, async |loan, commit, ids| {
                let mut store = ApprovalApplyingStore::new(
                    &commit,
                    loan,
                    &StoredSessionFacts,
                    &fixture.clock,
                    ids,
                )
                .with_lease_capabilities(&run);
                store
                    .raise_from_holder(&holder, Box::new(request(number)))
                    .await?;
                Ok(store.finish_effects())
            })
            .await;
        let (proof, effects) = result.unwrap();
        effects.release(&proof).unwrap().endings
    };
    assert!(raise(2).await.is_empty());
    let (ack, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut store =
                ApprovalApplyingStore::new(&commit, loan, &StoredSessionFacts, &fixture.clock, ids)
                    .with_lease_capabilities(&run);
            store
                .acknowledge_lease(&holder, lease.approval_grant_lease_id.clone())
                .await
        })
        .await;
    let (proof, reply) = ack.unwrap();
    assert_eq!(
        reply.take_fixture_reply(&proof).unwrap(),
        ActivateApprovalLeaseAckReply::Armed {}
    );
    assert!(raise(1).await.is_empty());
    assert!(raise(2).await.is_empty());
    let mut offers = raise(3).await;
    assert_eq!(offers.len(), 1);
    let ending = offers
        .pop()
        .unwrap()
        .take_for_holder(&holder)
        .unwrap()
        .into_ending();
    assert!(
        matches!(ending,Ending::Decided{answer:ProviderAnswer::Approval{option_id},by:DecidedBy::ApprovalLease{approval_grant_lease_id,..}} if option_id.get()==1 && approval_grant_lease_id==lease.approval_grant_lease_id)
    );
    assert!(raise(3).await.is_empty());
    let revoke = Op::Revoke(RevokeApprovalLeaseRequest {
        approval_grant_lease_id: lease.approval_grant_lease_id,
        operation_id: operation_id(402),
    });
    assert!(matches!(
        person_command(&fixture, &run, &web, revoke).await,
        LeaseAnswer::Revoke(RevokeApprovalLeaseReply::Revoked { .. })
    ));
    assert!(raise(4).await.is_empty());
}

#[tokio::test]
async fn hard_ceiling_expires_pending_and_erases_only_after_seven_days() {
    use super::fixtures::time;
    let (fixture, scope, _) = super::approval_store_cases::fixture_with_owner().await;
    let run = LiveRun(scope);
    let web = person_attachment(&fixture, &run.0).await;
    let command = Op::Grant(GrantApprovalLeaseRequest {
        target: ApprovalLeaseTarget::WorkspaceRoot {
            workspace_id: FIXTURE_WORKSPACE.parse().unwrap(),
        },
        duration_preset: Preset::OneHour,
        operation_id: operation_id(470),
    });
    let LeaseAnswer::Grant(GrantApprovalLeaseReply::Granted { lease }) =
        person_command(&fixture, &run, &web, command).await
    else {
        panic!("missing lease")
    };
    let expiry = lease.hard_expires_at.timestamp_millis();
    for at in [expiry, expiry + 604_800_000] {
        assert!(fixture.due_rows(time(at - 1), 2).await.is_empty());
        fixture.clock.set_millis(at);
        let rows = fixture.due_rows(time(at), 2).await;
        let [due] = rows.as_slice() else {
            panic!("expected one lease deadline")
        };
        assert_eq!(
            due.key.0,
            format!("approval-lease:{}", lease.approval_grant_lease_id)
        );
        assert_eq!(due.occurrence_ms, at);
        let (outcome, _) = fixture
            .apply(None, async |store| {
                store.apply_approval_due_work(&due.key, time(at)).await
            })
            .await;
        outcome.unwrap();
        let states = fixture
            .inspect_rows("SELECT state FROM approval_grant_leases")
            .await;
        if at == expiry {
            assert_eq!(states, ["expired"]);
        } else {
            assert!(states.is_empty());
        }
    }
    assert!(
        fixture
            .due_rows(time(expiry + 604_800_000), 2)
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn role_loss_and_regain_without_an_intervening_read_allows_immediate_replacement() {
    let (fixture, scope, _) = super::approval_store_cases::fixture_with_owner().await;
    let run = LiveRun(scope);
    let web = person_attachment(&fixture, &run.0).await;
    allow_run(&fixture).await;
    let grant = |operation| {
        Op::Grant(GrantApprovalLeaseRequest {
            target: ApprovalLeaseTarget::WorkspaceRoot {
                workspace_id: FIXTURE_WORKSPACE.parse().unwrap(),
            },
            duration_preset: Preset::OneHour,
            operation_id: operation_id(operation),
        })
    };
    let LeaseAnswer::Grant(GrantApprovalLeaseReply::Granted { lease: first }) =
        person_command(&fixture, &run, &web, grant(901)).await
    else {
        panic!("first grant")
    };
    fixture.alter_fixture("UPDATE workspace_members SET role='workspace_member',workspace_auth_epoch=workspace_auth_epoch+1 WHERE role='workspace_manager';
        UPDATE workspace_members SET role='workspace_manager',workspace_auth_epoch=workspace_auth_epoch+1 WHERE role='workspace_member';").await;
    let LeaseAnswer::Grant(GrantApprovalLeaseReply::Granted { lease: second }) =
        person_command(&fixture, &run, &web, grant(902)).await
    else {
        panic!("dead grant blocked replacement")
    };
    assert_ne!(
        first.approval_grant_lease_id,
        second.approval_grant_lease_id
    );
    assert_eq!(fixture.inspect_rows("SELECT approval_grant_lease_id FROM approval_grant_leases WHERE state='revoked' AND ended_reason='authority_standing_changed' AND issuer_workspace_auth_epoch=1").await,[first.approval_grant_lease_id.as_str()]);
    assert_eq!(fixture.inspect_rows("SELECT approval_grant_lease_id FROM approval_grant_leases WHERE state='pending_activation' AND issuer_workspace_auth_epoch=3").await,[second.approval_grant_lease_id.as_str()]);
    assert!(
        matches!(person_command(&fixture,&run,&web,grant(903)).await,
        LeaseAnswer::Grant(GrantApprovalLeaseReply::ActiveLeaseExists{existing_lease_id}) if existing_lease_id==second.approval_grant_lease_id)
    );
}

#[tokio::test]
async fn unreadable_pass_leaves_new_asks_waiting_and_does_not_hide_an_owed_ending() {
    let (fixture, scope, requester) = super::approval_store_cases::fixture_with_owner().await;
    let run = LiveRun(scope);
    let holder = ApprovalHolderAdmission::for_fixture_scope(&run.0);
    let web = person_attachment(&fixture, &run.0).await;
    allow_run(&fixture).await;
    let grant = Op::Grant(GrantApprovalLeaseRequest {
        target: ApprovalLeaseTarget::WorkspaceRoot {
            workspace_id: FIXTURE_WORKSPACE.parse().unwrap(),
        },
        duration_preset: Preset::OneHour,
        operation_id: operation_id(911),
    });
    let LeaseAnswer::Grant(GrantApprovalLeaseReply::Granted { lease }) =
        person_command(&fixture, &run, &web, grant).await
    else {
        panic!("missing lease")
    };
    let (ack, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut store =
                ApprovalApplyingStore::new(&commit, loan, &StoredSessionFacts, &fixture.clock, ids)
                    .with_lease_capabilities(&run);
            store
                .acknowledge_lease(&holder, lease.approval_grant_lease_id.clone())
                .await
        })
        .await;
    let (proof, reply) = ack.unwrap();
    assert_eq!(
        reply.take_fixture_reply(&proof).unwrap(),
        ActivateApprovalLeaseAckReply::Armed {}
    );
    let raise = async |number| {
        let (result, _) = fixture
            .apply_on_loan(None, async |loan, commit, ids| {
                let mut store = ApprovalApplyingStore::new(
                    &commit,
                    loan,
                    &StoredSessionFacts,
                    &fixture.clock,
                    ids,
                )
                .with_lease_capabilities(&run);
                let ask = provider(&key(&run.0.run, number), &requester, "Provider approval");
                store.raise_from_holder(&holder, Box::new(ask)).await?;
                Ok(store.finish_effects())
            })
            .await;
        let (proof, effects) = result.unwrap();
        effects.release(&proof).unwrap()
    };
    assert_eq!(raise(912).await.endings.len(), 1);
    fixture
        .alter_fixture("UPDATE approval_grant_leases SET duration_preset='invalid'")
        .await;
    assert!(raise(913).await.endings.is_empty());
    assert_eq!(
        fixture
            .inspect_rows(
                "SELECT request_id FROM approval_lifecycle_requests WHERE record_state='waiting'"
            )
            .await,
        [key(&run.0.run, 913).request_id.as_str()]
    );
    let (result, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut store =
                ApprovalApplyingStore::new(&commit, loan, &StoredSessionFacts, &fixture.clock, ids)
                    .with_lease_capabilities(&run);
            store.offer_run_leases(&holder).await?;
            store.recover_owed_approval_endings(&holder, None).await?;
            Ok(store.finish_effects())
        })
        .await;
    let (proof, pending) = result.unwrap();
    let effects = pending.release(&proof).unwrap();
    assert!(effects.leases.is_empty());
    assert_eq!(effects.endings.len(), 1);
    assert_eq!(
        effects.endings.first().unwrap().request_id(),
        &key(&run.0.run, 912).request_id
    );
}

#[tokio::test]
async fn missing_capability_and_changed_membership_never_authorize_a_new_ask() {
    let (fixture, scope, requester) = super::approval_store_cases::fixture_with_owner().await;
    let run = LiveRun(scope);
    let holder = ApprovalHolderAdmission::for_fixture_scope(&run.0);
    let web = person_attachment(&fixture, &run.0).await;
    allow_run(&fixture).await;
    let command = Op::Grant(GrantApprovalLeaseRequest {
        target: ApprovalLeaseTarget::TopSession {
            workspace_id: FIXTURE_WORKSPACE.parse().unwrap(),
            session_id: requester.session_id.clone(),
        },
        duration_preset: Preset::TwentyFourHours,
        operation_id: operation_id(471),
    });
    let LeaseAnswer::Grant(GrantApprovalLeaseReply::Granted { lease }) =
        person_command(&fixture, &run, &web, command).await
    else {
        panic!("missing lease")
    };
    let (ack, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut store =
                ApprovalApplyingStore::new(&commit, loan, &StoredSessionFacts, &fixture.clock, ids)
                    .with_lease_capabilities(&run);
            store
                .acknowledge_lease(&holder, lease.approval_grant_lease_id.clone())
                .await
        })
        .await;
    let (proof, reply) = ack.unwrap();
    assert_eq!(
        reply.take_fixture_reply(&proof).unwrap(),
        ActivateApprovalLeaseAckReply::Armed {}
    );
    let older = provider(&key(&run.0.run, 41), &requester, "Older reader");
    let (outcome, _) = fixture
        .apply(None, async |store| {
            store.raise_from_holder(&holder, Box::new(older)).await
        })
        .await;
    assert!(outcome.unwrap().ending_offers.is_empty());
    fixture.alter_fixture("UPDATE workspace_members SET membership_generation=membership_generation+1 WHERE person_id='019ac19f-aa00-7000-8000-00000000000b'").await;
    let (result, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut store =
                ApprovalApplyingStore::new(&commit, loan, &StoredSessionFacts, &fixture.clock, ids)
                    .with_lease_capabilities(&run);
            let request = provider(&key(&run.0.run, 42), &requester, "New membership");
            store.raise_from_holder(&holder, Box::new(request)).await?;
            Ok(store.finish_effects())
        })
        .await;
    let (proof, effects) = result.unwrap();
    let effects = effects.release(&proof).unwrap();
    assert!(effects.endings.is_empty());
    assert!(matches!(
        effects.leases.as_slice(),
        [fleet_approvals::ApprovalLeaseDelivery::Clear(_, _)]
    ));
    assert_eq!(
        fixture
            .inspect_rows("SELECT ended_reason FROM approval_grant_leases")
            .await,
        ["authority_standing_changed"]
    );
    assert_eq!(
        fixture
            .inspect_rows("SELECT record_state FROM approval_lifecycle_requests")
            .await,
        ["waiting", "waiting"]
    );
}

pub(super) async fn grant_session_pass(
    fixture: &NativeApprovalStoreFixture,
    run: &LiveRun,
    web: &PersonSocketAttachment,
    target: &fleet_approvals::ApprovalSession,
    operation: u16,
) -> workspace_ids::ApprovalGrantLeaseId {
    let grant = Op::Grant(GrantApprovalLeaseRequest {
        target: ApprovalLeaseTarget::TopSession {
            workspace_id: FIXTURE_WORKSPACE.parse().unwrap(),
            session_id: target.session_id.clone(),
        },
        duration_preset: Preset::OneHour,
        operation_id: operation_id(operation),
    });
    let LeaseAnswer::Grant(GrantApprovalLeaseReply::Granted { lease }) =
        person_command(fixture, run, web, grant).await
    else {
        panic!("expected session grant")
    };
    lease.approval_grant_lease_id
}

async fn corrupt_armed_session_pass() -> (
    NativeApprovalStoreFixture,
    LiveRun,
    fleet_approvals::ApprovalSession,
    PersonSocketAttachment,
) {
    let (fixture, scope, requester) = super::approval_store_cases::fixture_with_owner().await;
    let run = LiveRun(scope);
    let web = person_attachment(&fixture, &run.0).await;
    allow_run(&fixture).await;
    let id = grant_session_pass(&fixture, &run, &web, &requester, 921).await;
    let holder = ApprovalHolderAdmission::for_fixture_scope(&run.0);
    let (result, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut store =
                ApprovalApplyingStore::new(&commit, loan, &StoredSessionFacts, &fixture.clock, ids)
                    .with_lease_capabilities(&run);
            store.acknowledge_lease(&holder, id.clone()).await
        })
        .await;
    let (proof, ack) = result.unwrap();
    assert_eq!(
        ack.take_fixture_reply(&proof).unwrap(),
        ActivateApprovalLeaseAckReply::Armed {}
    );
    fixture
        .alter_fixture("UPDATE approval_grant_leases SET duration_preset='invalid'")
        .await;
    assert_eq!(fixture.inspect_rows("SELECT approval_grant_lease_id FROM approval_grant_leases WHERE duration_preset='invalid' AND state='active'").await, [id.as_str()]);
    (fixture, run, requester, web)
}

#[tokio::test]
async fn corrupt_pass_does_not_block_replacement_run_or_retirement_of_healthy_passes() {
    use approval_request_protocol::RegisterRunReply;
    let (fixture, run, _, web) = corrupt_armed_session_pass().await;
    let other = session(&run.0.run.enrollment, 0xa105);
    fixture
        .store_session(&run.0.organization_id, &other, None, true)
        .await;
    let healthy = grant_session_pass(&fixture, &run, &web, &other, 922).await;
    let mut replacement = run.0.clone();
    replacement.run.router_run = super::fixtures::router_run(0xa106);
    let register_run = async |scope: &ApprovalHolderScope| {
        let holder = ApprovalHolderAdmission::for_fixture_scope(scope);
        fixture
            .apply(None, async |store| {
                store.register_approval_run(&holder).await
            })
            .await
            .0
            .unwrap()
            .reply
    };
    assert_eq!(
        register_run(&replacement).await,
        RegisterRunReply::Registered {}
    );
    assert_eq!(register_run(&run.0).await, RegisterRunReply::RunRetired {});
    assert_eq!(fixture.inspect_rows("SELECT approval_grant_lease_id FROM approval_grant_leases WHERE ended_reason='router_run_retired'").await, [healthy.as_str()]);
    assert_eq!(
        fixture
            .inspect_rows("SELECT activation_state FROM approval_grant_lease_activations")
            .await,
        ["retired", "retired"]
    );
}

#[tokio::test]
async fn corrupt_pass_does_not_block_session_end_or_its_waiting_request() {
    let (fixture, run, requester, _) = corrupt_armed_session_pass().await;
    let request = provider(&key(&run.0.run, 923), &requester, "End this session");
    let _ = raise_and_commit(&fixture, &run.0, &request).await;
    fixture
        .store_session(&run.0.organization_id, &requester, None, false)
        .await;
    let (ended, _) = fixture
        .apply(None, async |store| {
            store
                .end_approval_session(&run.0.organization_id, &requester)
                .await
        })
        .await;
    let [offer] = ended.unwrap().ending_offers.try_into().unwrap();
    assert_eq!(offer.request.request_id(), request.request_id());
    assert_eq!(
        fixture
            .inspect_rows("SELECT record_state FROM approval_lifecycle_requests")
            .await,
        ["ended"]
    );
}

#[tokio::test]
async fn corrupt_overdue_pass_does_not_block_expiry_or_a_new_grant() {
    let (fixture, run, _, web) = corrupt_armed_session_pass().await;
    let other = session(&run.0.run.enrollment, 0xa105);
    fixture
        .store_session(&run.0.organization_id, &other, None, true)
        .await;
    let healthy = grant_session_pass(&fixture, &run, &web, &other, 924).await;
    fixture.clock.set_millis(super::fixtures::HOUR);
    let refreshed = super::approval_atomicity_person::socket_attachment(
        &fixture,
        &run.0,
        "web",
        &["approval:decide"],
    );
    let replacement = grant_session_pass(&fixture, &run, &refreshed, &other, 925).await;
    assert_ne!(replacement, healthy);
    assert_eq!(fixture.inspect_rows("SELECT approval_grant_lease_id FROM approval_grant_leases WHERE ended_reason='hard_expiry'").await,[healthy.as_str()]);
    assert_eq!(fixture.inspect_rows("SELECT approval_grant_lease_id FROM approval_grant_leases WHERE state='pending_activation'").await,[replacement.as_str()]);
}

async fn armed_workspace_lease_with_damaged_activations(
    grant_op: u16,
) -> (
    NativeApprovalStoreFixture,
    LiveRun,
    fleet_approvals::ApprovalSession,
    PersonSocketAttachment,
    approval_request_protocol::ApprovalLeaseView,
) {
    let (fixture, scope, requester) = super::approval_store_cases::fixture_with_owner().await;
    let run = LiveRun(scope);
    let holder = ApprovalHolderAdmission::for_fixture_scope(&run.0);
    let web = person_attachment(&fixture, &run.0).await;
    allow_run(&fixture).await;
    let grant = Op::Grant(GrantApprovalLeaseRequest {
        target: ApprovalLeaseTarget::WorkspaceRoot {
            workspace_id: FIXTURE_WORKSPACE.parse().unwrap(),
        },
        duration_preset: Preset::OneHour,
        operation_id: operation_id(grant_op),
    });
    let LeaseAnswer::Grant(GrantApprovalLeaseReply::Granted { lease }) =
        person_command(&fixture, &run, &web, grant).await
    else {
        panic!("expected workspace grant")
    };
    let (ack, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut store =
                ApprovalApplyingStore::new(&commit, loan, &StoredSessionFacts, &fixture.clock, ids)
                    .with_lease_capabilities(&run);
            store
                .acknowledge_lease(&holder, lease.approval_grant_lease_id.clone())
                .await
        })
        .await;
    let (proof, reply) = ack.unwrap();
    assert_eq!(
        reply.take_fixture_reply(&proof).unwrap(),
        ActivateApprovalLeaseAckReply::Armed {}
    );
    let id = lease.approval_grant_lease_id.as_str();
    let org = run.0.organization_id.as_str();
    let machine = run.0.run.enrollment.machine_id.as_str();
    let enrollment = run.0.run.enrollment.enrollment_id.as_str();
    // Insert one malformed-UUID activation row and one foreign-organization activation row.
    let pool = fixture.reopen_pool().await;
    sqlx::query(
        "INSERT INTO approval_grant_lease_activations(
            activation_id,approval_grant_lease_id,organization_id,machine_id,enrollment_id,
            router_run_id,activation_state,armed_at_ms,ended_at_ms,created_at,updated_at
        ) VALUES (
            '019ac19f-aa00-7000-8000-00000000d001',?,?,?,?,
            'not-a-uuid','armed',0,NULL,'1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z'
        ),(
            '019ac19f-aa00-7000-8000-00000000d002',?,'019ac19f-aa00-7000-8000-00000000ffff',
            ?,?,'019ac19f-aa00-7000-8000-00000000d099','pending_arm',
            NULL,NULL,'1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z'
        )",
    )
    .bind(id)
    .bind(org)
    .bind(machine)
    .bind(enrollment)
    .bind(id)
    .bind(machine)
    .bind(enrollment)
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    (fixture, run, requester, web, lease)
}

#[tokio::test]
async fn damaged_activation_rows_do_not_block_person_revoke() {
    let (fixture, run, requester, web, lease) =
        armed_workspace_lease_with_damaged_activations(931).await;
    let holder = ApprovalHolderAdmission::for_fixture_scope(&run.0);
    let lease_id = lease.approval_grant_lease_id;

    let command = ApprovalPersonOperation::Lease(ApprovalLeaseCommand {
        organization: run.0.organization_id.clone(),
        operation: Op::Revoke(RevokeApprovalLeaseRequest {
            approval_grant_lease_id: lease_id.clone(),
            operation_id: operation_id(932),
        }),
    });
    let (outcome, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let admission = admit_person_link_approval(&web, command, loan)
                .await?
                .unwrap();
            let result = apply_person_with_capabilities(admission, &commit, ids, Some(&run))
                .await?
                .unwrap();
            Ok((result.reply, result.effects))
        })
        .await;
    let (proof, (PersonApprovalStoreReply::Lease(reply), effects)) = outcome.unwrap() else {
        panic!("expected lease revoke reply")
    };
    let answer = reply.take_fixture_reply(&proof).unwrap();
    assert!(matches!(
        answer,
        LeaseAnswer::Revoke(RevokeApprovalLeaseReply::Revoked { lease })
            if lease.approval_grant_lease_id == lease_id
                && lease.state == approval_request_protocol::ApprovalLeaseState::Revoked
    ));
    let released = effects.release(&proof).unwrap();
    assert_eq!(released.leases.len(), 1);
    assert!(matches!(
        released.leases.as_slice(),
        [fleet_approvals::ApprovalLeaseDelivery::Clear(scope, req)]
            if scope == &run.0
                && req.approval_grant_lease_id == lease_id
                && req.router_run == run.0.run.router_run
    ));
    assert_eq!(
        fixture
            .inspect_rows("SELECT state FROM approval_grant_leases")
            .await,
        ["revoked"]
    );
    assert_eq!(
        fixture
            .inspect_rows("SELECT ended_reason FROM approval_grant_leases")
            .await,
        ["revoked_by_person"]
    );
    assert_eq!(
        fixture
            .inspect_rows(
                "SELECT activation_state FROM approval_grant_lease_activations ORDER BY activation_id"
            )
            .await,
        ["cleared", "cleared", "cleared"]
    );

    // Subsequent provider ask must remain waiting rather than auto-approving.
    let (raise_out, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut store =
                ApprovalApplyingStore::new(&commit, loan, &StoredSessionFacts, &fixture.clock, ids)
                    .with_lease_capabilities(&run);
            let ask = provider(&key(&run.0.run, 933), &requester, "Post-revoke ask");
            store.raise_from_holder(&holder, Box::new(ask)).await?;
            Ok(store.finish_effects())
        })
        .await;
    let (proof, pending) = raise_out.unwrap();
    assert!(pending.release(&proof).unwrap().endings.is_empty());
    assert_eq!(
        fixture
            .inspect_rows("SELECT record_state FROM approval_lifecycle_requests")
            .await,
        ["waiting"]
    );
}

#[tokio::test]
async fn damaged_activation_row_does_not_block_hard_expiry() {
    use super::fixtures::time;
    let (fixture, run, _, _, lease) = armed_workspace_lease_with_damaged_activations(934).await;
    let lease_id = lease.approval_grant_lease_id;
    let expiry = lease.hard_expires_at.timestamp_millis();
    fixture.clock.set_millis(expiry);
    let rows = fixture.due_rows(time(expiry), 2).await;
    let [due] = rows.as_slice() else {
        panic!("expected one lease deadline")
    };
    assert_eq!(due.key.0, format!("approval-lease:{lease_id}"));
    let (outcome, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut store =
                ApprovalApplyingStore::new(&commit, loan, &StoredSessionFacts, &fixture.clock, ids)
                    .with_lease_capabilities(&run);
            store
                .apply_approval_due_work(&due.key, time(expiry))
                .await?;
            Ok(store.finish_effects())
        })
        .await;
    let (proof, effects) = outcome.unwrap();
    let released = effects.release(&proof).unwrap();
    assert_eq!(released.leases.len(), 1);
    assert!(matches!(
        released.leases.as_slice(),
        [fleet_approvals::ApprovalLeaseDelivery::Clear(scope, req)]
            if scope == &run.0
                && req.approval_grant_lease_id == lease_id
                && req.router_run == run.0.run.router_run
    ));
    assert_eq!(
        fixture
            .inspect_rows("SELECT state FROM approval_grant_leases")
            .await,
        ["expired"]
    );
    assert_eq!(
        fixture
            .inspect_rows("SELECT ended_reason FROM approval_grant_leases")
            .await,
        ["hard_expiry"]
    );
    assert_eq!(
        fixture
            .inspect_rows(
                "SELECT activation_state FROM approval_grant_lease_activations ORDER BY activation_id"
            )
            .await,
        ["expired", "expired", "expired"]
    );
}
