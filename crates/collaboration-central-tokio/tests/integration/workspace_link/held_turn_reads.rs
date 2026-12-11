//! Machine-link and organization reads answer while the test holds the
//! organization turn (`LUNA-651`): each is one read of the owning store and
//! never waits for that turn.
use super::fixture::{
    Fixture, INSTALLATION, receive, receive_welcome_after_backlog, send, start_fixture,
};
use central_link_protocol::LinkFrame;
use collaboration_central_conformance::{ConformanceResult as Result, signin_fixtures as signed};
use fleet_contracts::ReadOrganizationStatementDigest;
use std::future::Future;
use workspace_ids::SessionRef;

/// No caller waits for the held turn before `read` answers.
async fn answers_without_the_turn<Answer>(
    read: impl Future<Output = Answer>,
    fixture: &Fixture,
    what: &str,
) -> Result<Answer> {
    let runtime = fixture
        .host
        .central(&signed::ORGANIZATION.to_owned().try_into()?)
        .await?;
    let execution = runtime.runtime();
    tokio::select! {
        biased;
        answer = read => Ok(answer),
        () = execution.until_admission_waiting(1) => {
            Err(format!("{what} waited for the held organization turn as an admission").into())
        }
        () = execution.until_central_waiting(1) => {
            Err(format!("{what} waited for the held organization turn").into())
        }
    }
}

#[tokio::test]
async fn heartbeat_digest_and_queue_reads_answer_while_the_turn_is_held() -> Result<()> {
    let fixture = start_fixture().await?;
    let result = async {
        let mut socket = fixture.connect().await?;
        receive_welcome_after_backlog(&mut socket).await?;
        let runtime = fixture
            .host
            .central(&signed::ORGANIZATION.to_owned().try_into()?)
            .await?;
        let held = runtime.runtime().take_central_turn().await;

        // A heartbeat restores the link's live authority before its Pong.
        send(&mut socket, &LinkFrame::Ping).await?;
        let pong =
            answers_without_the_turn(receive(&mut socket), &fixture, "a heartbeat").await??;
        if pong != LinkFrame::Pong {
            return Err(format!("expected Pong under the held turn: {pong:?}").into());
        }

        let digest = answers_without_the_turn(
            runtime.read_statement_digest(&ReadOrganizationStatementDigest {
                organization_id: signed::ORGANIZATION.to_owned().try_into()?,
            }),
            &fixture,
            "a statement digest read",
        )
        .await?;
        if let Err(failure) = digest {
            return Err(format!("the digest read failed under the held turn: {failure:?}").into());
        }

        let session = SessionRef {
            machine_id: INSTALLATION.to_owned().try_into()?,
            session_id: "held-turn-queue-read".to_owned().try_into()?,
        };
        let queue = answers_without_the_turn(
            runtime.queued_for_session(&session),
            &fixture,
            "a session queue read",
        )
        .await??;
        drop(held);
        if !queue.messages.is_empty() {
            return Err(format!("expected an empty queue: {queue:?}").into());
        }
        Ok(())
    }
    .await;
    fixture.close().await?;
    result
}
