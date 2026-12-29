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
