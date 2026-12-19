//! The same real stamp, subscriptions, person RPC and signature verifier on both hosts.
//! The host stamps once before entry and restores any unavailable custody dependency.
use super::{
    FIRST_MACHINE, FIRST_NAME, FeedBinding, FeedSocket,
    IssueMachineCapabilityTicketRefusal as Refusal, IssueMachineCapabilityTicketResult as Answer,
    LinkRoute, NOW_SECONDS, Person, TicketAuthorityHost, UNKNOWN_MACHINE, add_member_as_operator,
    create, dial, enroll, expect_created, expect_grants, fresh_request_id, install_member_floor,
    install_owner_floors, issue_machine_capability_ticket, issued, machine_token, manager, open,
    ready, verify_ticket_signature,
};
use crate::ConformanceResult as Result;
use central_link_protocol::ticket_authority_feed::AuthorityDelta;
use fleet_signin::ticket_authority::ticket_id_text;
use serde_json::json;
use std::time::Duration;
use workspace_capability_ticket::KeyState;
use workspace_ids::MachineId;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GenesisScenario {
    Initialized,
    RepairReplay,
    AuthorizedDemand,
    WithoutProvenance,
}

const STATE: &str = "SELECT json_array(id,singleton_slot,organization_id,status,genesis_kid)
    FROM ticket_signing_genesis_state";
const KEYS: &str =
    "SELECT json_array(id,lifecycle,lifecycle_generation,staged_at_ms,activated_at_ms)
    FROM ticket_signing_keys";
const EVENTS: &str = "SELECT json_array(event_kind) FROM central_revocation_log
    WHERE event_kind LIKE 'ticket_key_%' ORDER BY seq";

fn unavailable(result: Answer) -> Result<()> {
    if !matches!(
        result,
        Answer::Refused {
            reason: Refusal::IssuanceUnavailable {}
        }
    ) {
        return Err("expected IssuanceUnavailable".into());
    }
    Ok(())
}

pub(super) async fn request(
    host: &impl TicketAuthorityHost,
    machine: &MachineId,
    now: i64,
) -> Result<Answer> {
    let org = host.organization();
    issue_machine_capability_ticket(
        host.public_client(),
        &host.person_url(org),
        &Person::member(org, now)?,
        now,
        machine.clone(),
    )
    .await
}

async fn refuse_out_of_scope(host: &impl TicketAuthorityHost, now: i64) -> Result<()> {
    let before = host.rows(STATE).await?;
    if !matches!(
        request(host, &UNKNOWN_MACHINE.parse()?, now).await?,
        Answer::Refused {
            reason: Refusal::NoReadableWorkspace {}
        }
    ) || before != host.rows(STATE).await?
    {
        return Err("out-of-scope request was accepted or changed genesis".into());
    }
    Ok(())
}

/// No fixture key creation or manual wake. The hook can evict the object
/// with an open subscription before a recovery stage and before activation.
pub async fn check_ticket_genesis(
    host: &impl TicketAuthorityHost,
    scenario: GenesisScenario,
    before_change: impl AsyncFn() -> Result<()>,
) -> Result<()> {
    let org = host.organization();
    let pending = json!([org, "org", org, "pending_stage", null]);
    if scenario != GenesisScenario::Initialized
        && (host.rows(STATE).await? != [pending.clone()] || !host.rows(KEYS).await?.is_empty())
    {
        return Err("outage lost the stamp's pending intent".into());
    }
    if scenario == GenesisScenario::WithoutProvenance {
        host.execute("DELETE FROM ticket_signing_genesis_state", &[])
            .await?;
        host.stamp_organization().await?;
    }
    install_owner_floors(host).await?;
    install_member_floor(host).await?;
    let mut managing = open(host, &manager(org)?).await?;
    let workspace = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(&mut managing, org, &workspace, FIRST_NAME, 1).await?,
        &workspace,
        FIRST_NAME,
    )?;
    add_member_as_operator(&mut managing, org, &workspace, 2).await?;
    // Issue the ten-minute machine bearer after the key was staged so
    // it remains current at the exact activation boundary.
    host.advance(Duration::from_secs(2)).await?;
    let now = NOW_SECONDS + 2;
    let enrolled = enroll(host, FIRST_MACHINE, &[&workspace]).await?;
    let token = machine_token(
        org,
        FIRST_MACHINE,
        &enrolled.enrollment,
        now,
        enrolled.grant_expires_at,
    )?;
    let url = LinkRoute::Machine.sibling(&host.person_url(org))?;
    let mut router = FeedSocket::new(dial(host.public_client(), &url, &token).await?);
    let machine: MachineId = FIRST_MACHINE.parse()?;
    let sync = ready(router.subscribe(&machine).await?)?;
    let snapshot = router
        .feed(&sync)?
        .ready_table()
        .ok_or("feed unavailable")?
        .key_set()?;
    refuse_out_of_scope(host, now).await?;
    let (kid, staged_at) = match scenario {
        GenesisScenario::Initialized => {
            let key = snapshot
                .iter()
                .next()
                .ok_or("missing genesis key in initial snapshot")?;
            if snapshot.len() != 1 || key.state() != KeyState::Staged {
                return Err("expected one staged key at opening".into());
            }
            (
                ticket_id_text(key.kid().as_bytes()).ok_or("invalid kid")?,
                NOW_SECONDS,
            )
        }
        GenesisScenario::WithoutProvenance => {
            unavailable(request(host, &machine, now).await?)?;
            if !snapshot.is_empty()
                || !host.rows(STATE).await?.is_empty()
                || !host.rows(KEYS).await?.is_empty()
                || !host.rows(EVENTS).await?.is_empty()
            {
                return Err("provenance was fabricated on an existing organization".into());
            }
            return Ok(());
        }
        GenesisScenario::RepairReplay | GenesisScenario::AuthorizedDemand => {
            if !snapshot.is_empty() || host.rows(STATE).await? != [pending] {
                return Err("opening a feed staged a key".into());
            }
            before_change().await?;
            if scenario == GenesisScenario::RepairReplay {
                host.stamp_organization().await?;
            } else {
                unavailable(request(host, &machine, now).await?)?;
            }
            let AuthorityDelta::TicketKeyStaged { kid, .. } = router.next_push(&sync).await? else {
                return Err("missing live stage after recovery".into());
            };
            (kid.as_str().to_owned(), now)
        }
    };
    let staged = json!([org, "org", org, "staged", kid]);
    if host.rows(STATE).await? != [staged.clone()]
        || host.rows(KEYS).await? != [json!([kid, "staged", 1, staged_at * 1000, null])]
        || host.rows(EVENTS).await? != [json!(["ticket_key_staged"])]
    {
        return Err("staged key, provenance and event disagree".into());
    }
    let boundary = staged_at + 600;
    host.advance(Duration::from_secs((boundary - now - 1).try_into()?))
        .await?;
    unavailable(request(host, &machine, boundary - 1).await?)?;
    if host.rows(STATE).await? != [staged] {
        return Err("activated before ten minutes".into());
    }
    // Recovery staged after enrollment. A fresh daemon feed spans the
    // activation while the original ten-minute machine grant expires.
    let binding = if scenario == GenesisScenario::Initialized {
        FeedBinding::router(org, &machine)?
    } else {
        let person = Person::member(org, boundary - 1)?;
        let bearer = super::client_link_bearer(&person, LinkRoute::Cli, boundary - 1, 100, 140)?;
        router = FeedSocket::new(
            dial(
                host.public_client(),
                &LinkRoute::Cli.sibling(&host.person_url(org))?,
                &bearer,
            )
            .await?,
        );
        FeedBinding::daemon(org, &super::MEMBER.parse()?, &machine)?
    };
    let sync = if scenario == GenesisScenario::Initialized {
        sync
    } else {
        ready(router.subscribe(&machine).await?)?
    };
    host.advance(Duration::from_secs(1)).await?;
    refuse_out_of_scope(host, boundary).await?;
    before_change().await?;
    let ticket = issued(request(host, &machine, boundary).await?)?;
    let AuthorityDelta::TicketKeyActivated { kid: activated } = router.next_push(&sync).await?
    else {
        return Err("missing live activation".into());
    };
    if activated.as_str() != kid
        || ticket.kid.as_str() != kid
        || host.rows(STATE).await? != [json!([org, "org", org, "activated", kid])]
        || host.rows(KEYS).await? != [json!([kid, "active", 2, staged_at * 1000, boundary * 1000])]
        || host.rows(EVENTS).await?
            != [
                json!(["ticket_key_staged"]),
                json!(["ticket_key_activated"]),
            ]
    {
        return Err("activation, issued key and lifecycle history disagree".into());
    }
    let feed = router.feed(&sync)?;
    let verification = feed.prepare_admission(
        &binding,
        ticket.token.as_bytes(),
        (boundary * 1000).try_into()?,
    )?;
    let verified = verify_ticket_signature(verification, host.verifier()).await?;
    expect_grants(
        &feed.complete_admission(&verified)?,
        &[&workspace.parse()?],
        &[],
        "genesis",
    )
}
