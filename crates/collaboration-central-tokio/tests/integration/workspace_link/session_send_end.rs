use super::{DataFrame, INSTALLATION, LinkFrame, Result, connect, receive, signed_clock};
use central_link_protocol::{
    CentralLinkRpc, TypedCallResult, session_lifecycle_rpc::EndFleetSessionRpc,
};
use central_storage::BatchOutcome;
use collaboration_central_conformance::{
    session_link_scenarios::session_workspace_allowance_batch,
    session_send_end_scenario::{
        EndingSession, RaceFence, RaceSessionSocket, SendEndOrder, check_send_end_order,
        check_sender_end_through_owner,
    },
};
use collaboration_central_core::{TypedCallCarrier, TypedCentralCallDispatch};
use collaboration_central_tokio::test_support::start_session_link_fixture;
use fleet_identity_protocol::{
    EndFleetSession, EndFleetSessionReply, EndSessionTarget, RouterEndCause,
};
use fleet_rpc::Envelope;
use fleet_runtime::PausePoint;
use reqwest_websocket::RequestBuilderExt;
use workspace_ids::SessionRef;

const RECIPIENT_MACHINE: &str = "019f0000-0000-7000-8000-00000000e981";

#[tokio::test]
async fn tokio_orders_recipient_end_races_and_same_stream_sender_lifetime() -> Result<()> {
    check_orders(false).await
}

#[tokio::test]
async fn tokio_races_live_send_against_the_central_owned_sender_end() -> Result<()> {
    check_orders(true).await
}

async fn check_orders(end_through_owner: bool) -> Result<()> {
    let cases: &[_] = if end_through_owner {
        &[
            (
                SendEndOrder::SendFirst,
                EndingSession::Sender,
                PausePoint::BeforeSessionTransaction,
                "send-before-central-end",
            ),
            (
                SendEndOrder::EndFirst,
                EndingSession::Sender,
                PausePoint::BeforeCentralMailApplying,
                "central-end-before-send",
            ),
        ]
    } else {
        &[
            (
                SendEndOrder::SendFirst,
                EndingSession::Recipient,
                PausePoint::BeforeSessionTransaction,
                "send-first",
            ),
            (
                SendEndOrder::EndFirst,
                EndingSession::Recipient,
                PausePoint::BeforeCentralMailApplying,
                "end-first",
            ),
            (
                SendEndOrder::SendFirst,
                EndingSession::Sender,
                PausePoint::BeforeSessionTransaction,
                "send-before-sender-end",
            ),
            (
                SendEndOrder::EndFirst,
                EndingSession::Sender,
                PausePoint::BeforeCentralMailApplying,
                "sender-end-before-send",
            ),
        ]
    };
    for &(order, ending, point, suffix) in cases {
        let fixture = start_session_link_fixture(signed_clock()?).await?;
        let observed: Result<()> = async {
            let owner = fixture.host.central(&fixture.organization_id).await?;
            let runtime = owner.runtime();
            let enrollment = fixture
                .approve_machine(RECIPIENT_MACHINE, "019f0000-0000-7000-8000-00000000e982")
                .await?;
            let token = fixture
                .grant_machine_token(RECIPIENT_MACHINE, &enrollment)
                .await?;
            assert!(matches!(
                runtime
                    .statement_host()
                    .run_batch(session_workspace_allowance_batch(RECIPIENT_MACHINE))
                    .await?,
                BatchOutcome::Applied { .. }
            ));
            let mut sender = connect(&fixture).await?;
            let mut recipient = fixture
                .client()?
                .get(fixture.url(fixture.organization_id.as_str()))
                .bearer_auth(token)
                .upgrade()
                .send()
                .await?
                .into_websocket()
                .await?;
            assert!(matches!(
                receive(&mut recipient).await?,
                LinkFrame::Data(DataFrame::Welcome { .. })
            ));
            let mut held: Option<fleet_runtime::HeldPause> = None;
            let sender_link = RaceSessionSocket {
                socket: &mut sender,
                address: SessionRef {
                    machine_id: INSTALLATION.parse()?,
                    session_id: format!("sender-{suffix}").parse()?,
                },
            };
            let recipient_link = RaceSessionSocket {
                socket: &mut recipient,
                address: SessionRef {
                    machine_id: RECIPIENT_MACHINE.parse()?,
                    session_id: format!("recipient-{suffix}").parse()?,
                },
            };
            let read = async |statement| runtime.statement_host().read(statement).await;
            let fence = async |phase| {
                match phase {
                    RaceFence::Arm => held = Some(runtime.pause_points().hold_central(point)),
                    RaceFence::Wait => {
                        held.as_mut()
                            .ok_or("unarmed race fixture")?
                            .until_held()
                            .await
                    }
                    RaceFence::Release => held.take().ok_or("unarmed race fixture")?.release(),
                }
                Ok(())
            };
            if end_through_owner {
                let enrollment = owner
                    .admit_machine_connection(&fixture.token)
                    .await?
                    .map_err(|_| "the owner fixture's signed machine enrollment was refused")?;
                let attachment = enrollment.attachment();
                check_sender_end_through_owner(
                    (order, runtime.now()?),
                    sender_link,
                    recipient_link,
                    &fixture.organization_id,
                    read,
                    fence,
                    async |proof| {
                        let call = EndFleetSessionRpc::request(Envelope {
                            target: fixture.organization_id.clone(),
                            body: EndFleetSession {
                                target: EndSessionTarget::CentralId {
                                    session_id: proof.central_session_id.clone(),
                                    attachment_generation:
                                        fleet_identity_protocol::AttachmentGeneration::INITIAL,
                                },
                                cause: RouterEndCause::EndedForGood {},
                            },
                        });
                        let reply = owner
                            .dispatch_typed_central_call(
                                &attachment,
                                Some(call),
                                TypedCallCarrier::Session {
                                    vocabulary: central_link_protocol::MacVocabulary::CURRENT,
                                },
                                || true,
                            )
                            .await?;
                        let TypedCentralCallDispatch::Reply(reply) = reply else {
                            return Err("the sole admitted carrier was unexpectedly retired".into());
                        };
                        let TypedCallResult::Answered { reply } = *reply.result else {
                            return Err("the Central lifecycle owner refused End".into());
                        };
                        let Some(reply) = EndFleetSessionRpc::take_reply(reply) else {
                            return Err(
                                "the Central lifecycle owner answered a different operation".into(),
                            );
                        };
                        if reply.target != fixture.organization_id
                            || !matches!(reply.body, EndFleetSessionReply::Settled { .. })
                        {
                            return Err(
                                "Central did not settle the bound sender in its organization"
                                    .into(),
                            );
                        }
                        Ok(())
                    },
                )
                .await?;
            } else {
                check_send_end_order(
                    (order, ending),
                    sender_link,
                    recipient_link,
                    &fixture.organization_id,
                    runtime.now()?,
                    read,
                    fence,
                )
                .await?;
            }

            Ok(())
        }
        .await;
        fixture.close().await?;
        observed.map_err(|err| -> Box<dyn std::error::Error + Send + Sync> {
            format!("{suffix}: {err}").into()
        })?;
    }
    Ok(())
}
