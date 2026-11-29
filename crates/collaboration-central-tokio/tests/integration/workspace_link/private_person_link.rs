//! The person link on central's private sign-in socket, where sign-in
//! forwards a person's admitted upgrade.

use super::fixture::{Fixture, start_fixture};
use central_storage::{SqlValue, Statement};
use collaboration_central_conformance::{
    ConformanceResult,
    fixture_link_reader::read_fixture_frame,
    signin_fixtures::{
        NOW_SECONDS, Person, fresh_request_id,
        person_link::{
            PersonLinkFixture, create_workspace_on_person_link, install_floors, open_person,
        },
    },
};
use reqwest_websocket::{Message, WebSocket};

/// Opens an owner's person link on the private socket, as sign-in dials it.
async fn open_private_person_link(fixture: &Fixture) -> ConformanceResult<WebSocket> {
    let private = reqwest::Client::builder()
        .no_proxy()
        .unix_socket(fixture.signin_socket.clone())
        .build()?;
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
    let person_url = format!("http://central.local/v1/organizations/{organization}/person-link");
    let machine_url = fixture.url(organization);
    open_person(
        &PersonLinkFixture {
            client: &private,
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

#[tokio::test]
async fn a_person_link_forwarded_to_the_private_sign_in_socket_creates_a_workspace()
-> ConformanceResult<()> {
    let fixture = start_fixture().await?;
    let result = async {
        let mut socket = open_private_person_link(&fixture).await?;
        let organization = fixture.organization_id.as_str();
        let operation = fresh_request_id(NOW_SECONDS)?;
        let answer = create_workspace_on_person_link(
            &mut socket,
            organization,
            &operation,
            "Private link workspace",
            1,
        )
        .await?;
        let expected = serde_json::json!({"result":"created","workspace":{
            "workspaceId":operation,"name":"Private link workspace","description":"","state":"active",
        }});
        if serde_json::to_value(&answer)? != expected {
            return Err(format!("the private person link did not create: {answer:?}").into());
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
async fn shutting_down_the_private_sign_in_socket_closes_its_open_person_links()
-> ConformanceResult<()> {
    let fixture = start_fixture().await?;
    let mut socket = match open_private_person_link(&fixture).await {
        Ok(socket) => socket,
        Err(error) => {
            fixture.close().await?;
            return Err(error);
        }
    };
    // The fixture shuts the private link down before closing the host; that
    // shutdown must close the person socket rather than leave it open.
    fixture.close().await?;
    match read_fixture_frame(&mut socket, "private person link after shutdown").await? {
        None | Some(Ok(Message::Close { .. })) | Some(Err(_)) => Ok(()),
        Some(Ok(other)) => {
            Err(format!("the person link stayed open after shutdown: {other:?}").into())
        }
    }
}
