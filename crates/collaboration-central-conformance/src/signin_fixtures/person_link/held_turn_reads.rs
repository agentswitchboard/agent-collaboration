//! A person-link read answers from its own reads; it never waits for the
//! organization turn. A person-link write still takes that turn and waits
//! behind one already held (`LUNA-651`).

use super::super::{NOW_SECONDS, Person, fresh_request_id};
use super::create_workspace::{create, expect_created};
use super::edge_host::{HeldCentralTurn, PersonLinkEdgeHost, install_owner_floors};
use super::workspace_edges::list_workspace_page;
use super::{dial, person_link_bearer};
use crate::ConformanceResult as Result;
use crate::fixture_link_reader::read_fixture_frame;
use central_link_protocol::{
    CentralCall, CentralCallReply, CentralLinkRpc, CorrelationId, DataFrame, FrameDirection,
    LinkFrame, TypedCallResult, decode_text, encode_text,
    owner_decision_rpc::{OwnerDecisionReply, OwnerDecisionRequest, RecordOwnerDecisionRpc},
    person_link_rpc::{
        FetchPersonInbox, FetchPersonInboxRpc, ListWorkspaceThreads, ListWorkspaceThreadsRpc,
    },
};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use futures_util::SinkExt;
use reqwest_websocket::{Message, WebSocket};
use serde_json::json;
use std::future::Future;

const VISIBLE_NAME: &str = "Workspace committed before the held turn";
const HELD_NAME: &str = "Workspace created inside the held turn";
const WAITING_NAME: &str = "Workspace created after the held turn";

/// The read answers before any caller waits for the held turn.
async fn answers_without_the_turn<Answer>(
    host: &impl PersonLinkEdgeHost,
    read: impl Future<Output = Result<Answer>>,
    what: &str,
) -> Result<Answer> {
    tokio::select! {
        biased;
        answer = read => answer,
        waiting = host.until_central_waiting(1) => {
            waiting?;
            Err(format!("{what} waited for the held organization turn").into())
        }
    }
}

/// A fixed UUIDv7-shaped identifier ending in `suffix`.
fn uuid_key(suffix: u32) -> String {
    format!("019f0000-0000-7000-8000-{suffix:012x}")
}

/// One Person call answered on its own correlation.
async fn person_call(
    socket: &mut WebSocket,
    request: CentralCall,
    key: u32,
    label: &'static str,
) -> Result<CentralCallReply> {
    let correlation: CorrelationId = uuid_key(key).parse()?;
    let frame = LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: correlation.clone(),
        request: Box::new(request),
    });
    socket
        .send(Message::Text(encode_text(
            &frame,
            FrameDirection::ToCentral,
        )?))
        .await?;
    let next = read_fixture_frame(socket, label)
        .await?
        .ok_or_else(|| format!("person socket closed before {label}"))??;
    let Message::Text(wire) = next else {
        return Err(format!("expected a text person reply for {label}, got {next:?}").into());
    };
    let LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result,
    }) = decode_text(&wire, FrameDirection::ToRouter)?
    else {
        return Err(format!("unexpected person reply wire for {label}: {wire}").into());
    };
    if correlation_id != correlation {
        return Err(format!("person correlation mismatch for {label}").into());
    }
    match *result {
        TypedCallResult::Answered { reply } => Ok(reply),
        TypedCallResult::Refused { reason } => {
            Err(format!("{label} was refused at the link: {reason:?}").into())
        }
    }
}

/// While the owner's create is held inside the organization turn, a second
/// link reads without waiting for that turn: the workspace list (the page as
/// committed before the held create), a Board thread list and inbox, and an
/// owner-decision read of a missing entry. A second create on that link then
/// waits for the turn and commits once the first is released.
pub async fn check_person_reads_answer_while_a_write_holds_the_turn(
    host: &impl PersonLinkEdgeHost,
) -> Result<()> {
    host.stamp_organization().await?;
    install_owner_floors(host).await?;
    let organization = host.organization();
    let organization_id: OrganizationId = organization.to_owned().try_into()?;
    let url = host.person_url(organization);
    let owner = Person::owner(organization, NOW_SECONDS)?;
    let witness = Person::witnessing_owner(organization, NOW_SECONDS)?;
    let mut writer = dial(
        host.public_client(),
        &url,
        &person_link_bearer(&owner, NOW_SECONDS, 100, 140)?,
    )
    .await?;
    let mut reader = dial(
        host.public_client(),
        &url,
        &person_link_bearer(&witness, NOW_SECONDS, 100, 140)?,
    )
    .await?;

    let visible_workspace = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(
            &mut writer,
            organization,
            &visible_workspace,
            VISIBLE_NAME,
            1,
        )
        .await?,
        &visible_workspace,
        VISIBLE_NAME,
    )?;

    let held_workspace = fresh_request_id(NOW_SECONDS)?;
    let waiting_workspace = fresh_request_id(NOW_SECONDS)?;
    let missing_entry = fresh_request_id(NOW_SECONDS)?;
    let mut held = host.hold_after_sign_in_sample().await?;
    let held_create = create(&mut writer, organization, &held_workspace, HELD_NAME, 2);
    let contended = async {
        held.until_held().await?;
        let reads = async {
            let page = answers_without_the_turn(
                host,
                list_workspace_page(&mut reader, organization, None, 100, 3),
                "a person-link workspace list",
            )
            .await?;
            let committed = json!({"workspaces":[{"workspace":{
                "workspaceId":visible_workspace,"name":VISIBLE_NAME,"description":"","state":"active",
            },"callerMembership":"activeManager"}],"next":null});
            if page != committed {
                return Err(format!(
                    "the list did not answer the committed page under the held turn: {page}"
                )
                .into());
            }

            let threads = ListWorkspaceThreadsRpc::request(Envelope {
                target: organization_id.clone(),
                body: ListWorkspaceThreads {
                    operation_id: uuid_key(0x0651_0001).parse()?,
                    workspace_id: visible_workspace.parse()?,
                    after: None,
                    limit: 10_u16.try_into()?,
                },
            });
            let threads = answers_without_the_turn(
                host,
                person_call(&mut reader, threads, 0x0651_0001, "a Board thread list"),
                "a person Board thread list",
            )
            .await?;
            if ListWorkspaceThreadsRpc::take_reply(threads).is_none() {
                return Err("the Board thread list answered another call".into());
            }

            let inbox = FetchPersonInboxRpc::request(Envelope {
                target: organization_id.clone(),
                body: FetchPersonInbox {
                    operation_id: uuid_key(0x0651_0002).parse()?,
                    workspace_id: None,
                    after: None,
                    limit: 10_u16.try_into()?,
                },
            });
            let inbox = answers_without_the_turn(
                host,
                person_call(&mut reader, inbox, 0x0651_0002, "a Board inbox"),
                "a person Board inbox",
            )
            .await?;
            if FetchPersonInboxRpc::take_reply(inbox).is_none() {
                return Err("the Board inbox answered another call".into());
            }

            let decision = RecordOwnerDecisionRpc::request(Envelope {
                target: organization_id.clone(),
                body: OwnerDecisionRequest::Read {
                    entry_id: missing_entry.parse()?,
                },
            });
            let decision = answers_without_the_turn(
                host,
                person_call(&mut reader, decision, 0x0651_0003, "an owner-decision read"),
                "an owner-decision read",
            )
            .await?;
            let decision = RecordOwnerDecisionRpc::take_reply(decision)
                .ok_or("the owner-decision read answered another call")?;
            if decision.body != (OwnerDecisionReply::NotFound {}) {
                return Err(format!(
                    "a missing owner decision did not read as notFound: {:?}",
                    decision.body
                )
                .into());
            }
            Ok(())
        }
        .await;
        if let Err(failure) = reads {
            held.release().await?;
            return Err(failure);
        }

        let waiting_create = create(
            &mut reader,
            organization,
            &waiting_workspace,
            WAITING_NAME,
            4,
        );
        tokio::pin!(waiting_create);
        tokio::select! {
            waiting = host.until_central_waiting(1) => waiting?,
            crossed = &mut waiting_create => {
                held.release().await?;
                return Err(format!(
                    "a second create crossed the held organization turn: {crossed:?}"
                )
                .into());
            }
        }
        held.release().await?;
        waiting_create.await
    };
    let (held_create, waiting_create) = tokio::join!(held_create, contended);
    expect_created(&held_create?, &held_workspace, HELD_NAME)?;
    expect_created(&waiting_create?, &waiting_workspace, WAITING_NAME)
}
