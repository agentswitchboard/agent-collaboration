//! The organization the causal ticket scenarios share (`sessions/DEL-23`): two workspaces, the
//! Member in both, the first machine allowed into both, that machine's Router link, the Member's
//! daemon link, and the Member's ticket for the machine. Nothing is subscribed yet: each
//! scenario places its own subscriptions against the change it races.

use super::super::super::{MEMBER, NOW_SECONDS, Person, fresh_request_id};
use super::super::create_workspace::{create, expect_created};
use super::super::edge_host::{HeldCentralTurn, install_owner_floors};
use super::super::machine_management_fixture::{Enrolled, FIRST_MACHINE, enroll, manager, open};
use super::super::membership_fixture::{
    add_member_as, add_member_as_operator, install_member_floor,
};
use super::feed_socket::FeedSocket;
use super::{
    FIRST_NAME, SECOND_NAME, TicketAuthorityHost, correlation, daemon_link, issued, ready,
    router_link,
};
use crate::ConformanceResult as Result;
use central_link_protocol::person_link_rpc::{
    IssueMachineCapabilityTicket, IssuedMachineCapabilityTicket,
};
use fleet_signin::ticket_authority::FeedBinding;
use reqwest_websocket::WebSocket;
use std::future::Future;
use workspace_ids::{MachineId, PersonId, TicketAuthoritySyncId, WorkspaceId};
use workspace_model::workspace_membership::WorkspaceRole;

pub(super) struct LiveScene {
    pub(super) organization: String,
    /// The signing key active when the scene opened.
    pub(super) kid: String,
    /// The Owner's person link, which makes every membership and allowance change.
    pub(super) managing: WebSocket,
    pub(super) first: String,
    pub(super) second: String,
    pub(super) machine: MachineId,
    pub(super) member: PersonId,
    pub(super) router: FeedSocket,
    pub(super) daemon: FeedSocket,
    pub(super) router_binding: FeedBinding,
    pub(super) daemon_binding: FeedBinding,
    enrolled: Enrolled,
    member_person: Person,
}

impl LiveScene {
    /// Opens the scene with the Member as `first_role` in the first workspace and an operator
    /// in the second.
    pub(super) async fn open(
        host: &impl TicketAuthorityHost,
        first_role: WorkspaceRole,
    ) -> Result<Self> {
        host.stamp_organization().await?;
        install_owner_floors(host).await?;
        install_member_floor(host).await?;
        let organization = host.organization().to_owned();
        let kid = host.activate_ticket_signing_key().await?;
        let mut managing = open(host, &manager(&organization)?).await?;
        let first = fresh_request_id(NOW_SECONDS)?;
        let second = fresh_request_id(NOW_SECONDS)?;
        for (serial, workspace, name) in [(1, &first, FIRST_NAME), (2, &second, SECOND_NAME)] {
            expect_created(
                &create(&mut managing, &organization, workspace, name, serial).await?,
                workspace,
                name,
            )?;
        }
        add_member_as(&mut managing, &organization, &first, first_role, 3).await?;
        add_member_as_operator(&mut managing, &organization, &second, 4).await?;
        let enrolled = enroll(host, FIRST_MACHINE, &[&first, &second]).await?;
        let machine: MachineId = FIRST_MACHINE.parse()?;
        let member: PersonId = MEMBER.parse()?;
        let member_person = Person::member(&organization, NOW_SECONDS)?;
        Ok(Self {
            router: router_link(host, FIRST_MACHINE, &enrolled).await?,
            daemon: daemon_link(host, &member_person).await?,
            router_binding: FeedBinding::router(&organization, &machine)?,
            daemon_binding: FeedBinding::daemon(&organization, &member, &machine)?,
            organization,
            kid,
            managing,
            first,
            second,
            machine,
            member,
            enrolled,
            member_person,
        })
    }

    pub(super) fn first_id(&self) -> Result<WorkspaceId> {
        Ok(self.first.parse()?)
    }

    pub(super) fn second_id(&self) -> Result<WorkspaceId> {
        Ok(self.second.parse()?)
    }

    /// The Member asks Central, on the daemon's link, for a ticket for the machine.
    pub(super) async fn issue(&mut self, serial: u16) -> Result<IssuedMachineCapabilityTicket> {
        issued(
            self.daemon
                .issue(
                    &self.organization,
                    &correlation(serial)?,
                    IssueMachineCapabilityTicket {
                        machine_id: self.machine.clone(),
                        workspace_ids: None,
                    },
                )
                .await?,
        )
    }

    /// Both subscribers' sessions, opened one after the other with no change between.
    pub(super) async fn subscribe_both(
        &mut self,
    ) -> Result<(TicketAuthoritySyncId, TicketAuthoritySyncId)> {
        let router = ready(self.router.subscribe(&self.machine).await?)?;
        let daemon = ready(self.daemon.subscribe(&self.machine).await?)?;
        Ok((router, daemon))
    }

    /// New links for the Router and the daemon, as each dials after its old link closed.
    pub(super) async fn reconnect(&mut self, host: &impl TicketAuthorityHost) -> Result<()> {
        self.router = router_link(host, FIRST_MACHINE, &self.enrolled).await?;
        self.daemon = daemon_link(host, &self.member_person).await?;
        Ok(())
    }
}

/// Opens a session on `subscriber` while `commit` lands between its snapshot and its catch-up,
/// with every post-commit wake held. The wakes stay held when this returns.
pub(super) async fn subscribe_across(
    host: &impl TicketAuthorityHost,
    subscriber: &mut FeedSocket,
    machine: &MachineId,
    commit: impl Future<Output = Result<()>>,
) -> Result<TicketAuthoritySyncId> {
    let mut held = host.hold_ticket_feed_after_snapshot().await?;
    host.hold_ticket_feed_wakes().await?;
    let (sync_id, ()) = futures_util::future::try_join(
        async { ready(subscriber.subscribe(machine).await?) },
        async move {
            held.until_held().await?;
            commit.await?;
            held.release().await
        },
    )
    .await?;
    Ok(sync_id)
}
