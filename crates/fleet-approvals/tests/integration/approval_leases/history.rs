//! Compare the committed effects of seeded command histories with a small independent ledger.
use super::{
    approval_atomicity_person::person_attachment,
    approval_lease_upgrade::{LiveRun, allow_run, person_command},
    approval_store_cases::{fixture_with_owner, register},
    fixtures::{enrollment, key, operation_id, provider, provider_stop, router_run},
    native_approval_store::{FIXTURE_WORKSPACE, StoredSessionFacts},
};
use approval_request_protocol::{
    ActivateApprovalLeaseAckReply, ApprovalLeaseDurationPreset, ApprovalLeaseTarget, DecidedBy,
    Ending, ExpireApprovalLeaseReply, GrantApprovalLeaseReply, GrantApprovalLeaseRequest,
    ProviderAnswer, RevokeApprovalLeaseRequest,
};
use fleet_approvals::{
    ApprovalApplyingStore, ApprovalHolderAdmission, ApprovalHolderScope, ApprovalRun, LeaseAnswer,
};
use fleet_signin::approval_person_commands::ApprovalLeaseOperation;
use hegel::{Hegel, Settings, generators as gs};

#[derive(Clone, Copy, Debug)]
enum Input {
    Ack,
    Raise,
    Retry,
    Stop,
    Revoke,
    Expire,
    WrongRun,
    MemberRemoved,
    MemberRejoined,
    Reset,
    Retire,
    EndSession,
    Advance,
}

#[test]
fn generated_approval_lease_histories_preserve_the_first_human_gate() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (baseline, scope, requester) = runtime.block_on(fixture_with_owner());
    Hegel::new(|case| {
        use Input::*;
        let mut steps = vec![Raise, Ack, Retry, WrongRun, Raise];
        for _ in 0..10 {
            steps.push(case.draw(gs::sampled_from(vec![
                Ack,
                Raise,
                Retry,
                Stop,
                Revoke,
                Expire,
                WrongRun,
                MemberRemoved,
                MemberRejoined,
                Reset,
                Retire,
                EndSession,
                Advance,
            ])));
        }
        steps.push(Raise);
        runtime.block_on(history(
            baseline.fork_control(),
            scope.clone(),
            requester.clone(),
            &steps,
        ));
    })
    .settings(Settings::new().test_cases(32).seed(Some(264)))
    .run();
}

async fn history(
    fixture: super::native_approval_store::NativeApprovalStoreFixture,
    scope: ApprovalHolderScope,
    requester: fleet_approvals::ApprovalSession,
    steps: &[Input],
) {
    let run = LiveRun(scope);
    let holder = ApprovalHolderAdmission::for_fixture_scope(&run.0);
    let wrong = ApprovalHolderScope {
        organization_id: run.0.organization_id.clone(),
        run: ApprovalRun {
            enrollment: enrollment(0xa111, 0xa112),
            router_run: router_run(0xa113),
        },
    };
    register(&fixture, &wrong).await;
    let wrong = ApprovalHolderAdmission::for_fixture_scope(&wrong);
    let web = person_attachment(&fixture, &run.0).await;
    allow_run(&fixture).await;
    let grant = ApprovalLeaseOperation::Grant(GrantApprovalLeaseRequest {
        target: ApprovalLeaseTarget::TopSession {
            workspace_id: FIXTURE_WORKSPACE.parse().unwrap(),
            session_id: requester.session_id.clone(),
        },
        operation_id: operation_id(511),
        duration_preset: ApprovalLeaseDurationPreset::OneHour,
    });
    let LeaseAnswer::Grant(GrantApprovalLeaseReply::Granted { lease }) =
        person_command(&fixture, &run, &web, grant).await
    else {
        panic!("grant refused")
    };
    let id = lease.approval_grant_lease_id;
    let mut armed = false;
    let mut ended = false;
    let mut session_live = true;
    let mut registered = true;
    let mut person_current = true;
    let mut number = 5000;
    for &step in steps {
        match step {
            Input::Ack => {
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
                        store.acknowledge_lease(&holder, id.clone()).await
                    })
                    .await;
                let (proof, pending) = result.unwrap();
                let reply = pending.take_fixture_reply(&proof).unwrap();
                assert_eq!(
                    matches!(reply, ActivateApprovalLeaseAckReply::Armed {}),
                    !ended,
                    "{steps:?}"
                );
                armed = !ended;
            }
            Input::Raise | Input::Retry => {
                let fresh = matches!(step, Input::Raise);
                if fresh {
                    number += 1;
                }
                let ask = provider(&key(&run.0.run, number), &requester, "History");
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
                        store.raise_from_holder(&holder, Box::new(ask)).await?;
                        Ok(store.finish_effects())
                    })
                    .await;
                let (proof, events) = result.unwrap();
                let mut offers = events.release(&proof).unwrap().endings;
                let decisions: Vec<_> = offers
                    .drain(..)
                    .filter_map(|offer| {
                        let ending = offer.take_for_holder(&holder).unwrap().into_ending();
                        if let Ending::Decided {
                            by:
                                DecidedBy::ApprovalLease {
                                    approval_grant_lease_id,
                                    ..
                                },
                            answer: ProviderAnswer::Approval { option_id },
                        } = ending
                        {
                            Some((approval_grant_lease_id, option_id.get()))
                        } else {
                            None
                        }
                    })
                    .collect();
                if fresh && armed && !ended {
                    assert_eq!(decisions, [(id.clone(), 1)], "{steps:?}");
                } else {
                    assert!(decisions.is_empty(), "{steps:?}");
                }
            }
            Input::Stop => {
                let ask = provider(&key(&run.0.run, number), &requester, "History");
                fixture
                    .apply(None, async |store| {
                        store.stop_from_holder(&holder, provider_stop(&ask)).await
                    })
                    .await
                    .0
                    .unwrap();
            }
            Input::Expire | Input::WrongRun => {
                let foreign = matches!(step, Input::WrongRun);
                let source = if foreign { &wrong } else { &holder };
                let outcome = fixture
                    .apply(None, async |store| {
                        store.expire_lease(source, id.clone()).await
                    })
                    .await
                    .0
                    .unwrap();
                if !ended {
                    if foreign || !armed {
                        assert_eq!(outcome.reply, ExpireApprovalLeaseReply::WrongRun {});
                    } else {
                        assert_eq!(outcome.reply, ExpireApprovalLeaseReply::Expired {});
                        ended = true;
                    }
                }
            }
            Input::Revoke if person_current => {
                let revoke = ApprovalLeaseOperation::Revoke(RevokeApprovalLeaseRequest {
                    approval_grant_lease_id: id.clone(),
                    operation_id: operation_id(512),
                });
                let _receipt = person_command(&fixture, &run, &web, revoke).await;
                ended = true;
            }
            Input::MemberRemoved => {
                fixture.alter_fixture("UPDATE workspace_members SET state='removed', removed_by_person_id=person_id,removed_at=updated_at WHERE person_id='019ac19f-aa00-7000-8000-00000000000b'").await;
                ended = true;
                person_current = false;
            }
            Input::MemberRejoined => {
                fixture.alter_fixture("UPDATE workspace_members SET state='active', removed_by_person_id=NULL,removed_at=NULL,membership_generation=membership_generation+1 WHERE state='removed'").await;
            }
            Input::Reset => {
                fixture.alter_fixture("UPDATE signin_authorization_floors SET minimum_revision=minimum_revision+1").await;
                ended = true;
                person_current = false;
            }
            Input::Retire if registered => {
                fixture
                    .apply(None, async |store| store.retire_approval_run(&holder).await)
                    .await
                    .0
                    .unwrap()
                    .reply
                    .unwrap();
                ended = true;
                registered = false;
            }
            Input::EndSession if session_live => {
                fixture
                    .store_session(&run.0.organization_id, &requester, None, false)
                    .await;
                fixture
                    .apply(None, async |store| {
                        store
                            .end_approval_session(&run.0.organization_id, &requester)
                            .await
                    })
                    .await
                    .0
                    .unwrap();
                session_live = false;
                ended = true;
            }
            Input::Advance => {
                fixture.clock.set_millis(3_600_000);
                ended = true;
                person_current = false;
            }
            Input::Revoke | Input::Retire | Input::EndSession => {}
        }
    }
}

// A pass-on is a second entry to the human gate, but a replay never is.
#[test]
fn generated_delegate_asks_match_the_human_gate_at_the_first_pass_only() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let family = runtime
        .block_on(super::native_session_approval_fixture::NativeSessionApprovalFixture::open());
    Hegel::new(|case| {
        let offer = case.draw(gs::integers::<u8>().max_value(2));
        let ack_before_raise = case.draw(gs::booleans());
        let ack_before_pass = case.draw(gs::booleans());
        let stop = case.draw(gs::booleans());
        let age = case.draw(gs::sampled_from(vec![1_i64, 3_599_999, 3_600_000]));
        runtime.block_on(delegate_ask(
            &family,
            offer,
            ack_before_raise,
            ack_before_pass,
            stop,
            age,
        ));
    })
    .settings(Settings::new().test_cases(32).seed(Some(265)))
    .run();
}

async fn delegate_ask(
    family: &super::native_session_approval_fixture::NativeSessionApprovalFixture,
    offer: u8,
    early: bool,
    late: bool,
    stop: bool,
    age: i64,
) {
    use super::{approval_atomicity_person::socket_attachment, fixtures::time};
    use approval_request_protocol::{
        Description, Label, PassOnApprovalReply, PassOnApprovalRequest, QuestionField,
        QuestionFieldId, QuestionFields, QuestionOffer, Raise, ToolInput, ToolKind,
        ToolRequestOffer, ToolRequestOfferFields,
    };
    use fleet_approvals::ActorApprovalSessionFacts;
    let fixture = &family.store.fork_control();
    fixture.provision_organization().await;
    let run = LiveRun(family.holder_scope().clone());
    let holder = ApprovalHolderAdmission::for_fixture_scope(&run.0);
    let web = socket_attachment(fixture, &run.0, "web", &["approval:decide"]);
    let grant = ApprovalLeaseOperation::Grant(GrantApprovalLeaseRequest {
        target: ApprovalLeaseTarget::WorkspaceRoot {
            workspace_id: FIXTURE_WORKSPACE.parse().unwrap(),
        },
        operation_id: operation_id(520),
        duration_preset: ApprovalLeaseDurationPreset::OneHour,
    });
    let LeaseAnswer::Grant(GrantApprovalLeaseReply::Granted { lease }) =
        person_command(fixture, &run, &web, grant).await
    else {
        panic!("grant refused")
    };
    let ack = async || {
        let (outcome, _) = fixture
            .apply_on_loan(None, async |loan, commit, ids| {
                let mut store = ApprovalApplyingStore::new(
                    &commit,
                    loan,
                    &ActorApprovalSessionFacts,
                    &fixture.clock,
                    ids,
                )
                .with_lease_capabilities(&run);
                store
                    .acknowledge_lease(&holder, lease.approval_grant_lease_id.clone())
                    .await
            })
            .await;
        let (proof, pending) = outcome.unwrap();
        assert_eq!(
            pending.take_fixture_reply(&proof).unwrap(),
            ActivateApprovalLeaseAckReply::Armed {}
        );
    };
    if early {
        ack().await;
    }
    let original = provider(&key(&run.0.run, 530), &family.requester, "Child");
    let Raise::ProviderApproval {
        request_id,
        holder: source,
        offer: options,
    } = &original
    else {
        panic!("fixture must supply an approval")
    };
    let ask = match offer {
        0 => original.clone(),
        1 => Raise::ToolRequest {
            request_id: request_id.clone(),
            holder: source.clone(),
            offer: ToolRequestOffer::new(ToolRequestOfferFields {
                title: "Command".into(),
                tool: None,
                kind: ToolKind::Execute,
                input: ToolInput::NotReported {},
                changes: vec![],
                texts: vec![],
                locations: vec![],
                attachments: vec![],
                options: options.options().clone(),
            })
            .unwrap(),
        },
        _ => Raise::ProviderQuestion {
            request_id: request_id.clone(),
            holder: source.clone(),
            offer: QuestionOffer::new(
                Description::new("Question").unwrap(),
                QuestionFields::new(vec![QuestionField::Text {
                    field_id: QuestionFieldId::new(1).unwrap(),
                    label: Label::new("Answer").unwrap(),
                    description: None,
                    required: true,
                }])
                .unwrap(),
            )
            .unwrap(),
        },
    };
    let (outcome, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut store = ApprovalApplyingStore::new(
                &commit,
                loan,
                &ActorApprovalSessionFacts,
                &fixture.clock,
                ids,
            )
            .with_lease_capabilities(&run);
            store
                .raise_from_holder(&holder, Box::new(ask.clone()))
                .await?;
            Ok(store.finish_effects())
        })
        .await;
    let (proof, pending) = outcome.unwrap();
    let effects = pending.release(&proof).unwrap();
    assert_eq!(effects.notices.len(), 1);
    assert!(effects.endings.is_empty());
    if late {
        ack().await;
    }
    if stop {
        fixture
            .apply(None, async |store| {
                store.stop_from_holder(&holder, provider_stop(&ask)).await
            })
            .await
            .0
            .unwrap();
    }
    fixture.clock.set_millis(age);
    let pass = async || {
        let (outcome, _) = fixture
            .apply_on_loan(None, async |loan, commit, ids| {
                let admitted = family
                    .authenticate(
                        loan,
                        &mut central_engine_model::Context {
                            now: time(age),
                            ids: &mut *ids,
                        },
                    )
                    .await?;
                let mut store = ApprovalApplyingStore::new(
                    &commit,
                    loan,
                    &ActorApprovalSessionFacts,
                    &fixture.clock,
                    ids,
                )
                .with_lease_capabilities(&run);
                let pending = store
                    .pass_on_as_session(
                        &admitted,
                        PassOnApprovalRequest {
                            request_id: request_id.clone(),
                            operation_id: operation_id(540),
                        },
                    )
                    .await?;
                Ok((pending, store.finish_effects()))
            })
            .await;
        let (proof, (reply, effects)) = outcome.unwrap();
        (
            reply.take_fixture_reply(&proof).unwrap(),
            effects.release(&proof).unwrap(),
        )
    };
    let (first, effects) = pass().await;
    if stop || age >= 3_600_000 {
        assert!(matches!(first, PassOnApprovalReply::TooLate {}));
    } else if (early || late) && offer != 2 {
        assert!(
            matches!(&first,PassOnApprovalReply::PassedOnAndDecided{by:DecidedBy::ApprovalLease{approval_grant_lease_id,..},..} if approval_grant_lease_id==&lease.approval_grant_lease_id)
        );
        assert_eq!(effects.endings.len(), 1);
    } else {
        assert!(matches!(first, PassOnApprovalReply::PassedOn { .. }));
        assert!(effects.endings.is_empty());
        if !early && !late {
            ack().await;
        }
    }
    let (replayed, effects) = pass().await;
    assert_eq!(first, replayed);
    assert!(effects.endings.is_empty());
}
