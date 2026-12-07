//! A person without `workspace:discover` walks the workspace directory a page
//! at a time while a manager removes them from a workspace on a later page
//! (`data-and-access-spec` DA-R1, DA-E2; `workspace-collaboration/DEL-04` V5).
//! Each page reads the person's memberships as they are when it is asked
//! for, so the walk continues from its cursor without that workspace, repeats
//! none and ends. A discoverer walking alongside still sees it, badged
//! `notMember`.

use super::super::{NOW_SECONDS, Person, fresh_request_id};
use super::create_workspace::{create, expect_created};
use super::edge_host::{PersonLinkEdgeHost, install_owner_floors};
use super::machine_management_fixture::open;
use super::membership_fixture::{add_member_as_operator, install_member_floor, remove_member};
use super::workspace_edges::list_workspace_page;
use crate::ConformanceResult as Result;
use reqwest_websocket::WebSocket;
use serde_json::{Value, json};

/// The Owner's workspaces in id order; the Member joins all but the second.
const NAMES: [&str; 5] = [
    "Directory walk first joined",
    "Directory walk never joined",
    "Directory walk second joined",
    "Directory walk removed mid-walk",
    "Directory walk last joined",
];

pub async fn check_directory_walk_drops_a_workspace_removed_mid_walk(
    host: &impl PersonLinkEdgeHost,
) -> Result<()> {
    host.stamp_organization().await?;
    install_owner_floors(host).await?;
    install_member_floor(host).await?;
    let organization = host.organization();
    let mut owner = open(host, &Person::owner(organization, NOW_SECONDS)?).await?;
    let mut ids = Vec::new();
    for (name, serial) in NAMES.into_iter().zip(1..) {
        let workspace = fresh_request_id(NOW_SECONDS)?;
        expect_created(
            &create(&mut owner, organization, &workspace, name, serial).await?,
            &workspace,
            name,
        )?;
        ids.push(workspace);
    }
    let [first, never, second, removed, last] =
        <[String; 5]>::try_from(ids).map_err(|_| "five workspaces")?;
    for (workspace, correlation) in [&first, &second, &removed, &last]
        .into_iter()
        .zip(0x00d1_0001..)
    {
        add_member_as_operator(&mut owner, organization, workspace, correlation).await?;
    }
    let entry = |workspace: &str, badge: &str| -> Value {
        let name = [&first, &never, &second, &removed, &last]
            .into_iter()
            .zip(NAMES)
            .find(|(id, _)| id.as_str() == workspace)
            .map_or("", |(_, name)| name);
        json!({"workspace":{"workspaceId":workspace,"name":name,"description":"","state":"active"},
            "callerMembership":badge})
    };
    let mut plain = open(host, &Person::member(organization, NOW_SECONDS)?).await?;
    let mut discoverer_person = Person::member(organization, NOW_SECONDS)?;
    discoverer_person
        .permissions
        .push("workspace:discover".to_owned());
    let mut discoverer = open(host, &discoverer_person).await?;
    let (operator, not_member) = ("activeOperator", "notMember");

    // Both walks take their first page while the Member is in all four.
    let mut plain_walk = Walk::default();
    plain_walk
        .expect(
            &mut plain,
            organization,
            10,
            vec![entry(&first, operator), entry(&second, operator)],
            Some(&second),
        )
        .await?;
    let mut discoverer_walk = Walk::default();
    discoverer_walk
        .expect(
            &mut discoverer,
            organization,
            20,
            vec![entry(&first, operator), entry(&never, not_member)],
            Some(&never),
        )
        .await?;

    // A manager removes the Member from a workspace neither walk has reached.
    remove_member(&mut owner, organization, &removed, 0x00d1_0010).await?;

    plain_walk
        .expect(
            &mut plain,
            organization,
            11,
            vec![entry(&last, operator)],
            None,
        )
        .await?;
    discoverer_walk
        .expect(
            &mut discoverer,
            organization,
            21,
            vec![entry(&second, operator), entry(&removed, not_member)],
            Some(&removed),
        )
        .await?;
    discoverer_walk
        .expect(
            &mut discoverer,
            organization,
            22,
            vec![entry(&last, operator)],
            None,
        )
        .await?;
    plain_walk.expect_ended(&[&first, &second, &last])?;
    discoverer_walk.expect_ended(&[&first, &never, &second, &removed, &last])
}

/// One cursor walk of pages of two: where it continues, what it has shown.
#[derive(Default)]
struct Walk {
    after: Option<String>,
    ended: bool,
    shown: Vec<String>,
}

impl Walk {
    /// The next page holds exactly `workspaces` and names `next` as its cursor.
    async fn expect(
        &mut self,
        socket: &mut WebSocket,
        organization: &str,
        serial: u16,
        workspaces: Vec<Value>,
        next: Option<&str>,
    ) -> Result<()> {
        if self.ended {
            return Err("the walk already ended".into());
        }
        let page =
            list_workspace_page(socket, organization, self.after.as_deref(), 2, serial).await?;
        let expected = json!({"workspaces":workspaces,"next":next});
        if page != expected {
            return Err(format!("page after {:?}: {page}, expected {expected}", self.after).into());
        }
        self.shown.extend(workspaces.iter().filter_map(|entry| {
            entry
                .pointer("/workspace/workspaceId")?
                .as_str()
                .map(str::to_owned)
        }));
        self.after = next.map(str::to_owned);
        self.ended = next.is_none();
        Ok(())
    }

    /// The walk ended, showing `expected` once each, in order.
    fn expect_ended(&self, expected: &[&str]) -> Result<()> {
        if !self.ended || self.shown != expected {
            return Err(format!("the walk showed {:?}, ended {}", self.shown, self.ended).into());
        }
        Ok(())
    }
}
