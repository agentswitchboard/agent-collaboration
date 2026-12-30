//! The shared workspace-capability ticket scenarios on the real Worker (`sessions/DEL-23`): the
//! test bundle's custody routes provision, rotate and revoke the signing key inside the
//! organization's Durable Object, its controls hold a session after its snapshot or hold the
//! post-commit wake, and the Worker host evicts the object under open sockets; everything else
//! runs over the real person and machine links.
use super::person_link_edges::{WorkerdEdgeHost, WorkerdHold, run_on, with_host};
use super::support::{Fixture, ORG};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_link_protocol::{
    DataFrame, FrameDirection, LinkFrame, decode_text, encode_text,
    ticket_authority_feed::SubscribeTicketAuthority,
};
use collaboration_central_conformance::signin_fixtures::person_link::{
    RouterTicketScene, dial, open_router_ticket_scene, read,
};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    signin_fixtures::person_link::{
        ColdTicketAuthorityHost, TicketAuthorityHost,
        check_cold_central_rehydrates_open_feeds_across_eviction,
        check_ticket_feed_catch_up_carries_a_change_whose_wake_is_held,
        check_ticket_key_rotation_and_emergency_revocation_reach_open_feeds,
        check_workspace_capability_ticket_fences_and_reconnect_sync,
    },
};
use collaboration_central_core::ticket_key_custody::STAGE_INTERVAL_MS;
use collaboration_central_tokio::NativeMlDsa65;
use futures_util::SinkExt;
use reqwest_websocket::{Message, WebSocket};
use runtime_primitives::Clock as _;
use serde_json::{Value, json};

const KEK_ID: &str = "0195c1e0-0000-7000-8000-000000000001";
/// The central point a ticket authority session holds at after its snapshot.
const AFTER_TICKET_FEED_SNAPSHOT: &str = "afterTicketFeedSnapshot";

/// The scenario's KEK document: one write KEK.
pub(super) fn ticket_keks() -> String {
    format!(
        r#"[{{"kek_id":"{KEK_ID}","generation":1,"key_b64url":"{}","role":"write"}}]"#,
        URL_SAFE_NO_PAD.encode([0x33u8; 32]),
    )
}

/// As [`with_host`], on a bridge that can evict the organization's object, with the KEK
/// document bound as the Worker's secret so it outlives the eviction.
async fn with_evictable_host(
    check: impl AsyncFnOnce(&WorkerdEdgeHost) -> Result<()>,
) -> Result<()> {
    run_on(Fixture::new_evictable(&ticket_keks()).await, check).await
}

impl WorkerdEdgeHost {
    /// One custody route on the organization's object (`org`) or the KEK ledger (`ledger`).
    pub(super) async fn custody(&self, scope: &str, op: &str, body: &Value) -> Result<Value> {
        let target = match scope {
            "org" => format!("org/{ORG}"),
            _ => "ledger".to_owned(),
        };
        let response = self
            .public_client
            .post(format!(
                "{}/test-support/ticket-custody/{target}/{op}",
                self.inner.host.public_origin()
            ))
            .json(body)
            .send()
            .await?;
        if response.status() != 200 {
            return Err(format!("custody {scope}/{op}: HTTP {}", response.status()).into());
        }
        Ok(response.json().await?)
    }

    /// Holds both the organization's and the ledger's clocks at `unix_millis`.
    async fn hold_custody_clocks(&self, unix_millis: i64) -> Result<()> {
        let body = json!({ "unixMillis": unix_millis });
        self.custody("ledger", "set-clock", &body).await?;
        self.custody("org", "set-clock", &body).await?;
        Ok(())
    }

    fn now_ms(&self) -> i64 {
        self.inner.clock.now().unix_millis()
    }

    /// One workspace control that answers `true` once applied.
    async fn feed_control(&self, operation: &str) -> Result<()> {
        if !self
            .inner
            .runtime()
            .await
            .control::<bool>(operation, &())
            .await?
        {
            return Err(format!("the Worker did not apply {operation}").into());
        }
        Ok(())
    }
}

fn committed(outcome: Value, step: &str) -> Result<Value> {
    outcome
        .get("Ok")
        .cloned()
        .ok_or_else(|| format!("{step} was not committed: {outcome}").into())
}

impl TicketAuthorityHost for WorkerdEdgeHost {
    type Verifier = NativeMlDsa65;

    fn verifier(&self) -> &Self::Verifier {
        &NativeMlDsa65
    }

    /// Installs the KEK document and its floor, stages the key one stage interval before the
    /// scenario's time inside the Worker, then activates it at the scenario's time.
    async fn activate_ticket_signing_key(&self) -> Result<String> {
        self.custody(
            "org",
            "set-kek-doc",
            &json!({ "kekDocJson": ticket_keks() }),
        )
        .await?;
        self.hold_custody_clocks(self.now_ms() - STAGE_INTERVAL_MS)
            .await?;
        committed(
            self.custody("org", "sync-floor", &json!(null)).await?,
            "the KEK floor sync",
        )?;
        let kid = self.stage_ticket_signing_key().await?;
        self.activate_staged_ticket_signing_key(&kid).await?;
        Ok(kid)
    }

    async fn revoke_ticket_signing_key(&self, kid: &str) -> Result<()> {
        committed(
            self.custody("org", "revoke-key", &json!({ "kid": kid }))
                .await?,
            "the key revocation",
        )?;
        Ok(())
    }

    async fn stage_ticket_signing_key(&self) -> Result<String> {
        let now_ms = self.now_ms();
        self.hold_custody_clocks(now_ms - STAGE_INTERVAL_MS).await?;
        let staged = committed(
            self.custody("org", "stage-key", &json!({})).await?,
            "the key stage",
        )?;
        self.hold_custody_clocks(now_ms).await?;
        Ok(staged
            .get("kid")
            .and_then(Value::as_str)
            .ok_or("the staged key has no kid")?
            .to_owned())
    }

    async fn activate_staged_ticket_signing_key(&self, kid: &str) -> Result<()> {
        self.hold_custody_clocks(self.now_ms()).await?;
        committed(
            self.custody("org", "activate-key", &json!({ "kid": kid }))
                .await?,
            "the key activation",
        )?;
        Ok(())
    }

    async fn retire_ticket_signing_key(&self, kid: &str, retired_at_ms: i64) -> Result<()> {
        self.hold_custody_clocks(retired_at_ms).await?;
        let retired = self
            .custody("org", "retire-key", &json!({ "kid": kid }))
            .await;
        self.hold_custody_clocks(self.now_ms()).await?;
        committed(retired?, "the key retirement")?;
        Ok(())
    }

    async fn wake_ticket_feeds(&self) -> Result<()> {
        self.feed_control("wake-ticket-feeds").await
    }

    async fn hold_ticket_feed_wakes(&self) -> Result<()> {
        self.feed_control("hold-ticket-feed-wakes").await
    }

    async fn release_ticket_feed_wakes(&self) -> Result<()> {
        self.feed_control("release-ticket-feed-wakes").await
    }

    async fn hold_ticket_feed_after_snapshot(&self) -> Result<WorkerdHold> {
        let runtime = self.inner.runtime().await;
        if !runtime
            .control::<bool>("hold-central", &AFTER_TICKET_FEED_SNAPSHOT)
            .await?
        {
            return Err("the ticket feed snapshot hold was not armed".into());
        }
        Ok(WorkerdHold(runtime, AFTER_TICKET_FEED_SNAPSHOT))
    }
}

impl ColdTicketAuthorityHost for WorkerdEdgeHost {
    async fn heartbeat_witness_count(&self) -> Result<usize> {
        use super::super::workerd_host::c2_controls::WitnessPhase;
        Ok(self
            .inner
            .host
            .c2_witness(WitnessPhase::Heartbeat)
            .await?
            .len())
    }

    async fn evict_central(&self) -> Result<()> {
        self.inner
            .host
            .c2_evict(&self.inner.org)
            .await
            .map_err(|error| error.to_string())?;
        Ok(())
    }
}

/// A ticket for two workspaces, cut by each fence in turn, on the Worker's real links.
#[tokio::test]
async fn workerd_workspace_capability_ticket_fences_and_reconnect_sync() -> Result<()> {
    with_host(async |host| check_workspace_capability_ticket_fences_and_reconnect_sync(host).await)
        .await
}

/// A change committed between a session's snapshot and its `Ready`, with its wake held, on the
/// Worker's Router and daemon feeds.
#[tokio::test]
async fn workerd_ticket_authority_catch_up_carries_a_change_whose_wake_is_held() -> Result<()> {
    with_host(async |host| {
        check_ticket_feed_catch_up_carries_a_change_whose_wake_is_held(host).await
    })
    .await
}

/// Stage, grace, retirement and an emergency revocation reaching the Worker's open feeds.
#[tokio::test]
async fn workerd_ticket_authority_key_rotation_and_emergency_revocation() -> Result<()> {
    with_host(async |host| {
        check_ticket_key_rotation_and_emergency_revocation_reach_open_feeds(host).await
    })
    .await
}

/// The organization's object evicted under open feeds, then started cold by a same-link RPC.
#[tokio::test]
async fn workerd_ticket_authority_cold_object_rehydrates_open_feeds() -> Result<()> {
    with_evictable_host(async |host| {
        check_cold_central_rehydrates_open_feeds_across_eviction(host).await
    })
    .await
}

async fn open_machine(host: &WorkerdEdgeHost, scene: &RouterTicketScene) -> Result<WebSocket> {
    dial_machine(host, &scene.machine_link_url, &scene.machine_token).await
}

pub(super) async fn dial_machine(
    host: &WorkerdEdgeHost,
    url: &str,
    token: &str,
) -> Result<WebSocket> {
    let mut socket = dial(&host.public_client, url, token).await?;
    let Message::Text(text) = read(&mut socket, "Welcome").await? else {
        return Err("missing machine welcome".into());
    };
    if !matches!(
        decode_text(&text, FrameDirection::ToRouter)?,
        LinkFrame::Data(DataFrame::Welcome { .. })
    ) {
        return Err("wrong machine welcome".into());
    }
    Ok(socket)
}

async fn check_machine_attachment(host: &WorkerdEdgeHost, fault: &str) -> Result<()> {
    use collaboration_central_conformance::machine_link_boundary::register_mail_session;
    let scene = open_router_ticket_scene(host).await?;
    let store = host.inner.runtime().await;
    let mut socket = open_machine(host, &scene).await?;
    let address = workspace_ids::SessionRef {
        machine_id: scene.machine_id.clone(),
        session_id: "019f0000-0000-7000-8000-000000005400"
            .to_owned()
            .try_into()?,
    };
    let proof = register_mail_session(
        &mut socket,
        &host.inner.org,
        &address,
        async |statement| store.read(statement).await,
        async |batch| store.run_batch(batch).await,
    )
    .await?;
    let sync_id =
        "019f0000-0000-7000-8000-000000005401".parse::<workspace_ids::TicketAuthoritySyncId>()?;
    let subscribe = LinkFrame::Data(DataFrame::SubscribeTicketAuthority(
        SubscribeTicketAuthority {
            sync_id: sync_id.clone(),
            target_machine_id: scene.machine_id.clone(),
        },
    ));
    socket
        .send(Message::Text(encode_text(
            &subscribe,
            FrameDirection::ToCentral,
        )?))
        .await?;
    loop {
        let Message::Text(text) = read(&mut socket, "machine feed").await? else {
            return Err("link closed before Ready".into());
        };
        match decode_text(&text, FrameDirection::ToRouter)? {
            LinkFrame::Data(DataFrame::RevocationSyncChunk(chunk)) if chunk.sync_id == sync_id => {}
            LinkFrame::Data(DataFrame::RevocationSyncReady(ready)) if ready.sync_id == sync_id => {
                break;
            }
            _ => return Err("unexpected frame during sync".into()),
        }
    }
    if fault == "full-ticket-feed" {
        return check_full_attachment(&store).await;
    }
    use central_link_protocol::{LinkRequest, ReplyPayload, RequestPayload};
    use workspace_model::{
        Caller, WorkspaceAnswer, WorkspaceOperation, WorkspaceRequest, WorkspaceResult,
    };
    let name = "Closed socket write";
    let rows = || central_storage::Statement {
        sql: "SELECT workspace_id FROM directory_workspaces WHERE name=?",
        args: vec![central_storage::SqlValue::Text(name.to_owned())],
    };
    let create = LinkRequest::new(
        "019f0000-0000-7000-8000-000000005402".parse()?,
        Caller::Session(address),
        RequestPayload::Workspace(WorkspaceRequest {
            request_id: Some("019f0000-0000-7000-8000-000000005403".parse()?),
            workspace_id: None,
            operation: WorkspaceOperation::CreateWorkspace {
                name: name.to_owned().try_into()?,
            },
        }),
    )?
    .with_session_proof(proof);
    let write = encode_text(
        &LinkFrame::Data(DataFrame::Request {
            request: Box::new(create),
        }),
        FrameDirection::ToCentral,
    )?;
    if !store.read(rows()).await?.rows.is_empty() {
        return Err("workspace already exists before write".into());
    }
    host.feed_control(fault).await?;
    host.evict_central().await?;
    socket.send(Message::Text(write.clone())).await?;
    expect_resync_close(&mut socket).await?;

    let mut fresh = open_machine(host, &scene).await?;
    if !host
        .inner
        .runtime()
        .await
        .read(rows())
        .await?
        .rows
        .is_empty()
    {
        return Err("closed machine link created a workspace".into());
    }
    // The same request must create the workspace on a healthy connection.
    fresh.send(Message::Text(write)).await?;
    let Message::Text(text) = read(&mut fresh, "positive workspace reply").await? else {
        return Err("healthy socket did not answer".into());
    };
    let LinkFrame::Data(DataFrame::Reply { result, .. }) =
        decode_text(&text, FrameDirection::ToRouter)?
    else {
        return Err("expected a workspace reply".into());
    };
    if !matches!(*result, ReplyPayload::Workspace(ref reply) if matches!(reply.result,WorkspaceResult::Done(WorkspaceAnswer::WorkspaceCreated{..})))
        || store.read(rows()).await?.rows.len() != 1
    {
        return Err("positive control did not create exactly one workspace".into());
    }
    expect_clean_worker_logs(host)
}

async fn expect_resync_close(socket: &mut reqwest_websocket::WebSocket) -> Result<()> {
    match read(socket, "failed feed close").await? {
        Message::Close { code, reason }
            if u16::from(code) == 1011 && reason == "ticket authority resync" =>
        {
            Ok(())
        }
        _ => Err("expected ticket authority resync close 1011".into()),
    }
}

fn expect_clean_worker_logs(host: &WorkerdEdgeHost) -> Result<()> {
    if host
        .inner
        .host
        .captured_logs()
        .iter()
        .any(|line| line.contains("send() after close") || line.contains("Uncaught"))
    {
        return Err("worker exception during closed-socket dispatch".into());
    }
    Ok(())
}

#[tokio::test]
async fn workerd_legacy_feed_closes_before_workspace_write() -> Result<()> {
    with_evictable_host(async |host| check_machine_attachment(host, "legacy-ticket-feed").await)
        .await
}

#[tokio::test]
async fn workerd_future_feed_closes_before_workspace_write() -> Result<()> {
    with_evictable_host(async |host| check_machine_attachment(host, "future-ticket-feed").await)
        .await
}

async fn check_full_attachment(store: &super::super::workerd_host::RemoteRuntime) -> Result<()> {
    use central_link_protocol::{
        AttachmentGeneration, HandledMacCalls, MAX_SOCKET_MAC_CALL_ITEMS, MacCallDeliveryKey,
        MacCallKind, MacCapabilities, SOCKET_DIRECT_MAIL_LIMIT, SocketDirectMailOffers,
        SocketMacCallState,
    };
    let id = |i: usize| format!("019f0000-0000-7000-8000-{i:012x}");
    let mut calls = SocketMacCallState::default();
    let run = id(5).parse::<workspace_ids::RouterRunId>()?;
    calls.announce(MacCapabilities {
        handled_calls: HandledMacCalls::try_from(vec![MacCallKind::DeliverEnding])?,
    })?;
    for i in 0..MAX_SOCKET_MAC_CALL_ITEMS {
        calls
            .begin(MacCallDeliveryKey::Ending(
                id(200 + i).parse()?,
                run.clone(),
            ))
            .map_err(|_| "call ledger refused")?;
    }
    let mut mail = SocketDirectMailOffers::default();
    for i in 0..SOCKET_DIRECT_MAIL_LIMIT {
        mail.claim(
            &id(400 + i).parse()?,
            "2026-11-23T22:15:00Z".parse()?,
            Some(AttachmentGeneration::INITIAL),
        )
        .map_err(|_| "mail ledger refused")?;
    }
    let ids = [id(100)];
    store
        .control::<std::result::Result<(), String>>("full-ticket-feed", &(calls, mail, run, ids))
        .await??;
    Ok(())
}

#[tokio::test]
async fn workerd_full_ticket_feed_attachment_fits() -> Result<()> {
    with_evictable_host(async |host| check_machine_attachment(host, "full-ticket-feed").await).await
}

#[tokio::test]
async fn workerd_legacy_person_feed_closes_before_workspace_write() -> Result<()> {
    use central_link_protocol::{
        CentralLinkRpc, TypedCallResult,
        person_link_rpc::{
            CreateOrganizationWorkspace, CreateOrganizationWorkspaceResult,
            CreateOrganizationWorkspaceRpc,
        },
    };
    use collaboration_central_conformance::signin_fixtures::{
        NOW_SECONDS, Person, fresh_request_id,
        person_link::{PersonLinkEdgeHost, install_floors, person_link_bearer},
    };

    with_evictable_host(async |host| {
        host.stamp_organization().await?;
        install_floors(ORG, &async |path, body, _| host.post(path, body).await).await?;
        let owner = Person::owner(ORG, NOW_SECONDS)?;
        let connect = async || {
            dial(
                &host.public_client,
                &host.person_url(ORG),
                &person_link_bearer(&owner, NOW_SECONDS, 100, 140)?,
            )
            .await
        };
        let mut socket = connect().await?;
        let name = "Closed person socket write";
        let rows = || central_storage::Statement {
            sql: "SELECT workspace_id FROM directory_workspaces WHERE name=?",
            args: vec![central_storage::SqlValue::Text(name.to_owned())],
        };
        let operation = fresh_request_id(NOW_SECONDS)?;
        let correlation = "019f0000-0000-7000-8000-000000005405"
            .parse::<central_link_protocol::CorrelationId>()?;
        let create = LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: correlation.clone(),
            request: Box::new(CreateOrganizationWorkspaceRpc::request(
                fleet_rpc::Envelope {
                    target: host.inner.org.clone(),
                    body: CreateOrganizationWorkspace {
                        operation_id: operation.parse()?,
                        name: name.to_owned().try_into()?,
                        description: String::new().try_into()?,
                    },
                },
            )),
        });
        let write = encode_text(&create, FrameDirection::ToCentral)?;
        if !host
            .inner
            .runtime()
            .await
            .read(rows())
            .await?
            .rows
            .is_empty()
        {
            return Err("person workspace exists before write".into());
        }
        host.feed_control("legacy-person-ticket-feed").await?;
        host.evict_central().await?;
        socket.send(Message::Text(write.clone())).await?;
        expect_resync_close(&mut socket).await?;

        let mut fresh = connect().await?;
        let store = host.inner.runtime().await;
        if !store.read(rows()).await?.rows.is_empty() {
            return Err("closed person link created a workspace".into());
        }
        fresh.send(Message::Text(write)).await?;
        let Message::Text(text) = read(&mut fresh, "positive person write").await? else {
            return Err("healthy person socket did not answer".into());
        };
        let LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id,
            result,
        }) = decode_text(&text, FrameDirection::ToRouter)?
        else {
            return Err("expected typed create reply".into());
        };
        let TypedCallResult::Answered { reply } = *result else {
            return Err("person create was not answered".into());
        };
        let answer =
            CreateOrganizationWorkspaceRpc::take_reply(reply).ok_or("wrong person reply")?;
        if correlation_id != correlation
            || answer.target != host.inner.org
            || !matches!(answer.body, CreateOrganizationWorkspaceResult::Created {workspace}
                if workspace.workspace_id.as_str() == operation && workspace.name.as_str() == name)
            || store.read(rows()).await?.rows
                != vec![vec![central_storage::SqlValue::Text(operation)]]
        {
            return Err(
                "healthy person link did not create the requested workspace exactly once".into(),
            );
        }
        expect_clean_worker_logs(host)
    })
    .await
}

#[tokio::test]
async fn workerd_legacy_machine_feed_closes_before_subscribe() -> Result<()> {
    with_evictable_host(async |host| {
        let scene = open_router_ticket_scene(host).await?;
        let mut socket = open_machine(host, &scene).await?;
        let subscribe = LinkFrame::Data(DataFrame::SubscribeTicketAuthority(
            SubscribeTicketAuthority {
                sync_id: "019f0000-0000-7000-8000-000000005406".parse()?,
                target_machine_id: scene.machine_id,
            },
        ));
        host.feed_control("legacy-ticket-feed").await?;
        host.evict_central().await?;
        socket
            .send(Message::Text(encode_text(
                &subscribe,
                FrameDirection::ToCentral,
            )?))
            .await?;
        expect_resync_close(&mut socket).await?;
        // A subsequent turn on the same object gives the waking handler a chance to finish.
        host.feed_control("wake-ticket-feeds").await?;
        expect_clean_worker_logs(host)
    })
    .await
}

#[tokio::test]
async fn live_sync_restores_subscription_after_eviction() -> Result<()> {
    with_evictable_host(async |host| {
        collaboration_central_conformance::signin_fixtures::person_link::live_sync::restored(
            host,
            async || host.evict_central().await,
        )
        .await
    })
    .await
}
