//! A workspace-capability ticket and its authority feed on either Central host
//! (`sessions/DEL-23`, R58; `initiative/D92`).
//!
//! Everything runs over the real links. A signed-in Member asks Central for a ticket on their
//! person link; two Routers subscribe on their machine links and two daemons on person links,
//! and each reads the feed through the receiver and admission a Router and a daemon run. Every
//! change goes through its real path: membership calls, allowance calls and Sign-in revisions.
//! The scenario proves that each fence cuts exactly its scope, that a machine and a person see
//! only their own authority, that a change committed while a daemon is away is in its next
//! snapshot, and that a change whose commit woke nobody is still delivered, in commit order,
//! on the next wake.

mod catch_up_race;
mod cold_resync;
mod feed_expectations;
mod feed_socket;
mod key_rotation;
mod live_scene;
mod router_scene;
mod scope_cap;

pub use catch_up_race::check_ticket_feed_catch_up_carries_a_change_whose_wake_is_held;
pub use cold_resync::check_cold_central_rehydrates_open_feeds_across_eviction;
pub use key_rotation::check_ticket_key_rotation_and_emergency_revocation_reach_open_feeds;
pub use router_scene::{RouterTicketScene, open_router_ticket_scene};
pub use scope_cap::check_ticket_issuance_refuses_a_scope_wider_than_one_ticket;

use super::super::{MEMBER, MEMBER_SUBJECT, NOW_SECONDS, Person, fresh_request_id, machine_token};
use super::create_workspace::{create, expect_created};
use super::edge_host::{PersonLinkEdgeHost, install_owner_floors};
use super::machine_management_fixture::{
    Enrolled, FIRST_MACHINE, SECOND_MACHINE, allowance_with_name, enroll, manager, open, set_call,
};
use super::membership_fixture::{add_member_as_operator, install_member_floor, remove_member};
use super::{LinkRoute, client_link_bearer, dial, expect_http};
use crate::ConformanceResult as Result;
use central_link_protocol::CorrelationId;
use central_link_protocol::person_link_rpc::{
    IssueMachineCapabilityTicket, IssueMachineCapabilityTicketRefusal,
    IssueMachineCapabilityTicketResult, IssuedMachineCapabilityTicket,
};
use central_link_protocol::ticket_authority_feed::TicketAuthorityRefusal;
use feed_expectations::{
    expect_allowance, expect_grants, expect_key_revoked, expect_membership, expect_person,
    expect_signed_permissions, sorted, sorted_denials,
};
use feed_socket::{FeedSocket, Subscription};
use fleet_runtime_ports::MlDsa65Verification;
use fleet_signin::ticket_authority::{
    AdmittedTicket, FeedBinding, TicketAdmissionRefusal, TicketAuthorityFeed, WorkspaceDenial,
    verify_ticket_signature,
};
use serde_json::json;
use workspace_capability_ticket::{VerifiedWorkspaceCapabilityTicket, WorkspacePermissions};
use workspace_ids::{MachineId, PersonId, TicketAuthoritySyncId, WorkspaceId};

const FIRST_NAME: &str = "Ticket workspace A";
const SECOND_NAME: &str = "Ticket workspace B";
const UNKNOWN_MACHINE: &str = "019f0000-0000-7000-8000-00000000fa09";
const REVISIONS: &str = "/internal/organization-authorization-revisions";

/// What a host adds to [`PersonLinkEdgeHost`] for tickets.
#[expect(
    async_fn_in_trait,
    reason = "Test hosts are driven on their owning current-thread runtime."
)]
pub trait TicketAuthorityHost: PersonLinkEdgeHost {
    type Verifier: MlDsa65Verification;

    /// The ML-DSA-65 verification port a Router and a daemon run natively.
    fn verifier(&self) -> &Self::Verifier;
    /// Commits, through the host's custody, one ticket signing key that is active at the
    /// scenario's time, and returns its kid. No feed is open yet.
    async fn activate_ticket_signing_key(&self) -> Result<String>;
    /// Revokes `kid` through the host's custody. The commit wakes no feed: only a later
    /// committed change does, as when a notification is lost.
    async fn revoke_ticket_signing_key(&self, kid: &str) -> Result<()>;
    /// Stages one more signing key through the host's custody, one stage interval before the
    /// scenario's time so it may be activated at it, and returns its kid. Wakes no feed.
    async fn stage_ticket_signing_key(&self) -> Result<String>;
    /// Activates the staged `kid` at the scenario's time; the active key goes to grace. Wakes
    /// no feed.
    async fn activate_staged_ticket_signing_key(&self, kid: &str) -> Result<()>;
    /// Retires `kid` through the host's custody at `retired_at_ms`. Wakes no feed.
    async fn retire_ticket_signing_key(&self, kid: &str, retired_at_ms: i64) -> Result<()>;
    /// Sends the wake a signing-key lifecycle step sends after its commit.
    async fn wake_ticket_feeds(&self) -> Result<()>;
    /// Holds every post-commit wake of the organization's open sessions, as a delayed
    /// notification does; commits still land in the durable log.
    async fn hold_ticket_feed_wakes(&self) -> Result<()>;
    /// Ends the hold and delivers the wakes it held.
    async fn release_ticket_feed_wakes(&self) -> Result<()>;
    /// Arms a hold on the next session to open, after it read its snapshot and before it reads
    /// the durable cut its catch-up runs to.
    async fn hold_ticket_feed_after_snapshot(&self) -> Result<Self::Hold>;
}

/// A host whose Central can be evicted from memory while its sockets stay open.
#[expect(
    async_fn_in_trait,
    reason = "Test hosts are driven on their owning current-thread runtime."
)]
pub trait ColdTicketAuthorityHost: TicketAuthorityHost {
    /// Evicts the organization's Central; its sockets hibernate and the next event cold-starts it.
    async fn evict_central(&self) -> Result<()>;
    /// The external witness observes object starts without waking Central.
    async fn heartbeat_witness_count(&self) -> Result<usize>;
}

/// The machines' and people's ids the scenario reads with.
struct Cast {
    first_machine: MachineId,
    second_machine: MachineId,
    member: PersonId,
    owner: PersonId,
    first: WorkspaceId,
    second: WorkspaceId,
}

pub async fn check_workspace_capability_ticket_fences_and_reconnect_sync(
    host: &impl TicketAuthorityHost,
) -> Result<()> {
    host.stamp_organization().await?;
    install_owner_floors(host).await?;
    install_member_floor(host).await?;
    let organization = host.organization();
    let kid = host.activate_ticket_signing_key().await?;
    let mut managing = open(host, &manager(organization)?).await?;
    let first = fresh_request_id(NOW_SECONDS)?;
    let second = fresh_request_id(NOW_SECONDS)?;
    for (serial, workspace, name) in [(1, &first, FIRST_NAME), (2, &second, SECOND_NAME)] {
        expect_created(
            &create(&mut managing, organization, workspace, name, serial).await?,
            workspace,
            name,
        )?;
    }
    add_member_as_operator(&mut managing, organization, &first, 3).await?;
    add_member_as_operator(&mut managing, organization, &second, 4).await?;
    let first_enrolled = enroll(host, FIRST_MACHINE, &[&first, &second]).await?;
    let second_enrolled = enroll(host, SECOND_MACHINE, &[&first]).await?;
    let cast = Cast {
        first_machine: FIRST_MACHINE.parse()?,
        second_machine: SECOND_MACHINE.parse()?,
        member: MEMBER.parse()?,
        owner: super::super::OWNER.parse()?,
        first: first.parse()?,
        second: second.parse()?,
    };

    // Each Router subscribes on its own machine link, and only for its own machine.
    let mut first_router = router_link(host, FIRST_MACHINE, &first_enrolled).await?;
    let mut second_router = router_link(host, SECOND_MACHINE, &second_enrolled).await?;
    let first_router_sync = ready(first_router.subscribe(&cast.first_machine).await?)?;
    // Each subscribe mints a fresh sync ID. The original session must still admit
    // the ticket and receive the live membership fence below.
    expect_refused(
        first_router.subscribe(&cast.first_machine).await?,
        "a second feed for the same machine on one Router link",
    )?;
    expect_refused(
        first_router.subscribe(&cast.second_machine).await?,
        "a Router subscribing for another machine",
    )?;
    let second_router_sync = ready(second_router.subscribe(&cast.second_machine).await?)?;

    // Each daemon subscribes for a machine it reads on, on its person's link.
    let member = Person::member(organization, NOW_SECONDS)?;
    let mut member_daemon = daemon_link(host, &member).await?;
    let member_sync = ready(member_daemon.subscribe(&cast.first_machine).await?)?;
    expect_refused(
        member_daemon.subscribe(&UNKNOWN_MACHINE.parse()?).await?,
        "a daemon subscribing for a machine its person reads nothing on",
    )?;
    let mut owner_daemon = daemon_link(host, &manager(organization)?).await?;
    let owner_sync = ready(owner_daemon.subscribe(&cast.first_machine).await?)?;

    // The Member's ticket for the first machine grants both workspaces.
    let ticket = issued(
        member_daemon
            .issue(
                organization,
                &correlation(10)?,
                IssueMachineCapabilityTicket {
                    machine_id: cast.first_machine.clone(),
                    workspace_ids: None,
                },
            )
            .await?,
    )?;
    if ticket.kid.as_str() != kid
        || sorted(ticket.workspace_ids.clone())
            != sorted(vec![cast.first.clone(), cast.second.clone()])
    {
        return Err(
            format!("the ticket names {ticket:?}, expected key {kid} and both workspaces").into(),
        );
    }
    let not_readable = member_daemon
        .issue(
            organization,
            &correlation(11)?,
            IssueMachineCapabilityTicket {
                machine_id: cast.second_machine.clone(),
                workspace_ids: Some(vec![cast.second.clone()]),
            },
        )
        .await?;
    if not_readable
        != (IssueMachineCapabilityTicketResult::Refused {
            reason: IssueMachineCapabilityTicketRefusal::WorkspaceNotReadable {
                workspace_id: cast.second.clone(),
            },
        })
    {
        return Err(
            format!("a workspace the machine may not use was issued: {not_readable:?}").into(),
        );
    }
    let first_router_binding = FeedBinding::router(organization, &cast.first_machine)?;
    let member_binding = FeedBinding::daemon(organization, &cast.member, &cast.first_machine)?;
    for (feed, binding, label) in [
        (
            first_router.feed(&first_router_sync)?,
            &first_router_binding,
            "the first Router",
        ),
        (
            member_daemon.feed(&member_sync)?,
            &member_binding,
            "the Member's daemon",
        ),
    ] {
        let verified = verify_signed(host, feed, binding, &ticket.token).await?;
        // The Member is an Operator in both workspaces, a role that drives sessions.
        expect_signed_permissions(&verified, WorkspacePermissions::ReadWrite, label)?;
        let admitted = feed.complete_admission(&verified)?;
        expect_grants(&admitted, &[&cast.first, &cast.second], &[], label)?;
    }
    // The ticket binds one machine and one person.
    let second_router_binding = FeedBinding::router(organization, &cast.second_machine)?;
    let owner_binding = FeedBinding::daemon(organization, &cast.owner, &cast.first_machine)?;
    for (feed, binding, label) in [
        (
            second_router.feed(&second_router_sync)?,
            &second_router_binding,
            "the second machine's Router",
        ),
        (
            owner_daemon.feed(&owner_sync)?,
            &owner_binding,
            "the Owner's daemon",
        ),
    ] {
        if !matches!(
            admit(host, feed, binding, &ticket.token).await,
            Err(TicketAdmissionRefusal::Ticket(_))
        ) {
            return Err(format!("{label} admitted a ticket bound to another principal").into());
        }
    }

    // Removing the Member from A cuts A only.
    remove_member(&mut managing, organization, &first, 12).await?;
    for (socket, sync_id, label) in [
        (&mut first_router, &first_router_sync, "the first Router"),
        (&mut second_router, &second_router_sync, "the second Router"),
        (&mut member_daemon, &member_sync, "the Member's daemon"),
    ] {
        expect_membership(
            socket.next_push(sync_id).await?,
            &cast.member,
            &cast.first,
            2,
            false,
            label,
        )?;
    }
    for (feed, binding, label) in [
        (
            first_router.feed(&first_router_sync)?,
            &first_router_binding,
            "the first Router",
        ),
        (
            member_daemon.feed(&member_sync)?,
            &member_binding,
            "the Member's daemon",
        ),
    ] {
        let admitted = admit(host, feed, binding, &ticket.token).await?;
        expect_grants(
            &admitted,
            &[&cast.second],
            &[(&cast.first, WorkspaceDenial::EpochAdvanced)],
            label,
        )?;
    }

    // Withdrawing the first machine from B cuts B; the ticket now admits nothing.
    set_allowance(
        &mut managing,
        organization,
        &second,
        SECOND_NAME,
        "withdrawn",
        13,
    )
    .await?;
    for (socket, sync_id, label) in [
        (&mut first_router, &first_router_sync, "the first Router"),
        (&mut member_daemon, &member_sync, "the Member's daemon"),
        // The Owner's first push: the Member's membership change never reached them.
        (&mut owner_daemon, &owner_sync, "the Owner's daemon"),
    ] {
        expect_allowance(
            socket.next_push(sync_id).await?,
            &cast.second,
            2,
            false,
            label,
        )?;
    }
    match admit(
        host,
        first_router.feed(&first_router_sync)?,
        &first_router_binding,
        &ticket.token,
    )
    .await
    {
        Err(TicketAdmissionRefusal::NoAdmissibleWorkspace { denied })
            if sorted_denials(denied.clone())
                == sorted_denials(vec![
                    (cast.first.clone(), WorkspaceDenial::EpochAdvanced),
                    (cast.second.clone(), WorkspaceDenial::AllowanceAdvanced),
                ]) => {}
        other => return Err(format!("both fences should cut the ticket, got {other:?}").into()),
    }

    // A change committed while the Member's daemon is away is in its next snapshot.
    drop(member_daemon);
    add_member_as_operator(&mut managing, organization, &first, 14).await?;
    for (socket, sync_id, label) in [
        (&mut first_router, &first_router_sync, "the first Router"),
        (&mut second_router, &second_router_sync, "the second Router"),
    ] {
        expect_membership(
            socket.next_push(sync_id).await?,
            &cast.member,
            &cast.first,
            3,
            true,
            label,
        )?;
    }
    let mut member_daemon = daemon_link(host, &member).await?;
    let member_sync = ready(member_daemon.subscribe(&cast.first_machine).await?)?;
    let resynced = member_daemon
        .feed(&member_sync)?
        .ready_table()
        .and_then(|table| table.membership(&cast.member, &cast.first));
    if !resynced.is_some_and(|floor| floor.workspace_auth_epoch == 3 && floor.reads_sessions) {
        return Err(format!("the resynced snapshot holds {resynced:?}, expected epoch 3").into());
    }
    let renewed = issued(
        member_daemon
            .issue(
                organization,
                &correlation(15)?,
                IssueMachineCapabilityTicket {
                    machine_id: cast.first_machine.clone(),
                    workspace_ids: None,
                },
            )
            .await?,
    )?;
    for (feed, binding, label) in [
        (
            first_router.feed(&first_router_sync)?,
            &first_router_binding,
            "the first Router",
        ),
        (
            member_daemon.feed(&member_sync)?,
            &member_binding,
            "the resynced daemon",
        ),
    ] {
        expect_grants(
            &admit(host, feed, binding, &renewed.token).await?,
            &[&cast.first],
            &[],
            label,
        )?;
    }

    // The Member's Sign-in revision cuts the whole ticket and closes their links.
    expect_http(
        host.post(
            REVISIONS,
            &json!({"kind":"person","organizationId":organization,"personId":MEMBER,
                "subjectId":MEMBER_SUBJECT,"revision":2,"state":"active"}),
        )
        .await?,
        200,
        "the Member's new revision",
    )?;
    for (socket, sync_id, label) in [
        (&mut first_router, &first_router_sync, "the first Router"),
        (&mut second_router, &second_router_sync, "the second Router"),
    ] {
        expect_person(socket.next_push(sync_id).await?, &cast.member, 2, label)?;
    }
    if !matches!(
        admit(
            host,
            first_router.feed(&first_router_sync)?,
            &first_router_binding,
            &renewed.token
        )
        .await,
        Err(TicketAdmissionRefusal::PersonRevoked)
    ) {
        return Err("a ticket under the Member's old revision was admitted".into());
    }
    member_daemon.closed().await?;
    if !matches!(
        admit(
            host,
            member_daemon.feed(&member_sync)?,
            &member_binding,
            &renewed.token
        )
        .await,
        Err(TicketAdmissionRefusal::AuthorityUnavailable)
    ) {
        return Err("a daemon whose link closed still admitted a ticket".into());
    }

    // A revocation whose commit woke nobody arrives, in commit order, on the next wake.
    host.revoke_ticket_signing_key(&kid).await?;
    set_allowance(
        &mut managing,
        organization,
        &second,
        SECOND_NAME,
        "active",
        16,
    )
    .await?;
    for (socket, sync_id, label) in [
        (&mut first_router, &first_router_sync, "the first Router"),
        (&mut owner_daemon, &owner_sync, "the Owner's daemon"),
    ] {
        expect_key_revoked(socket.next_push(sync_id).await?, &kid, label)?;
        expect_allowance(
            socket.next_push(sync_id).await?,
            &cast.second,
            3,
            true,
            label,
        )?;
    }
    // The second machine never saw the first machine's allowance in B.
    expect_key_revoked(
        second_router.next_push(&second_router_sync).await?,
        &kid,
        "the second Router",
    )?;
    if !matches!(
        admit(
            host,
            first_router.feed(&first_router_sync)?,
            &first_router_binding,
            &renewed.token
        )
        .await,
        Err(TicketAdmissionRefusal::Ticket(_))
    ) {
        return Err("a ticket signed by a revoked key was admitted".into());
    }
    Ok(())
}

async fn router_link(
    host: &impl TicketAuthorityHost,
    machine: &str,
    enrolled: &Enrolled,
) -> Result<FeedSocket> {
    let url = LinkRoute::Machine.sibling(&host.person_url(host.organization()))?;
    let token = machine_token(
        host.organization(),
        machine,
        &enrolled.enrollment,
        NOW_SECONDS,
        enrolled.grant_expires_at,
    )?;
    Ok(FeedSocket::new(
        dial(host.public_client(), &url, &token).await?,
    ))
}

/// `person`, on a CLI person link of their own at `now`, asks Central for a workspace capability
/// ticket for `machine` over every workspace they may read there: the call a daemon or a direct
/// reader makes. `person_url` is any person link route of the organization.
///
/// # Errors
///
/// The link could not be opened, or the call was not answered.
pub async fn issue_machine_capability_ticket(
    client: &reqwest::Client,
    person_url: &str,
    person: &Person,
    now: i64,
    machine: MachineId,
) -> Result<IssueMachineCapabilityTicketResult> {
    let url = LinkRoute::Cli.sibling(person_url)?;
    let bearer = client_link_bearer(person, LinkRoute::Cli, now, 100, 140)?;
    let mut link = FeedSocket::new(dial(client, &url, &bearer).await?);
    link.issue(
        &person.organization,
        &correlation(1)?,
        IssueMachineCapabilityTicket {
            machine_id: machine,
            workspace_ids: None,
        },
    )
    .await
}

async fn daemon_link(host: &impl TicketAuthorityHost, person: &Person) -> Result<FeedSocket> {
    let url = LinkRoute::Cli.sibling(&host.person_url(host.organization()))?;
    let bearer = client_link_bearer(person, LinkRoute::Cli, NOW_SECONDS, 100, 140)?;
    Ok(FeedSocket::new(
        dial(host.public_client(), &url, &bearer).await?,
    ))
}

async fn set_allowance(
    socket: &mut reqwest_websocket::WebSocket,
    organization: &str,
    workspace: &str,
    name: &str,
    state: &str,
    serial: u16,
) -> Result<()> {
    set_call(
        socket,
        serial,
        organization,
        json!({"operationId":fresh_request_id(NOW_SECONDS)?,"machineId":FIRST_MACHINE,
            "workspaceId":workspace,"state":state}),
        json!({"result":"applied","allowance":allowance_with_name(workspace, name, state)}),
    )
    .await
}

/// Decodes, binds and checks the ticket against `feed` as a Router or a daemon does.
async fn admit(
    host: &impl TicketAuthorityHost,
    feed: &TicketAuthorityFeed,
    binding: &FeedBinding,
    token: &str,
) -> std::result::Result<AdmittedTicket, TicketAdmissionRefusal> {
    feed.complete_admission(&verify_signed(host, feed, binding, token).await?)
}

/// Decodes and binds the ticket and checks its signature, before the feed's fences are read.
async fn verify_signed(
    host: &impl TicketAuthorityHost,
    feed: &TicketAuthorityFeed,
    binding: &FeedBinding,
    token: &str,
) -> std::result::Result<VerifiedWorkspaceCapabilityTicket, TicketAdmissionRefusal> {
    let now_ms = u64::try_from(NOW_SECONDS * 1000).unwrap_or_default();
    let pending = feed.prepare_admission(binding, token.as_bytes(), now_ms)?;
    verify_ticket_signature(pending, host.verifier()).await
}

fn ready(subscription: Subscription) -> Result<TicketAuthoritySyncId> {
    match subscription {
        Subscription::Ready(sync_id) => Ok(sync_id),
        Subscription::Refused(reason) => {
            Err(format!("the subscription was refused: {reason:?}").into())
        }
    }
}

fn expect_refused(subscription: Subscription, label: &str) -> Result<()> {
    if subscription != Subscription::Refused(TicketAuthorityRefusal::NotPermitted {}) {
        return Err(format!("{label}: expected NotPermitted, got {subscription:?}").into());
    }
    Ok(())
}

fn issued(result: IssueMachineCapabilityTicketResult) -> Result<IssuedMachineCapabilityTicket> {
    match result {
        IssueMachineCapabilityTicketResult::Issued { ticket } => Ok(ticket),
        IssueMachineCapabilityTicketResult::Refused { reason } => {
            Err(format!("the ticket was refused: {reason:?}").into())
        }
    }
}

fn correlation(serial: u16) -> Result<CorrelationId> {
    Ok(format!("019f0000-0000-7000-8000-{serial:012x}").parse()?)
}
