//! A person-link read answers from its own reads; it never waits for the
//! organization turn. A person-link write still takes that turn and waits
//! behind one already held (`LUNA-651`).

use super::super::{NOW_SECONDS, Person, fresh_request_id};
use super::create_workspace::{create, expect_created};
use super::edge_host::{HeldCentralTurn, PersonLinkEdgeHost, install_owner_floors};
use super::workspace_edges::list_workspace_page;
use super::{dial, person_link_bearer};
use crate::ConformanceResult as Result;
use serde_json::json;

const HELD_NAME: &str = "Workspace created inside the held turn";
const WAITING_NAME: &str = "Workspace created after the held turn";

/// The owner's create is held inside the organization turn. Meanwhile, on a
/// second link, a workspace list answers the page as it stood before that
/// create, without any caller waiting for the turn. A second create on that
/// link then waits for the turn and commits once the first is released.
pub async fn check_person_reads_answer_while_a_write_holds_the_turn(
    host: &impl PersonLinkEdgeHost,
) -> Result<()> {
    host.stamp_organization().await?;
    install_owner_floors(host).await?;
    let organization = host.organization();
    let url = host.person_url(organization);
    let owner = Person::owner(organization, NOW_SECONDS)?;
    let bearer = || person_link_bearer(&owner, NOW_SECONDS, 100, 140);
    let mut writer = dial(host.public_client(), &url, &bearer()?).await?;
    let mut reader = dial(host.public_client(), &url, &bearer()?).await?;

    let held_workspace = fresh_request_id(NOW_SECONDS)?;
    let waiting_workspace = fresh_request_id(NOW_SECONDS)?;
    let mut held = host.hold_after_sign_in_sample().await?;
    let held_create = create(&mut writer, organization, &held_workspace, HELD_NAME, 1);
    let contended = async {
        held.until_held().await?;
        let page = {
            let read = list_workspace_page(&mut reader, organization, None, 100, 2);
            tokio::pin!(read);
            tokio::select! {
                page = &mut read => page,
                waiting = host.until_central_waiting(1) => {
                    waiting?;
                    held.release().await?;
                    return Err("a person-link workspace list waited for the held organization turn".into());
                }
            }
        };
        let page = match page {
            Ok(page) => page,
            Err(failure) => {
                held.release().await?;
                return Err(failure);
            }
        };
        if page != json!({"workspaces":[],"next":null}) {
            held.release().await?;
            return Err(format!("the list read past the held, uncommitted create: {page}").into());
        }
        let waiting_create = create(
            &mut reader,
            organization,
            &waiting_workspace,
            WAITING_NAME,
            3,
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
