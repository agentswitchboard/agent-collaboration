//! The `/mcp/session` read and command test rig (`mac-cutover/DEL-15`, `mac-cutover/DEL-16`): a
//! real listener over a real synced ticket authority feed (or an unsynced one), real local owner
//! proofs, a real session log, the reader pool and, when a case asks, a command owner over the
//! same log, with the normal MCP headers on every call.

use std::sync::Arc;

use collaboration_contracts::SessionMcpTokenAuthenticator;
use collaboration_protocol::McpEndpoint;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde_json::{Value, json};
use switchboard_session_calls::{PageRequest, PageSelector, ReadContractVersion};
use switchboard_session_command_service::SessionCommandService;
use switchboard_session_read_service::ReadLimits;
use switchboard_session_read_service::test_support::OneSessionReader;
use switchboard_ticket_authority::LocalOwnerProofAuthority;

use crate::api_test_harness::{ServedApi, TEST_PROTOCOL_VERSION, api_config, test_identity};
use crate::read_ticket_fixture::{MACHINE, NOW_MS, OWNER, ReadTicketFixture, workspace};
use crate::{SessionReadAdmission, SessionReadServing};

/// The saved records the Host would give a load: here, the reader's one session.
pub(super) struct SavedSessionRecords(crate::SavedLoad);

impl crate::SavedSessionLoads for SavedSessionRecords {
    fn saved_load<'call>(
        &'call self,
        session_id: &'call workspace_ids::SessionId,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<crate::SavedLoad>> + Send + 'call>>
    {
        let found = (String::from(self.0.target.session_id.clone()) == session_id.as_str())
            .then(|| self.0.clone());
        Box::pin(async move { found })
    }
}

pub(super) fn saved_record(session: &OneSessionReader) -> crate::SavedLoad {
    crate::SavedLoad {
        target: serde_json::from_value(json!({
            "endpoint": {"serviceId": "019abcde-f001-7a23-8b45-6789abcdef20", "endpointId": "claude-local"},
            "sessionId": session.address().session_id.as_str(),
        }))
        .expect("target"),
        working_directory: "/fixture/project".to_owned().try_into().expect("directory"),
        requested_policy: collaboration_protocol::ProviderRequestedPolicy {
            access: collaboration_protocol::RouterAccess::WriteRestricted,
        },
    }
}

/// The session the reader holds is bound to workspace 2; the other person reads only workspace 1.
pub(super) struct ReadRig {
    pub(super) feed: ReadTicketFixture,
    pub(super) proofs: LocalOwnerProofAuthority,
    pub(super) session: OneSessionReader,
    pub(super) api: ServedApi,
    pub(super) http: reqwest::Client,
    _directory: tempfile::TempDir,
}

impl ReadRig {
    pub(super) async fn open() -> Self {
        Self::open_with(None).await
    }

    pub(super) async fn open_with(proxy: Option<crate::ProxyAuthority>) -> Self {
        Self::open_configured(ReadTicketFixture::synced(160), proxy, ReadLimits::default()).await
    }

    /// A rig over `feed`, whose read service holds every reader to `limits`.
    pub(super) async fn open_configured(
        feed: ReadTicketFixture,
        proxy: Option<crate::ProxyAuthority>,
        limits: ReadLimits,
    ) -> Self {
        Self::open_serving(feed, proxy, limits, Some(2), None, |_, _| None).await
    }

    /// A rig over `feed` whose one session is bound to workspace `bound_to` (or to none, which
    /// only the local owner reaches), taking agents' `Bearer` sessions from `agent_tokens` and
    /// serving the command owner `commands` makes over the session.
    pub(super) async fn open_serving(
        feed: ReadTicketFixture,
        proxy: Option<crate::ProxyAuthority>,
        limits: ReadLimits,
        bound_to: Option<u16>,
        agent_tokens: Option<Arc<dyn SessionMcpTokenAuthenticator>>,
        commands: impl FnOnce(&OneSessionReader, &ReadTicketFixture) -> Option<SessionCommandService>,
    ) -> Self {
        let directory = tempfile::tempdir().expect("tempdir");
        let bound_to = bound_to.map(|index| workspace(index).parse().expect("workspace"));
        let session = OneSessionReader::open_bound_to(
            directory.path(),
            MACHINE.parse().expect("machine"),
            bound_to.as_ref(),
            Arc::clone(feed.gate.gate()),
            feed.clock.clone(),
            limits,
        )
        .await
        .expect("session log");
        let commands = commands(&session, &feed);
        let readers = crate::ReadConnectionPool::new(
            session.service(),
            MACHINE.parse().expect("machine"),
            feed.clock.clone(),
            crate::ReaderPoolLimits {
                idle_after: limits.pin_lifetime,
                readers: limits.pins_total,
            },
        );
        let proofs = LocalOwnerProofAuthority::new(501).expect("proof key");
        let mut config = api_config(test_identity().build(), directory.path());
        config.mcp_token_authenticator = agent_tokens;
        config.session_read = Some(SessionReadServing {
            admission: SessionReadAdmission::new(
                Arc::clone(&feed.gate),
                ReadTicketFixture::binding(),
                proofs.verifier(),
                MACHINE.parse().expect("machine"),
                feed.clock.clone(),
            ),
            readers: Arc::new(readers),
            loads: Arc::new(SavedSessionRecords(saved_record(&session))),
            local_owner: collaboration_protocol::ProviderIdentity::try_human(
                "fixture-owner".to_owned(),
            )
            .expect("owner identity"),
            commands,
        });
        let api = ServedApi::tcp_with_proxy_authority(&config, "127.0.0.1:0", None, proxy).await;
        Self {
            feed,
            proofs,
            session,
            api,
            http: reqwest::Client::new(),
            _directory: directory,
        }
    }

    pub(super) fn owner_proof(&self) -> String {
        self.proofs
            .issuer()
            .issue(
                &MACHINE.parse().expect("machine"),
                &OWNER.parse().expect("owner"),
                NOW_MS,
            )
            .expect("proof")
    }

    pub(super) fn page_arguments(&self) -> Value {
        serde_json::to_value(PageRequest {
            address: self.session.address().clone(),
            selector: PageSelector::Newest,
            limit: 5.try_into().expect("limit"),
            max_bytes: (1_u32 << 20).try_into().expect("bytes"),
            read_version: ReadContractVersion::FIRST,
        })
        .expect("page request")
    }

    pub(super) fn request(
        &self,
        tool: &str,
        arguments: &Value,
        headers: &[(&str, String)],
    ) -> reqwest::RequestBuilder {
        let body = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        }))
        .expect("body");
        let mut request = self
            .http
            .post(self.api.url(McpEndpoint::Session))
            .body(body);
        // The normal MCP headers, each replaced by the case's own value when it names one.
        for (name, value) in [
            (CONTENT_TYPE.as_str(), "application/json"),
            (ACCEPT.as_str(), "application/json, text/event-stream"),
            ("mcp-protocol-version", TEST_PROTOCOL_VERSION),
        ] {
            if !headers
                .iter()
                .any(|(given, _)| given.eq_ignore_ascii_case(name))
            {
                request = request.header(name, value);
            }
        }
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        request
    }

    /// Status, content type and body of one read tool call.
    pub(super) async fn call(
        &self,
        tool: &str,
        arguments: &Value,
        headers: &[(&str, String)],
    ) -> (u16, String, String) {
        let response = self
            .request(tool, arguments, headers)
            .send()
            .await
            .expect("POST");
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        (status, content_type, response.text().await.expect("body"))
    }
}

/// One refused read: what it is, its arguments and its headers.
pub(super) type RefusalCase<'header> = (&'static str, Value, Vec<(&'header str, String)>);

pub(super) fn ticket(token: &str) -> (&'static str, String) {
    (AUTHORIZATION.as_str(), format!("SwitchboardTicket {token}"))
}

pub(super) fn structured(body: &str) -> Value {
    let message: Value = serde_json::from_str(body).expect("JSON-RPC");
    message["result"]["structuredContent"].clone()
}
