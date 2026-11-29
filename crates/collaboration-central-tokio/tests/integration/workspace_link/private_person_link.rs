//! Central's private sign-in socket serves no WebSocket: a person dials the
//! public `/ws/web` or `/ws/cli` route directly. These replace the cases that
//! proved Sign-in's forwarded person link on the private socket.

use super::fixture::{Fixture, start_fixture};
use central_storage::{SqlValue, Statement};
use collaboration_central_conformance::{
    ConformanceResult,
    fixture_link_reader::read_fixture_frame,
    signin_fixtures::{
        NOW_SECONDS, Person, check_websocket_route_absent, fresh_request_id,
        person_link::{
            LinkRoute, PersonLinkFixture, create_workspace_on_person_link, install_floors,
            open_person,
        },
    },
};
use reqwest_websocket::{Message, WebSocket};

fn private_client(fixture: &Fixture) -> ConformanceResult<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .no_proxy()
        .unix_socket(fixture.signin_socket.clone())
        .build()?)
}

/// Installs the owner's floors through the private socket, then opens the
/// owner's person link on the public `/ws/web` route.
async fn open_public_person_link(fixture: &Fixture) -> ConformanceResult<WebSocket> {
    let private = private_client(fixture)?;
    let organization = fixture.organization_id.as_str();
    install_floors(organization, &async |path, body, headers| {
        let mut request = private
            .post(format!("http://central.local{path}"))
            .json(body);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        let response = request.send().await?;
        Ok((response.status().as_u16(), response.bytes().await?.to_vec()))
    })
    .await?;
    let machine_url = fixture.url(organization);
    let person_url = LinkRoute::Web.sibling(&machine_url)?;
    open_person(
        &PersonLinkFixture {
            client: &fixture.client()?,
            person_url: &person_url,
            machine_url: &machine_url,
            organization,
            machine_token: &fixture.token,
        },
        &Person::owner(organization, NOW_SECONDS)?,
        NOW_SECONDS,
        100,
        140,
    )
    .await
}

/// The private socket keeps its internal routes and answers 404 for every
/// person WebSocket route, including the retired `/person-link`; the public
/// listener's `/person-link` is gone too.
#[tokio::test]
async fn the_private_sign_in_socket_serves_no_person_websocket() -> ConformanceResult<()> {
    let fixture = start_fixture().await?;
    let result = async {
        let private = private_client(&fixture)?;
        let organization = fixture.organization_id.as_str();
        for route in ["ws/web", "ws/cli", "person-link"] {
            check_websocket_route_absent(
                &private,
                &format!("http://central.local/v1/organizations/{organization}/{route}"),
            )
            .await?;
        }
        let public_person_link = fixture
            .url(organization)
            .strip_suffix("/link")
            .map(|base| format!("{base}/person-link"))
            .ok_or("machine route fixture")?;
        check_websocket_route_absent(&fixture.client()?, &public_person_link).await
    }
    .await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn a_public_person_link_creates_a_workspace() -> ConformanceResult<()> {
    let fixture = start_fixture().await?;
    let result = async {
        let mut socket = open_public_person_link(&fixture).await?;
        let organization = fixture.organization_id.as_str();
        let operation = fresh_request_id(NOW_SECONDS)?;
        let answer = create_workspace_on_person_link(
            &mut socket,
            organization,
            &operation,
            "Public link workspace",
            1,
        )
        .await?;
        let expected = serde_json::json!({"result":"created","workspace":{
            "workspaceId":operation,"name":"Public link workspace","description":"","state":"active",
        }});
        if serde_json::to_value(&answer)? != expected {
            return Err(format!("the public person link did not create: {answer:?}").into());
        }
        let stored = fixture
            .host
            .central(&fixture.organization_id)
            .await?
            .runtime()
            .statement_host()
            .read(Statement {
                sql: "SELECT state FROM directory_workspaces WHERE workspace_id=?",
                args: vec![SqlValue::Text(operation.clone())],
            })
            .await?
            .rows;
        if stored != [vec![SqlValue::Text("active".into())]] {
            return Err(format!("the created workspace was not committed: {stored:?}").into());
        }
        Ok(())
    }
    .await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn shutting_down_central_closes_its_open_person_links() -> ConformanceResult<()> {
    let fixture = start_fixture().await?;
    let mut socket = match open_public_person_link(&fixture).await {
        Ok(socket) => socket,
        Err(error) => {
            fixture.close().await?;
            return Err(error);
        }
    };
    // The fixture shuts its public link down before closing the host; that
    // shutdown must close the person socket rather than leave it open.
    fixture.close().await?;
    match read_fixture_frame(&mut socket, "public person link after shutdown").await? {
        None | Some(Ok(Message::Close { .. })) | Some(Err(_)) => Ok(()),
        Some(Ok(other)) => {
            Err(format!("the person link stayed open after shutdown: {other:?}").into())
        }
    }
}
