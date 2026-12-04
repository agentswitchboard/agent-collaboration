//! Real socket checks for Central's provider approvals and questions.
use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{
        ApprovalLinkFixture, answer_ending, central_call, heartbeat, next_ending, observe_received,
        raise, read_request, register_run, renew, require_owed, require_receipt, stop,
        stop_request,
    },
    session_link_scenarios::{SESSION_WORKSPACE, answer, call, end},
};
use approval_request_protocol::{
    ApprovalOffer, CancelReason, DeliverEndingReply, Description, Ending, Label, OfferedOption,
    OfferedOptionId, OfferedOptions, OptionEffect, OptionLifetime, ProviderHolder, QuestionField,
    QuestionFieldId, QuestionFields, QuestionOffer, Raise, RaiseReply, RegisterRunReply,
    StopReceiptEnding, StopReply, Title,
};
use central_link_protocol::{
    LinkCallRefusal, TypedCallResult,
    approval_rpc::{ApprovalHolderTarget, RaiseApprovalRpc},
    session_lifecycle_rpc::{EndFleetSessionRpc, RegisterFleetSessionRpc},
};
use central_storage::{SqlValue, Statement};
use fleet_identity_protocol::{
    EndFleetSessionReply, OrganizationId, PresentedSessionSecret, RegisterFleetSession,
    RegisterFleetSessionReply, RegisterMode, SessionCreator, SessionKind, SessionSecret,
};
use reqwest_websocket::WebSocket;
use workspace_ids::CentralSessionId;

#[derive(Clone, Copy)]
pub enum ProviderAsk {
    Approval,
    Question,
}

pub async fn provider_session_end_and_refusals(fixture: &impl ApprovalLinkFixture) -> Result<()> {
    let target = fixture.target()?;
    let organization = &target.organization_id;
    let mut socket = fixture.connect().await?;
    assert_eq!(
        register_run(&mut socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let (parent, parent_secret) = create_bound(&mut socket, organization, 1, None).await?;
    let (delegate, _) =
        create_bound(&mut socket, organization, 2, Some((&parent, parent_secret))).await?;
    let stopped = [
        provider_raise(&target, &parent, 3, ProviderAsk::Approval)?,
        provider_raise(&target, &parent, 8, ProviderAsk::Question)?,
    ];
    let question = provider_raise(&target, &delegate, 4, ProviderAsk::Question)?;
    let waiting = provider_raise(&target, &delegate, 5, ProviderAsk::Approval)?;
    for request in stopped.iter().chain([&question, &waiting]) {
        require_receipt(raise(&mut socket, organization, request.clone()).await?)?;
        if request.requesting_session() == Some(&delegate) {
            crate::parent_approval_scenarios::acknowledge_notice(
                &mut socket,
                &target,
                &parent,
                request.request_id(),
                approval_request_protocol::ApprovalNoticeReply::Received {},
            )
            .await?;
        }
        assert_eq!(
            read_request(fixture, request).await?,
            [text("waiting"), SqlValue::Null]
        );
        assert_provider_provenance(fixture, &target, request).await?;
    }

    for request in &stopped {
        let actual = stop(&mut socket, organization, stop_request(request)?).await?;
        assert!(matches!(
            actual,
            TypedCallResult::Answered {
                reply: StopReply::Stands {
                    ending: StopReceiptEnding::Cancelled { .. }
                }
            }
        ));
        assert_eq!(
            read_request(fixture, request).await?,
            [text("ended"), text("closed_without_receipt")]
        );
    }
    heartbeat(&mut socket).await?;

    for request in [&question, &waiting] {
        let routes = fixture.read(Statement {
            sql: "SELECT d.destination_kind,d.session_machine_id,d.session_enrollment_id,d.session_id FROM approval_request_destinations d JOIN approval_lifecycle_requests r ON r.approval_row_id=d.approval_row_id WHERE r.request_id=? ORDER BY d.destination_kind",
            args: vec![text(request.request_id().as_str())],
        }).await?;
        assert_eq!(
            routes.rows,
            [vec![
                text("parent_session"),
                text(target.machine_id.as_str()),
                text(target.enrollment_id.as_str()),
                text(parent.as_str()),
            ]]
        );
    }
    let result = answer::<EndFleetSessionRpc>(
        call::<EndFleetSessionRpc>(&mut socket, organization, end(delegate.clone())).await?,
        organization,
    )?;
    assert!(matches!(result, EndFleetSessionReply::Settled { .. }));
    for offered_request in [&question, &waiting] {
        require_owed(fixture, offered_request).await?;
    }
    let mut remaining = vec![&question, &waiting];
    for _ in 0..2 {
        let (correlation, offered) = next_ending(&mut socket, &target).await?;
        let index = remaining
            .iter()
            .position(|request| request.request_id() == offered.request_id())
            .ok_or("session end offered the wrong approval")?;
        let request = remaining.remove(index);
        assert_eq!(offered.contents_digest(), &request.contents_digest()?);
        assert_eq!(
            offered.into_ending(),
            Ending::Cancelled {
                reason: CancelReason::SessionEnded {}
            }
        );
        answer_ending(
            &mut socket,
            target.clone(),
            correlation,
            DeliverEndingReply::Received {},
        )
        .await?;
        observe_received(fixture, request).await?;
    }
    let after_end = provider_raise(&target, &delegate, 6, ProviderAsk::Question)?;
    assert_eq!(
        raise(&mut socket, organization, after_end.clone()).await?,
        RaiseReply::SessionEnded {}
    );
    let row = fixture
        .read(Statement {
            sql: "SELECT request_id FROM approval_lifecycle_requests WHERE request_id=?",
            args: vec![text(after_end.request_id().as_str())],
        })
        .await?;
    assert!(row.rows.is_empty());

    check_corrupt_provider_provenance(fixture, &target, &mut socket, &stopped[0]).await?;
    Ok(())
}

async fn check_corrupt_provider_provenance(
    fixture: &impl ApprovalLinkFixture,
    target: &ApprovalHolderTarget,
    socket: &mut WebSocket,
    request: &Raise,
) -> Result<()> {
    // A valid directory ID from another workspace is still corrupt provenance.
    const WRONG_WORKSPACE: &str = "019f0000-0000-7000-8000-00000000c5f1";
    fixture
        .fixture_write(Statement {
            sql: "INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) VALUES (?1,'Wrong provenance workspace','active',?2,?2)",
            args: vec![text(WRONG_WORKSPACE), text("2030-03-17T17:46:40.000Z")],
        })
        .await?;
    let request_id = text(request.request_id().as_str());
    for (workspace, origin, machine) in [
        (
            WRONG_WORKSPACE,
            "machine_session",
            text(target.machine_id.as_str()),
        ),
        (
            SESSION_WORKSPACE,
            "switchboard_bot",
            text(target.machine_id.as_str()),
        ),
        (SESSION_WORKSPACE, "machine_session", SqlValue::Null),
        (
            SESSION_WORKSPACE,
            "machine_session",
            text("invalid-machine-id"),
        ),
    ] {
        fixture
            .fixture_write(Statement {
                sql: "UPDATE approval_requests SET workspace_id=?1, origin_kind=?2, machine_id=?3 WHERE approval_row_id=(SELECT approval_row_id FROM approval_lifecycle_requests WHERE request_id=?4)",
                args: vec![text(workspace), text(origin), machine, request_id.clone()],
            })
            .await?;
        assert_corrupt_provider_replay(fixture, target, socket, request).await?;
    }
    fixture.fixture_write(Statement {
        sql: "DELETE FROM approval_requests WHERE approval_row_id=(SELECT approval_row_id FROM approval_lifecycle_requests WHERE request_id=?1)",
        args: vec![request_id],
    }).await?;
    assert_corrupt_provider_replay(fixture, target, socket, request).await?;
    Ok(())
}

async fn assert_corrupt_provider_replay(
    fixture: &impl ApprovalLinkFixture,
    target: &ApprovalHolderTarget,
    socket: &mut WebSocket,
    request: &Raise,
) -> Result<()> {
    assert_eq!(
        central_call::<RaiseApprovalRpc>(socket, &target.organization_id, request.clone()).await?,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::CentralFault
        }
    );
    assert_eq!(
        read_request(fixture, request).await?,
        [text("ended"), text("closed_without_receipt")]
    );
    Ok(())
}

async fn assert_provider_provenance(
    fixture: &impl ApprovalLinkFixture,
    target: &ApprovalHolderTarget,
    request: &Raise,
) -> Result<()> {
    let provenance = fixture
        .read(Statement {
            sql: "SELECT provenance.workspace_id, provenance.origin_kind, provenance.machine_id FROM approval_requests provenance JOIN approval_lifecycle_requests lifecycle USING (approval_row_id) WHERE lifecycle.request_id=?1",
            args: vec![text(request.request_id().as_str())],
        })
        .await?;
    assert_eq!(
        provenance.rows,
        [vec![
            text(SESSION_WORKSPACE),
            text("machine_session"),
            text(target.machine_id.as_str())
        ]]
    );
    Ok(())
}

pub async fn provider_deadline(
    fixture: &impl ApprovalLinkFixture,
    ask: ProviderAsk,
    trigger: ProviderExpiryTrigger,
) -> Result<()> {
    let target = fixture.target()?;
    let organization = &target.organization_id;
    let mut socket = fixture.connect().await?;
    assert_eq!(
        register_run(&mut socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let (session, _) = create_bound(&mut socket, organization, 1, None).await?;
    let request = provider_raise(&target, &session, 7, ask)?;
    let receipt = require_receipt(raise(&mut socket, organization, request.clone()).await?)?;
    for _ in 0..7 {
        fixture.advance(500).await?;
        renew(&mut socket, fixture.refresh().await?).await?;
    }
    let start = fixture.now_seconds();
    let deadline = receipt.window.deadline().timestamp();
    let mark = deadline + (-deadline).rem_euclid(300);
    if deadline + 1 >= mark {
        return Err("fixture must have time between deadline and alarm mark".into());
    }
    fixture
        .advance(u64::try_from(deadline + 1 - start)?)
        .await?;
    assert_eq!(
        read_request(fixture, &request).await?,
        [text("waiting"), SqlValue::Null]
    );
    heartbeat(&mut socket).await?;
    match trigger {
        ProviderExpiryTrigger::Stop => {
            assert_eq!(
                stop(&mut socket, organization, stop_request(&request)?).await?,
                TypedCallResult::Answered {
                    reply: StopReply::Stands {
                        ending: StopReceiptEnding::TimedOut {}
                    }
                }
            );
            assert_eq!(
                read_request(fixture, &request).await?,
                [text("ended"), text("closed_without_receipt")]
            );
            heartbeat(&mut socket).await?;
        }
        ProviderExpiryTrigger::Engine | ProviderExpiryTrigger::Registration => {
            if matches!(trigger, ProviderExpiryTrigger::Engine) {
                fixture
                    .advance(u64::try_from(mark - fixture.now_seconds())?)
                    .await?;
                fixture.observe_due_alarm().await?;
            } else {
                socket = fixture.connect().await?;
                assert_eq!(
                    register_run(&mut socket, organization, &target.router_run).await?,
                    RegisterRunReply::Registered {}
                );
            }
            let (correlation, offered) = next_ending(&mut socket, &target).await?;
            assert_eq!(offered.request_id(), request.request_id());
            assert_eq!(offered.contents_digest(), &request.contents_digest()?);
            assert_eq!(offered.into_ending(), Ending::TimedOut {});
            answer_ending(
                &mut socket,
                target,
                correlation,
                DeliverEndingReply::Received {},
            )
            .await?;
            observe_received(fixture, &request).await?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub enum ProviderExpiryTrigger {
    Stop,
    Engine,
    Registration,
}

/// Registers a session on the socket's machine in [`SESSION_WORKSPACE`]: an
/// ordinary one, or a delegate asked for by `parent` with its secret.
pub async fn create_bound(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    ordinal: u16,
    parent: Option<(&CentralSessionId, SessionSecret)>,
) -> Result<(CentralSessionId, SessionSecret)> {
    let (creator, session_kind, workspace_id) = match parent {
        Some((session_id, secret)) => (
            SessionCreator::Session {
                session_id: session_id.clone(),
                presented: PresentedSessionSecret::Secret { secret },
            },
            SessionKind::Delegate {
                parent: session_id.clone(),
            },
            None,
        ),
        None => (
            SessionCreator::RouterOperator {},
            SessionKind::Ordinary {},
            Some(SESSION_WORKSPACE.parse()?),
        ),
    };
    let agent_session_id = format!("approval-provider-{ordinal}");
    let registered = call::<RegisterFleetSessionRpc>(
        socket,
        organization,
        RegisterFleetSession {
            agent_session_id: agent_session_id.parse()?,
            workspace_id,
            agent_program: fleet_identity_protocol::HarnessKind::Codex,
            session_kind,
            creator,
            mode: RegisterMode::Initial {},
        },
    )
    .await?;
    match answer::<RegisterFleetSessionRpc>(registered, organization)? {
        RegisterFleetSessionReply::Registered {
            central_session_id,
            address,
            secret,
        } if address.session_id.as_str() == agent_session_id => Ok((central_session_id, secret)),
        other => Err(format!("provider's Central session was not registered: {other:?}").into()),
    }
}

pub fn provider_raise(
    target: &ApprovalHolderTarget,
    session: &CentralSessionId,
    ordinal: u16,
    ask: ProviderAsk,
) -> Result<Raise> {
    let request_id = fixture_id(ordinal).parse()?;
    let holder = ProviderHolder {
        session_id: session.clone(),
        router_run: target.router_run.clone(),
    };
    match ask {
        ProviderAsk::Approval => Ok(Raise::ProviderApproval {
            request_id,
            holder,
            offer: ApprovalOffer {
                title: Title::new("Approve the provider request")?,
                description: None,
                subject: None,
                options: OfferedOptions::new(vec![OfferedOption {
                    id: OfferedOptionId::new(1)?,
                    label: Label::new("Allow")?,
                    effect: OptionEffect::Allow,
                    lasts: OptionLifetime::ThisRequest {},
                }])?,
            },
        }),
        ProviderAsk::Question => Ok(Raise::ProviderQuestion {
            request_id,
            holder,
            offer: QuestionOffer {
                prompt: Description::new("Continue the provider request?")?,
                fields: QuestionFields::new(vec![QuestionField::Boolean {
                    field_id: QuestionFieldId::new(1)?,
                    label: Label::new("Continue")?,
                    description: None,
                    required: true,
                }])?,
            },
        }),
    }
}

fn fixture_id(ordinal: u16) -> String {
    format!("019f0000-0000-7000-8000-000000006{ordinal:03x}")
}

fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.to_owned())
}

pub async fn same_socket_renewal_keeps_delivery(
    fixture: &impl ApprovalLinkFixture,
    timing: RenewalDuringDelivery,
) -> Result<()> {
    use approval_request_protocol::{DecidedBy, ProviderAnswer};
    let target = fixture.target()?;
    let organization = &target.organization_id;
    let mut socket = fixture.connect().await?;
    assert_eq!(
        register_run(&mut socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let (session, _) = create_bound(&mut socket, organization, 1, None).await?;
    let request = provider_raise(&target, &session, 7, ProviderAsk::Approval)?;
    require_receipt(raise(&mut socket, organization, request.clone()).await?)?;

    fixture.advance(598).await?;
    if matches!(timing, RenewalDuringDelivery::BeforeWrite) {
        fixture.hold_delivery_before_write().await?;
    }
    fixture
        .decide_provider_approval(request.request_id())
        .await?;
    if matches!(timing, RenewalDuringDelivery::BeforeWrite) {
        fixture.wait_delivery_before_write().await?;
        renew(&mut socket, fixture.refresh().await?).await?;
        fixture.advance(3).await?;
        fixture.release_delivery_before_write().await?;
    }
    let (correlation, offered) = next_ending(&mut socket, &target).await?;
    assert_eq!(offered.request_id(), request.request_id());
    assert_eq!(offered.contents_digest(), &request.contents_digest()?);
    assert_eq!(
        offered.into_ending(),
        Ending::Decided {
            answer: ProviderAnswer::Approval {
                option_id: OfferedOptionId::new(1)?
            },
            by: DecidedBy::Person {
                person_id: crate::approval_link_scenarios::FIXTURE_DECIDER.parse()?
            },
        }
    );
    if matches!(timing, RenewalDuringDelivery::BeforeAnswer) {
        renew(&mut socket, fixture.refresh().await?).await?;
        fixture.advance(3).await?;
    }
    answer_ending(
        &mut socket,
        target,
        correlation,
        DeliverEndingReply::Received {},
    )
    .await?;
    observe_received(fixture, &request).await
}

#[derive(Clone, Copy)]
pub enum RenewalDuringDelivery {
    BeforeWrite,
    BeforeAnswer,
}
