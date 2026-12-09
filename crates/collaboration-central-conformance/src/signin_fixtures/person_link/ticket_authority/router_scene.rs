//! A Member's ticket for one enrolled machine, issued over the real person link, and what a
//! real Router client needs to read under it: the machine link address and the machine's
//! token. The Router's own receiver, admission and release barrier run in the host's test; this
//! module only sets Central up and moves its authority on.

use super::super::super::{NOW_SECONDS, Person, fresh_request_id, machine_token};
use super::super::LinkRoute;
use super::super::create_workspace::{create, expect_created};
use super::super::edge_host::install_owner_floors;
use super::super::machine_management_fixture::{FIRST_MACHINE, enroll, manager, open};
use super::super::membership_fixture::{
    add_member_as_operator, install_member_floor, remove_member,
};
use super::{FIRST_NAME, TicketAuthorityHost, correlation, daemon_link, issued};
use crate::ConformanceResult as Result;
use central_link_protocol::person_link_rpc::{
    IssueMachineCapabilityTicket, IssuedMachineCapabilityTicket,
};
use reqwest_websocket::WebSocket;
use workspace_ids::{MachineId, PersonId, WorkspaceId};

/// Central with one workspace, its Member, the first machine allowed into it, and the Member's
/// ticket for that machine.
pub struct RouterTicketScene {
    pub organization: String,
    pub machine_id: MachineId,
    /// The machine link's address, as a Router dials it.
    pub machine_link_url: String,
    /// The enrolled machine's link token.
    pub machine_token: String,
    pub member: PersonId,
    pub workspace: WorkspaceId,
    /// The Member's encoded ticket for the machine, granting the workspace.
    pub ticket: String,
    /// The signing key that signed `ticket`.
    pub kid: String,
    managing: WebSocket,
}

/// Sets Central up and issues the Member's ticket for the first machine.
///
/// # Errors
///
/// Any setup step Central refuses.
pub async fn open_router_ticket_scene(
    host: &impl TicketAuthorityHost,
) -> Result<RouterTicketScene> {
    host.stamp_organization().await?;
    install_owner_floors(host).await?;
    install_member_floor(host).await?;
    let organization = host.organization().to_owned();
    let kid = host.activate_ticket_signing_key().await?;
    let mut managing = open(host, &manager(&organization)?).await?;
    let workspace = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(&mut managing, &organization, &workspace, FIRST_NAME, 1).await?,
        &workspace,
        FIRST_NAME,
    )?;
    add_member_as_operator(&mut managing, &organization, &workspace, 2).await?;
    let enrolled = enroll(host, FIRST_MACHINE, &[&workspace]).await?;
    let member = Person::member(&organization, NOW_SECONDS)?;
    let mut member_link = daemon_link(host, &member).await?;
    let ticket = issued(
        member_link
            .issue(
                &organization,
                &correlation(20)?,
                IssueMachineCapabilityTicket {
                    machine_id: FIRST_MACHINE.parse()?,
                    workspace_ids: None,
                },
            )
            .await?,
    )?;
    let machine_link_url = LinkRoute::Machine.sibling(&host.person_url(&organization))?;
    let machine_token = machine_token(
        &organization,
        FIRST_MACHINE,
        &enrolled.enrollment,
        NOW_SECONDS,
        enrolled.grant_expires_at,
    )?;
    Ok(RouterTicketScene {
        machine_id: FIRST_MACHINE.parse()?,
        machine_link_url,
        machine_token,
        member: super::super::super::MEMBER.parse()?,
        workspace: workspace.parse()?,
        ticket: ticket.token,
        kid,
        organization,
        managing,
    })
}

impl RouterTicketScene {
    /// The Member asks Central, on a person link of their own, for another ticket for the
    /// machine; it is signed by whichever key is active now.
    ///
    /// # Errors
    ///
    /// The link could not be opened, or Central refused the ticket.
    pub async fn issue_member_ticket(
        &self,
        host: &impl TicketAuthorityHost,
        serial: u16,
    ) -> Result<IssuedMachineCapabilityTicket> {
        let member = Person::member(&self.organization, NOW_SECONDS)?;
        let mut member_link = daemon_link(host, &member).await?;
        issued(
            member_link
                .issue(
                    &self.organization,
                    &correlation(serial)?,
                    IssueMachineCapabilityTicket {
                        machine_id: self.machine_id.clone(),
                        workspace_ids: None,
                    },
                )
                .await?,
        )
    }

    /// The Manager removes the Member from the workspace: its epoch advances on every feed.
    ///
    /// # Errors
    ///
    /// Central refuses the removal.
    pub async fn remove_member(&mut self) -> Result<()> {
        remove_member(
            &mut self.managing,
            &self.organization,
            self.workspace.as_str(),
            3,
        )
        .await
    }
}
