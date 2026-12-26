//! Public initialization entry points for one ACP provider connection.

#[cfg(any(test, feature = "test-observation"))]
use super::Duration;
use super::{
    AcpRequestPayloads, AcpRequestPolicy, AgentSessionClient, Arc, ExternalProviderLaunch,
    ExternalProviderRuntimeError, INITIALIZE_TIMEOUT, SessionEventSink, StartWait,
};

pub(super) fn provider_protocol_admission(
    response: agent_client_protocol::schema::v1::InitializeResponse,
    steer_wire: crate::SteerWire,
) -> Result<
    (
        super::ExternalProviderAdmission,
        crate::ProviderCapabilityReport,
    ),
    ExternalProviderRuntimeError,
> {
    use agent_client_protocol::schema::ProtocolVersion;
    if response.protocol_version != ProtocolVersion::V1 {
        return Err(ExternalProviderRuntimeError::UnsupportedProtocol {
            actual: crate::AcpProtocolVersion::from_sdk(response.protocol_version),
        });
    }
    let report = crate::ProviderCapabilityReport::from_initialize(&response, steer_wire);
    let admission = super::ExternalProviderAdmission {
        runtime_name: response.agent_info.as_ref().map(|info| info.name.clone()),
        runtime_version: response
            .agent_info
            .as_ref()
            .map(|info| info.version.clone()),
        supports_load: response.agent_capabilities.load_session,
        supports_mcp_http: response.agent_capabilities.mcp_capabilities.http,
        supports_steering: report.supports_steering,
    };
    Ok((admission, report))
}

impl<P: AcpRequestPayloads> AgentSessionClient<P> {
    /// Native model-setting proof uses the production transport and picker
    /// negotiation without injecting an unrelated collaboration MCP server.
    #[cfg(feature = "test-observation")]
    pub async fn initialize_with_model_picker(
        launch: ExternalProviderLaunch,
        model_picker: crate::ProviderModelPicker,
        request_policy: Arc<AcpRequestPolicy<P>>,
        event_sink: Arc<dyn SessionEventSink>,
        behavior: Arc<dyn crate::ProviderBehavior>,
    ) -> Result<Self, ExternalProviderRuntimeError> {
        Self::initialize_with_timeout_and_mcp_servers(
            launch,
            model_picker,
            StartWait::AtMost(INITIALIZE_TIMEOUT),
            crate::mcp_http_server::RouterMcpServers::default(),
            request_policy,
            event_sink,
            behavior,
            Arc::new(router_clock::SystemRuntimeClock::new()),
        )
        .await
    }

    pub async fn initialize(
        launch: ExternalProviderLaunch,
        request_policy: Arc<AcpRequestPolicy<P>>,
        event_sink: Arc<dyn SessionEventSink>,
        behavior: Arc<dyn crate::ProviderBehavior>,
    ) -> Result<Self, ExternalProviderRuntimeError> {
        Self::initialize_with_clock(
            launch,
            request_policy,
            event_sink,
            behavior,
            Arc::new(router_clock::SystemRuntimeClock::new()),
        )
        .await
    }

    pub async fn initialize_with_clock(
        launch: ExternalProviderLaunch,
        request_policy: Arc<AcpRequestPolicy<P>>,
        event_sink: Arc<dyn SessionEventSink>,
        behavior: Arc<dyn crate::ProviderBehavior>,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Result<Self, ExternalProviderRuntimeError> {
        Self::initialize_with_timeout_and_mcp_servers(
            launch,
            crate::ProviderModelPicker::Standard,
            StartWait::AtMost(INITIALIZE_TIMEOUT),
            crate::mcp_http_server::RouterMcpServers::default(),
            request_policy,
            event_sink,
            behavior,
            clock,
        )
        .await
    }

    /// A connection whose every session is configured with `mcp_servers`.
    pub async fn initialize_with_mcp_http(
        launch: ExternalProviderLaunch,
        model_picker: crate::ProviderModelPicker,
        mcp_servers: Vec<crate::McpHttpServer>,
        request_policy: Arc<AcpRequestPolicy<P>>,
        event_sink: Arc<dyn SessionEventSink>,
        behavior: Arc<dyn crate::ProviderBehavior>,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Result<Self, ExternalProviderRuntimeError> {
        Self::initialize_with_timeout_and_mcp_servers(
            launch,
            model_picker,
            StartWait::AtMost(INITIALIZE_TIMEOUT),
            crate::mcp_http_server::RouterMcpServers::new(mcp_servers),
            request_policy,
            event_sink,
            behavior,
            clock,
        )
        .await
    }

    /// The same connection, with what ends the wait for the program given by the caller.
    #[expect(
        clippy::too_many_arguments,
        reason = "The connection's inputs, passed through to the transport initializer."
    )]
    pub async fn initialize_with_mcp_http_and_wait(
        launch: ExternalProviderLaunch,
        model_picker: crate::ProviderModelPicker,
        start_wait: StartWait,
        mcp_servers: Vec<crate::McpHttpServer>,
        request_policy: Arc<AcpRequestPolicy<P>>,
        event_sink: Arc<dyn SessionEventSink>,
        behavior: Arc<dyn crate::ProviderBehavior>,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Result<Self, ExternalProviderRuntimeError> {
        Self::initialize_with_timeout_and_mcp_servers(
            launch,
            model_picker,
            start_wait,
            crate::mcp_http_server::RouterMcpServers::new(mcp_servers),
            request_policy,
            event_sink,
            behavior,
            clock,
        )
        .await
    }

    #[cfg(any(test, feature = "test-observation"))]
    pub async fn initialize_with_timeout(
        launch: ExternalProviderLaunch,
        initialize_timeout: Duration,
        request_policy: Arc<AcpRequestPolicy<P>>,
        event_sink: Arc<dyn SessionEventSink>,
        behavior: Arc<dyn crate::ProviderBehavior>,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Result<Self, ExternalProviderRuntimeError> {
        Self::initialize_with_timeout_and_mcp_servers(
            launch,
            crate::ProviderModelPicker::Standard,
            StartWait::AtMost(initialize_timeout),
            crate::mcp_http_server::RouterMcpServers::default(),
            request_policy,
            event_sink,
            behavior,
            clock,
        )
        .await
    }
}

impl<P: AcpRequestPayloads> AgentSessionClient<P> {
    /// A connection to an in-process agent, for scenario tests (design note
    /// §11.8): the same connection as `initialize`, over the client's end of
    /// a duplex pair, with `agent` serving the other end, instead of a
    /// process's stdio. Test support only.
    #[cfg(feature = "test-support")]
    pub async fn initialize_in_process(
        connection: tokio::io::DuplexStream,
        agent: tokio::task::JoinHandle<()>,
        request_policy: Arc<AcpRequestPolicy<P>>,
        event_sink: Arc<dyn SessionEventSink>,
        behavior: Arc<dyn crate::ProviderBehavior>,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Result<Self, ExternalProviderRuntimeError> {
        Self::initialize_over_transport(
            super::provider_transport::ProviderTransport::in_process(connection, agent),
            crate::ProviderPersistenceTarget::Unspecified,
            crate::ProviderModelPicker::Standard,
            StartWait::AtMost(INITIALIZE_TIMEOUT),
            crate::mcp_http_server::RouterMcpServers::default(),
            request_policy,
            event_sink,
            behavior,
            clock,
        )
        .await
    }
}
