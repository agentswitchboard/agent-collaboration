//! A second key can predate the owner staging cap. Exercise both activation orders.
use super::super::organization_reads::call_reply;
use super::{
    FIRST_MACHINE, FeedSocket, IssueMachineCapabilityTicket,
    IssueMachineCapabilityTicketRefusal as Refusal, IssueMachineCapabilityTicketResult as Answer,
    LinkRoute, NOW_SECONDS, TicketAuthorityHost, correlation,
    genesis::request,
    issued,
    owner_keys::{CALL, call, setup, socket, write},
};
use crate::ConformanceResult as Result;
use serde_json::json;
use std::time::Duration;

const STATE: &str = "SELECT json_array(status,genesis_kid) FROM ticket_signing_genesis_state";
const ACTIVE: &str = "SELECT json_array(id) FROM ticket_signing_keys WHERE lifecycle='active'";
pub enum ActivationOrder {
    OwnerFirst,
    GenesisFirst,
    Concurrent,
}

// Complete both authenticated upgrades before racing the two RPCs.
async fn contenders(
    host: &impl TicketAuthorityHost,
    t: i64,
) -> Result<(reqwest_websocket::WebSocket, FeedSocket)> {
    let owner = socket(host, t, "passkey", 0, true, LinkRoute::Web, false).await?;
    let member = FeedSocket::new(socket(host, t, "", 0, false, LinkRoute::Cli, false).await?);
    Ok((owner, member))
}

pub async fn activation(host: &impl TicketAuthorityHost, order: ActivationOrder) -> Result<()> {
    setup(host).await?;
    let machine = FIRST_MACHINE.parse()?;
    let state = host.rows(STATE).await?;
    let initial = state
        .first()
        .and_then(|row| row.get(1)?.as_str())
        .ok_or("expected genesis")?;
    let other = host.stage_ticket_signing_key().await?;
    host.advance(Duration::from_secs(600)).await?;
    let t = NOW_SECONDS + 600;
    let (mut web, mut member) = contenders(host, t).await?;
    let owner = call_reply(
        &mut web,
        1,
        host.organization(),
        CALL,
        write(t, "activate", Some(&other))?,
    );
    let serial = correlation(2)?;
    let issue = member.issue(
        host.organization(),
        &serial,
        IssueMachineCapabilityTicket {
            machine_id: FIRST_MACHINE.parse()?,
            workspace_ids: None,
        },
    );
    let (answer, first) = match order {
        ActivationOrder::OwnerFirst => (owner.await?, issued(issue.await?)?),
        ActivationOrder::GenesisFirst => {
            let ticket = issued(issue.await?)?;
            (owner.await?, ticket)
        }
        ActivationOrder::Concurrent => {
            let (answer, ticket) = tokio::try_join!(owner, issue)?;
            (answer, issued(ticket)?)
        }
    };
    assert_eq!(
        answer.pointer("/result").ok_or("missing /result")?,
        "activated"
    );
    assert_eq!(host.rows(ACTIVE).await?, [json!([other])]);
    if answer
        .pointer("/gracedPreviousKid")
        .ok_or("missing /gracedPreviousKid")?
        == initial
    {
        assert!(!matches!(order, ActivationOrder::OwnerFirst));
        assert_eq!(host.rows(STATE).await?, [json!(["activated", initial])]);
        assert_eq!(
            host.rows("SELECT json_array(id) FROM ticket_signing_keys WHERE lifecycle='grace'")
                .await?,
            [json!([initial])]
        );
        assert!(first.kid.as_str() == initial || first.kid.as_str() == other);
    } else {
        assert!(!matches!(order, ActivationOrder::GenesisFirst));
        assert_eq!(
            answer
                .pointer("/gracedPreviousKid")
                .ok_or("missing /gracedPreviousKid")?,
            &json!(null)
        );
        assert_eq!(first.kid.as_str(), other);
        assert!(host.rows(STATE).await?.is_empty());
    }
    assert_eq!(
        issued(request(host, &machine, t).await?)?.kid.as_str(),
        other
    );
    assert_eq!(
        call(host, t, 0, write(t, "revoke", Some(&other))?)
            .await?
            .pointer("/result")
            .ok_or("missing /result")?,
        "revoked"
    );
    assert!(matches!(
        request(host, &machine, t).await?,
        Answer::Refused {
            reason: Refusal::IssuanceUnavailable {}
        }
    ));
    assert!(host.rows(ACTIVE).await?.is_empty());
    Ok(())
}

pub async fn pending_stage(host: &impl TicketAuthorityHost) -> Result<()> {
    setup(host).await?;
    let (mut web, mut member) = contenders(host, NOW_SECONDS).await?;
    let serial = correlation(2)?;
    let operation = write(NOW_SECONDS, "stage", None)?;
    let issue_request = IssueMachineCapabilityTicket {
        machine_id: FIRST_MACHINE.parse()?,
        workspace_ids: None,
    };
    let (answer, issue) = tokio::try_join!(
        call_reply(&mut web, 1, host.organization(), CALL, operation),
        member.issue(host.organization(), &serial, issue_request)
    )?;
    assert!(matches!(
        issue,
        Answer::Refused {
            reason: Refusal::IssuanceUnavailable {}
        }
    ));
    let stage = host
        .rows("SELECT json_array(id,lifecycle) FROM ticket_signing_keys")
        .await?;
    assert_eq!(stage.len(), 1);
    let stage = stage.first().ok_or("missing stage")?;
    let id = stage.get(0).ok_or("missing id")?;
    assert_eq!(stage.get(1).ok_or("missing lifecycle")?, "staged");
    if answer.pointer("/result").ok_or("missing /result")? == "staged" {
        assert_eq!(answer.pointer("/key/kid").ok_or("missing kid")?, id);
        assert!(host.rows(STATE).await?.is_empty());
    } else {
        assert_eq!(
            answer.pointer("/reason").ok_or("missing /reason")?,
            &json!({"kind":"stagedKeyAlreadyExists","kid":id})
        );
        assert_eq!(host.rows(STATE).await?, [json!(["staged", id])]);
    }
    assert_eq!(host.rows("SELECT json_array(event_kind) FROM central_revocation_log WHERE event_kind='ticket_key_staged'").await?.len(),1);
    Ok(())
}
