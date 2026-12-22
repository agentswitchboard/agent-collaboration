//! The request checks every Central host runs on its three WebSocket routes
//! before it admits anyone: one table of refused requests and their statuses.

use super::super::{
    ADMIN_AUDIENCE, ALLOWED_WEB_ORIGIN, CLI_LINK_AUDIENCE, MACHINE_AUDIENCE, NOW_SECONDS, Person,
    WEB_LINK_AUDIENCE, machine_token, resign_machine_token, set_claim, sign,
};
use super::client_routes::{
    LINK_SUBPROTOCOL, LinkRoute, carried, client_link_bearer, handshake, upgrade_request,
    with_carriage,
};
use super::edge_host::{PersonLinkEdgeHost, install_owner_floors};
use super::{client_claims, dial, read};
use crate::ConformanceResult as Result;
use futures_util::SinkExt;
use reqwest_websocket::Message;
use serde_json::{Value, json};

/// One refused request of the gate table.
struct GateCase {
    label: String,
    request: reqwest::RequestBuilder,
    status: u16,
}

/// Every route refuses, with an empty body and no effect `side_effects` can
/// see, a request that is not a WebSocket upgrade (405, or 426 on `/link`),
/// one with a query string (400), a wrong `Origin` (403), and a bearer that is
/// missing, carried the wrong way, forged, for another audience or
/// organization, or expired (401). Then a fresh web and CLI bearer are
/// admitted, each echoing only the constant subprotocol.
///
/// `side_effects` is the host's observation that a refused request must not
/// change, such as the host's organization stores or the Worker front door's
/// Durable Object calls.
pub async fn check_link_request_gate(
    host: &impl PersonLinkEdgeHost,
    side_effects: impl AsyncFn() -> Result<Value>,
) -> Result<()> {
    let organization = host.organization();
    let web = host.person_url(organization);
    let cli = LinkRoute::Cli.sibling(&web)?;
    let machine = LinkRoute::Machine.sibling(&web)?;
    let client = host.public_client();
    let owner = Person::owner(organization, NOW_SECONDS)?;
    let mut cases = Vec::new();
    for url in [&web, &cli, &machine] {
        let route = LinkRoute::of(url)?;
        let valid = match route {
            LinkRoute::Machine => machine_token(
                organization,
                "019f0000-0000-7000-8000-00000000c901",
                "019f0000-0000-7000-8000-00000000c902",
                NOW_SECONDS,
                NOW_SECONDS + 300,
            )?,
            LinkRoute::Web | LinkRoute::Cli => {
                client_link_bearer(&owner, route, NOW_SECONDS, 100, 140)?
            }
        };
        let not_upgrade = if route == LinkRoute::Machine {
            426
        } else {
            405
        };
        let label = |what: &str| format!("{route:?}: {what}");
        cases.push(GateCase {
            // Workerd hands a POST carrying handshake headers to the Worker as a GET
            // upgrade, so the POST case carries only the bearer.
            label: label("POST"),
            request: with_carriage(client.post(url), route, &valid),
            status: not_upgrade,
        });
        cases.push(GateCase {
            label: label("GET without Upgrade"),
            request: with_carriage(client.get(url), route, &valid),
            status: not_upgrade,
        });
        cases.push(GateCase {
            label: label("query string"),
            request: upgrade_request(client, &format!("{url}?token=x"), &valid)?,
            status: 400,
        });
        let foreign_origins: &[&str] = match route {
            LinkRoute::Web => &[
                "https://elsewhere.invalid",
                "null",
                "https://sign-in.example.invalid/",
                "https://SIGN-IN.example.invalid",
                "https://sign-in.example.invalid:443",
                "https://central.example.invalid",
            ],
            LinkRoute::Cli | LinkRoute::Machine => &[ALLOWED_WEB_ORIGIN, "null"],
        };
        for origin in foreign_origins {
            let request = upgrade_request(client, url, &valid)?;
            cases.push(GateCase {
                label: label(&format!("Origin {origin}")),
                request: if route == LinkRoute::Web {
                    // Replace the web app's Origin rather than adding a second one.
                    handshake(client.get(url))
                        .header("origin", *origin)
                        .header("sec-websocket-protocol", carried(&valid))
                } else {
                    request.header("origin", *origin)
                },
                status: 403,
            });
        }
        let credentials = |request: reqwest::RequestBuilder| {
            if route == LinkRoute::Web {
                request.header("origin", ALLOWED_WEB_ORIGIN)
            } else {
                request
            }
        };
        if route == LinkRoute::Web {
            cases.push(GateCase {
                label: label("no Origin"),
                request: handshake(client.get(url))
                    .header("sec-websocket-protocol", carried(&valid)),
                status: 403,
            });
        }
        match route {
            LinkRoute::Web | LinkRoute::Cli => {
                for (what, protocols) in [
                    ("no subprotocol", None),
                    ("only switchboard.v1", Some(LINK_SUBPROTOCOL.to_owned())),
                    ("bearer only", Some(format!("bearer.{valid}"))),
                    ("a third entry", Some(format!("{}, chat", carried(&valid)))),
                    (
                        "two bearers",
                        Some(format!("{}, bearer.{valid}", carried(&valid))),
                    ),
                ] {
                    let request = credentials(handshake(client.get(url)));
                    cases.push(GateCase {
                        label: label(what),
                        request: match protocols {
                            Some(protocols) => request.header("sec-websocket-protocol", protocols),
                            None => request,
                        },
                        status: 401,
                    });
                }
                cases.push(GateCase {
                    label: label("Authorization beside the subprotocol"),
                    request: upgrade_request(client, url, &valid)?.bearer_auth(&valid),
                    status: 401,
                });
                cases.push(GateCase {
                    label: label("Authorization instead of the subprotocol"),
                    request: credentials(handshake(client.get(url))).bearer_auth(&valid),
                    status: 401,
                });
                cases.push(GateCase {
                    label: label("DPoP"),
                    request: upgrade_request(client, url, &valid)?.header("dpop", "proof"),
                    status: 401,
                });
            }
            LinkRoute::Machine => cases.push(GateCase {
                label: label("no Authorization"),
                request: handshake(client.get(url)),
                status: 401,
            }),
        }
        let oversized = format!("{}.b.c", "a".repeat(16 * 1024 - 3));
        cases.push(GateCase {
            label: label("bearer over 16 KiB"),
            request: upgrade_request(client, url, &oversized)?,
            status: 401,
        });
        for (what, token) in refused_bearers(&owner, route, organization)? {
            cases.push(GateCase {
                label: label(&what),
                request: upgrade_request(client, url, &token)?,
                status: 401,
            });
        }
    }
    for case in cases {
        let before = side_effects().await?;
        let response = case.request.send().await?;
        let status = response.status().as_u16();
        let body = response.bytes().await?;
        if status != case.status || !body.is_empty() {
            return Err(format!(
                "{}: expected an empty HTTP {}, got {status} with {} body bytes",
                case.label,
                case.status,
                body.len()
            )
            .into());
        }
        if side_effects().await? != before {
            return Err(format!("{}: the refused request had an effect", case.label).into());
        }
    }
    host.stamp_organization().await?;
    install_owner_floors(host).await?;
    for url in [&web, &cli] {
        let route = LinkRoute::of(url)?;
        let mut socket = dial(
            client,
            url,
            &client_link_bearer(&owner, route, NOW_SECONDS, 100, 140)?,
        )
        .await?;
        socket.send(Message::Text("ping".to_owned())).await?;
        if !matches!(read(&mut socket, "Pong").await?, Message::Text(text) if text == "pong") {
            return Err(format!("{route:?}: the admitted socket did not answer").into());
        }
    }
    Ok(())
}

/// Bearers whose signature or claims cannot be admitted on `route`.
fn refused_bearers(
    owner: &Person,
    route: LinkRoute,
    organization: &str,
) -> Result<Vec<(String, String)>> {
    let foreign = "019f0000-0000-7000-8000-00000000c9ff";
    if route == LinkRoute::Machine {
        let valid = machine_token(
            organization,
            "019f0000-0000-7000-8000-00000000c901",
            "019f0000-0000-7000-8000-00000000c902",
            NOW_SECONDS,
            NOW_SECONDS + 300,
        )?;
        return Ok(vec![
            ("forged machine bearer".into(), forge(&valid)?),
            (
                "machine bearer for another audience".into(),
                resign_machine_token(&valid, &[("aud", json!(ADMIN_AUDIENCE))])?,
            ),
            (
                "machine bearer for another organization".into(),
                resign_machine_token(&valid, &[("organization_id", json!(foreign))])?,
            ),
            (
                "expired machine bearer".into(),
                resign_machine_token(
                    &valid,
                    &[
                        ("iat", json!(NOW_SECONDS - 700)),
                        ("exp", json!(NOW_SECONDS - 100)),
                    ],
                )?,
            ),
            (
                "person bearer on the machine route".into(),
                client_link_bearer(owner, LinkRoute::Web, NOW_SECONDS, 100, 140)?,
            ),
        ]);
    }
    let claims = |changes: &[(&str, Value)]| -> Result<String> {
        let mut claims = client_claims(owner, route, NOW_SECONDS, 100, 140)?;
        for (name, value) in changes {
            set_claim(&mut claims, name, value.clone())?;
        }
        super::sign_bearer(&claims)
    };
    let own_audience = if route == LinkRoute::Web {
        WEB_LINK_AUDIENCE
    } else {
        CLI_LINK_AUDIENCE
    };
    let other_route = if route == LinkRoute::Web {
        LinkRoute::Cli
    } else {
        LinkRoute::Web
    };
    Ok(vec![
        (
            "forged bearer".into(),
            forge(&client_link_bearer(owner, route, NOW_SECONDS, 100, 140)?)?,
        ),
        (
            "unpublished signing key".into(),
            sign(
                &json!({"typ":"at+jwt","alg":"ML-DSA-65","kid":"019f0000-0000-7000-8000-00000000aa07"}),
                &client_claims(owner, route, NOW_SECONDS, 100, 140)?,
                9,
            )?,
        ),
        (
            "the other person route's bearer".into(),
            client_link_bearer(owner, other_route, NOW_SECONDS, 100, 140)?,
        ),
        (
            "the other route's audience with this route's profile".into(),
            claims(&[(
                "aud",
                json!(if route == LinkRoute::Web {
                    CLI_LINK_AUDIENCE
                } else {
                    WEB_LINK_AUDIENCE
                }),
            )])?,
        ),
        (
            "an audience array".into(),
            claims(&[("aud", json!([own_audience]))])?,
        ),
        (
            "the admin audience".into(),
            claims(&[("aud", json!(ADMIN_AUDIENCE))])?,
        ),
        (
            "the retired person-link profile".into(),
            claims(&[("token_profile", json!("person-link"))])?,
        ),
        (
            "another organization".into(),
            claims(&[("organization_id", json!(foreign))])?,
        ),
        (
            "expired bearer".into(),
            claims(&[
                ("iat", json!(NOW_SECONDS - 61)),
                ("exp", json!(NOW_SECONDS - 1)),
            ])?,
        ),
        (
            "a machine bearer".into(),
            machine_token(
                organization,
                "019f0000-0000-7000-8000-00000000c901",
                "019f0000-0000-7000-8000-00000000c902",
                NOW_SECONDS,
                NOW_SECONDS + 300,
            )?,
        ),
        (
            "a machine-audience bearer".into(),
            claims(&[("aud", json!(MACHINE_AUDIENCE))])?,
        ),
    ])
}

/// Flips one signature symbol, keeping the token decodable.
fn forge(token: &str) -> Result<String> {
    super::super::tamper_signature(token)
}
