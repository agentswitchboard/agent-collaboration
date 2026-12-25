//! Keep the signed challenge across restart and consume the sealed envelope exactly once.
use super::{
    BeginMachineOnboarding, Envelope, HandoffPeer, HarnessAccountsFixture, Links, MacCall,
    MacCallReply, OnboardingChallengeWire, Result, ScanMaterial, count, heartbeat, uuid_key,
};
use central_link_protocol::{
    harness_accounts_mac_rpc::{
        BeginMachineOnboardingReply, CancelMachineOnboardingReply, OnboardingSettlementWire,
        ReportMachineOnboardingChallenge, ReportMachineOnboardingChallengeReply,
        ReportMachineOnboardingChallengeRpc, SettleMachineOnboardingCeremony,
        SettleMachineOnboardingCeremonyReply, SettleMachineOnboardingCeremonyRpc,
        SubmitMachineOnboardingEnvelopeReply,
    },
    person_link_rpc::{
        HarnessAccountKindWire, MachineOnboardingOp as Op, MachineOnboardingRefusal,
        MachineOnboardingReply as Reply, MachineOnboardingRpc,
        OnboardingCeremonyStateWire as State, OnboardingMethodWire as Method,
    },
};

pub(super) fn begin(links: &Links, method: Method) -> Result<Op> {
    Ok(Op::Begin {
        operation_id: uuid_key(links.serial()?).parse()?,
        machine_id: links.target.machine_id.clone(),
        harness: HarnessAccountKindWire::Codex,
        method,
        profile_label: "Conformance".to_owned().try_into()?,
        target_profile_id: None,
        expires_in_seconds: Some(10),
    })
}

fn status(
    request: &BeginMachineOnboarding,
    state: State,
    challenge: Option<&OnboardingChallengeWire>,
) -> Reply {
    Reply::Status {
        ceremony_id: request.ceremony_id.clone(),
        state,
        expires_at_ms: request.expires_at_ms,
        challenge: challenge.cloned().map(Box::new),
        last_error_code: None,
    }
}

async fn read_status(links: &mut Links, request: &BeginMachineOnboarding) -> Result<Reply> {
    links
        .owner::<MachineOnboardingRpc>(Op::ReadStatus {
            ceremony_id: request.ceremony_id.clone(),
        })
        .await
}

async fn start(links: &mut Links, method: Method) -> Result<BeginMachineOnboarding> {
    let mut forwarded = None;
    let reply = links
        .relay::<MachineOnboardingRpc>(begin(links, method)?, |call, target| {
            let MacCall::BeginMachineOnboarding(request) = call else {
                return Err("expected BeginMachineOnboarding".into());
            };
            assert_eq!(&request.target, target);
            assert_eq!(request.body.harness, HarnessAccountKindWire::Codex);
            assert_eq!(request.body.profile_label.as_str(), "Conformance");
            assert_eq!(request.body.method, method);
            assert_eq!(request.body.target_profile_id, None);
            forwarded = Some(request.body);
            Ok(MacCallReply::BeginMachineOnboarding(Envelope {
                target: request.target,
                body: BeginMachineOnboardingReply::Accepted {},
            }))
        })
        .await?;
    let request = forwarded.ok_or("begin did not reach machine")?;
    assert_eq!(reply, status(&request, State::PendingChallenge, None));
    Ok(request)
}

async fn report(
    links: &mut Links,
    request: &BeginMachineOnboarding,
    challenge: &OnboardingChallengeWire,
) -> Result<()> {
    let body = ReportMachineOnboardingChallenge {
        ceremony_id: request.ceremony_id.clone(),
        challenge: challenge.clone(),
    };
    assert_eq!(
        links
            .machine::<ReportMachineOnboardingChallengeRpc>(body)
            .await?,
        ReportMachineOnboardingChallengeReply::Accepted {}
    );
    assert_eq!(
        read_status(links, request).await?,
        status(request, State::ChallengeReady, Some(challenge))
    );
    Ok(())
}

async fn verify_erased(
    f: &impl HarnessAccountsFixture,
    links: &mut Links,
    request: &BeginMachineOnboarding,
    state: State,
) -> Result<()> {
    assert_eq!(
        read_status(links, request).await?,
        status(request, state, None)
    );
    assert_eq!(
        count(
            f,
            "SELECT count(*) FROM machine_onboarding_ceremonies WHERE challenge_json IS NOT NULL",
            false
        )
        .await?,
        0
    );
    Ok(())
}

pub(super) async fn relay_across_reopen(
    f: &mut impl HarnessAccountsFixture,
    mut links: Links,
    peer: &impl HandoffPeer,
) -> Result<(Links, ScanMaterial)> {
    let request = start(&mut links, Method::SetupToken).await?;
    let (challenge, envelope, material) = peer.sealed_challenge(&links.target, &request)?;
    assert_eq!(material.kem.len(), 1088);
    assert!(material.aead.len() >= 64);
    report(&mut links, &request, &challenge).await?;
    let mut links = links.reopen(f, 0xaa35).await?;
    links.advertise().await?;
    assert_eq!(
        read_status(&mut links, &request).await?,
        status(&request, State::ChallengeReady, Some(&challenge))
    );

    let ceremony_id = request.ceremony_id.clone();
    let submit = Op::SubmitEnvelope {
        operation_id: uuid_key(links.serial()?).parse()?,
        ceremony_id: ceremony_id.clone(),
        envelope: envelope.clone(),
    };
    let reply = links
        .relay::<MachineOnboardingRpc>(submit.clone(), |call, target| {
            let MacCall::SubmitMachineOnboardingEnvelope(relay) = call else {
                return Err("expected SubmitMachineOnboardingEnvelope".into());
            };
            assert_eq!(&relay.target, target);
            assert_eq!(relay.body.envelope, envelope);
            Ok(MacCallReply::SubmitMachineOnboardingEnvelope(Envelope {
                target: relay.target,
                body: SubmitMachineOnboardingEnvelopeReply::Accepted {},
            }))
        })
        .await?;
    assert_eq!(reply, status(&request, State::EnvelopeRelayed, None));
    assert_eq!(
        links.owner::<MachineOnboardingRpc>(submit).await?,
        Reply::Refused {
            reason: MachineOnboardingRefusal::CeremonyNotReady {}
        }
    );
    // Any second delivery would precede the pong on the same ordered link.
    heartbeat(&mut links.machine).await?;
    // A new Router run has no checking program. A late completion still wins.
    verify_erased(f, &mut links, &request, State::UnknownOutcome).await?;
    let settle = SettleMachineOnboardingCeremony {
        ceremony_id,
        outcome: OnboardingSettlementWire::Completed {
            profile_id: uuid_key(0xaa26).try_into()?,
        },
    };
    assert_eq!(
        links
            .machine::<SettleMachineOnboardingCeremonyRpc>(settle)
            .await?,
        SettleMachineOnboardingCeremonyReply::Accepted {}
    );
    verify_erased(f, &mut links, &request, State::Completed).await?;
    Box::pin(verify_late_outcomes(f, &mut links, peer)).await?;
    Ok((links, material))
}

pub(super) async fn device_code_erasure(
    f: &impl HarnessAccountsFixture,
    links: &mut Links,
    peer: &impl HandoffPeer,
) -> Result<()> {
    for cancel in [true, false] {
        let request = start(links, Method::DeviceCode).await?;
        let challenge = peer.device_challenge(&links.target, &request)?;
        report(links, &request, &challenge).await?;
        assert_eq!(count(f,"SELECT count(*) FROM machine_onboarding_ceremonies WHERE challenge_json IS NOT NULL",false).await?,1);
        if cancel {
            let op = Op::Cancel {
                operation_id: uuid_key(links.serial()?).parse()?,
                ceremony_id: request.ceremony_id.clone(),
            };
            let reply = links
                .relay::<MachineOnboardingRpc>(op, |call, target| {
                    let MacCall::CancelMachineOnboarding(relay) = call else {
                        return Err("expected CancelMachineOnboarding".into());
                    };
                    assert_eq!(&relay.target, target);
                    assert_eq!(relay.body.ceremony_id, request.ceremony_id);
                    Ok(MacCallReply::CancelMachineOnboarding(Envelope {
                        target: relay.target,
                        body: CancelMachineOnboardingReply::Accepted {},
                    }))
                })
                .await?;
            assert_eq!(reply, status(&request, State::Cancelled, None));
            verify_erased(f, links, &request, State::Cancelled).await?;
        } else {
            f.advance(9).await?;
            assert_eq!(
                read_status(links, &request).await?,
                status(&request, State::ChallengeReady, Some(&challenge))
            );
            f.advance(1).await?;
            verify_erased(f, links, &request, State::Expired).await?;
            complete_twice(links, &request).await?;
        }
    }
    Ok(())
}

async fn complete_twice(links: &mut Links, request: &BeginMachineOnboarding) -> Result<()> {
    for _ in 0..2 {
        assert_eq!(
            links
                .machine::<SettleMachineOnboardingCeremonyRpc>(SettleMachineOnboardingCeremony {
                    ceremony_id: request.ceremony_id.clone(),
                    outcome: OnboardingSettlementWire::Completed {
                        profile_id: uuid_key(0xaa28).try_into()?
                    }
                })
                .await?,
            SettleMachineOnboardingCeremonyReply::Accepted {}
        );
    }
    assert_eq!(
        read_status(links, request).await?,
        status(request, State::Completed, None)
    );
    Ok(())
}

async fn verify_late_outcomes(
    f: &impl HarnessAccountsFixture,
    links: &mut Links,
    peer: &impl HandoffPeer,
) -> Result<()> {
    let request = start(links, Method::SetupToken).await?;
    let (challenge, envelope, _) = peer.sealed_challenge(&links.target, &request)?;
    report(links, &request, &challenge).await?;
    f.advance(9).await?;
    let op = Op::SubmitEnvelope {
        operation_id: uuid_key(links.serial()?).parse()?,
        ceremony_id: request.ceremony_id.clone(),
        envelope,
    };
    let reply = links
        .relay::<MachineOnboardingRpc>(op, |call, _| {
            let MacCall::SubmitMachineOnboardingEnvelope(relay) = call else {
                return Err("expected a submitted envelope".into());
            };
            Ok(MacCallReply::SubmitMachineOnboardingEnvelope(Envelope {
                target: relay.target,
                body: SubmitMachineOnboardingEnvelopeReply::Accepted {},
            }))
        })
        .await?;
    assert_eq!(reply, status(&request, State::EnvelopeRelayed, None));
    f.advance(2).await?;
    verify_erased(f, links, &request, State::EnvelopeRelayed).await?;
    let op = Op::Cancel {
        operation_id: uuid_key(links.serial()?).parse()?,
        ceremony_id: request.ceremony_id.clone(),
    };
    let cancelled = links
        .relay::<MachineOnboardingRpc>(op, |call, _| {
            let MacCall::CancelMachineOnboarding(relay) = call else {
                return Err("cancel did not reach the checking Mac".into());
            };
            Ok(MacCallReply::CancelMachineOnboarding(Envelope {
                target: relay.target,
                body: CancelMachineOnboardingReply::Accepted {},
            }))
        })
        .await?;
    assert_eq!(cancelled, status(&request, State::Cancelled, None));
    complete_twice(links, &request).await
}
