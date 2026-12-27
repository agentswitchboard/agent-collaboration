//! Use real enrollment, credential unsealing and the call lane. The peer controls each reply.
use super::*;
use crate::registration_fixture::{RegistrationFixture, parent};
use central_link_protocol::{
    CentralCall, CentralCallReply,
    session_remote_ops_rpc::{DeliverRemotePromptOutcome, DeliverRemotePromptOutcomeReply},
};
use fleet_rpc::Envelope;
use std::{cell::Cell, future::poll_fn, pin::pin, task::Poll};

async fn caller() -> (RegistrationFixture, ProviderSessionRegistration) {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    (fixture, registrar)
}

fn input(text: String) -> RemotePromptInput {
    RemotePromptInput {
        target: SessionRef {
            machine_id: "019f0000-0000-7000-8000-000000009981".parse().unwrap(),
            session_id: "worker".parse().unwrap(),
        },
        operation_id: "019f0000-0000-7000-8000-000000009982"
            .to_owned()
            .try_into()
            .unwrap(),
        text: text.try_into().unwrap(),
        effort: None,
        delivery: MessageDelivery::Auto,
    }
}

#[tokio::test]
async fn an_accepted_prompt_catches_up_once_per_new_connection_and_never_polls() {
    let (mut fixture, registrar) = caller().await;
    let prompt = input("follow up".to_owned());
    let operation_id: SessionOperationId = prompt.operation_id.as_str().parse().unwrap();
    let target = prompt.target.clone();
    let session = parent();
    let mut pending =
        pin!(registrar.prompt_remote_session(&session, prompt, Duration::from_secs(300)));
    let sent = Cell::new(0);
    for attempt in 1..=3 {
        if attempt != 1 {
            fixture.disconnect();
            fixture.connect();
        }
        let accepted = tokio::sync::Notify::new();
        let reply = |call: &CentralCall| {
            let CentralCall::PromptRemoteSession(request) = call else {
                panic!("only a prompt may be sent")
            };
            assert_eq!(request.body.operation_id, operation_id);
            assert_eq!(request.body.target_session_id, target.session_id);
            sent.set(sent.get() + 1);
            accepted.notify_one();
            CentralCallReply::PromptRemoteSession(Envelope {
                target: request.target.clone(),
                body: Submission::Accepted {
                    operation_id: operation_id.clone(),
                },
            })
        };
        tokio::select! {
            biased;
            ()=accepted.notified()=>{},
            result=fixture.drive(&mut pending,reply)=>panic!("early settlement: {result:?}")
        }
        let mut wait = pin!(fixture.drive(&mut pending, reply));
        assert!(
            poll_fn(|cx| Poll::Ready(wait.as_mut().poll(cx)))
                .await
                .is_pending()
        );
        fixture.clock.advance(Duration::from_secs(35)).unwrap();
        assert!(
            poll_fn(|cx| Poll::Ready(wait.as_mut().poll(cx)))
                .await
                .is_pending()
        );
        assert_eq!(sent.get(), attempt);
    }
    let pushed = registrar
        .prompt_waiters
        .lock()
        .await
        .deliver(DeliverRemotePromptOutcome {
            operation_id,
            target,
            outcome: Outcome::Steered {
                turn_approver: Some("active".into()),
            },
        });
    assert_eq!(pushed, DeliverRemotePromptOutcomeReply::Delivered {});
    assert!(
        matches!(pending.await,Ok(RemotePromptResult::RemoteSteered{turn_approver:Some(actor),..}) if actor=="active")
    );
}

#[tokio::test]
async fn a_missing_stage_reuploads_exactly_once_and_never_changes_the_prompt() {
    let (fixture, registrar) = caller().await;
    let text = format!(
        "{}🦁{}",
        "a".repeat(REMOTE_PROMPT_PART_MAX_BYTES - 1),
        "x".repeat(150_000)
    );
    let mut staged = String::new();
    let mut submissions = 0;
    let outcome = fixture
        .drive(
            registrar.prompt_remote_session(
                &parent(),
                input(text.clone()),
                Duration::from_secs(300),
            ),
            |call| match call {
                CentralCall::StageRemotePromptPart(request) => {
                    assert_eq!(request.body.offset as usize, staged.len());
                    assert_eq!(request.body.sha512, digest(&text));
                    staged.push_str(request.body.chunk.as_str());
                    CentralCallReply::StageRemotePromptPart(Envelope {
                        target: request.target.clone(),
                        body: StagePromptPartReply::Staged {},
                    })
                }
                CentralCall::PromptRemoteSession(request) => {
                    assert_eq!(staged, text);
                    staged.clear();
                    submissions += 1;
                    assert!(submissions <= 2);
                    CentralCallReply::PromptRemoteSession(Envelope {
                        target: request.target.clone(),
                        body: Submission::Refused {
                            reason: Refusal::StagedPromptMissing {},
                        },
                    })
                }
                _ => panic!("unexpected call"),
            },
        )
        .await;
    assert_eq!(submissions, 2);
    assert!(matches!(
        outcome,
        Err(Error::PromptRefused {
            reason: Refusal::StagedPromptMissing {}
        })
    ));
}
