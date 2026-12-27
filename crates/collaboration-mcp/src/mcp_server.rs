//! The collaboration MCP server: one stateless handler per request over the typed application.
//!
//! Tools call `CollaborationApplication` in process. The conversation tools that open carrier
//! sessions (create, load, prompt, cancel, create-and-prompt and bounded observation) run the
//! carrier clients in the Host over the same application.
use crate::collaboration_api_router::{CallAdmission, CollaborationApiConfig, ListenerTrust};
use crate::native_schema_definitions::NativeSchemaDefinitions;
use crate::tool_call_registry::CallEndedEarly;
use collaboration_client::{
    BoundedObservationRequest, BoundedObservationResult, ClientError, ConversationCancelInput,
    ConversationClient, ConversationClientError, ConversationCreatePromptOutcome,
    ConversationOperationResult, OperationEffect, operation_failure_from_client_error,
};
use collaboration_protocol::{
    ConversationCloseRequest, ConversationCreateOutcome, ConversationOperationSubmission,
    ConversationResumeRequest, EndpointInventory, InstallationIdentity, McpEndpoint,
    NativeInspectParams, NativeInspectResult, NativeInterruptParams, NativeInterruptResult,
    NativeRenameParams, NativeRenameResult, NativeSessionListParams, NativeSessionListResult,
    OperationId, ProviderInspectFailure, ProviderSessionInspectRequest,
    ProviderSessionInspectResult, ProviderSessionListParams, ProviderSessionListResult,
    ProviderSettingsAcceptRequest, ProviderSettingsFailure, ProviderSettingsResult,
    ProviderSettingsSetRequest, router_build_warning,
};
use collaboration_service::CollaborationApplication;
use collaboration_service::collaboration_application::API_RESULT_BUDGET;
use rmcp::{
    ServerHandler,
    handler::server::router::tool::ToolRoute,
    handler::server::{router::tool::ToolRouter, tool::ToolCallContext, wrapper::Parameters},
    model::{
        CacheScope, CallToolRequestParams, CallToolResponse, CallToolResult, Implementation,
        InitializeRequestParams, InitializeResult, ListToolsResult, PaginatedRequestParams,
        ServerCapabilities, ServerConfig, Tool,
    },
    schemars, tool, tool_router,
};
use serde::Deserialize;
use std::{sync::Arc, time::Duration};

mod application_tool_results;
pub(crate) mod caller_auth;
mod carrier_tools;
mod catalog_descriptions;
mod connector_http;
mod conversation_operation_tools;
mod conversation_tool_requests;
mod conversation_tool_results;
mod coordination_approval_tools;
mod coordination_keep_warm_tools;
mod coordination_schedule_tools;
mod guarded_release;
mod interaction_tools;
mod link_tools;
mod message_tools;
mod named_caller;
mod notice_tools;
#[cfg(test)]
#[path = "mcp_server/provider_observation_schema_test.rs"]
mod provider_observation_schema_test;
mod read_connection_pool;
mod result_converters;
mod schema_binding;
mod session_command_tools;
mod session_read_http;
mod session_read_loads;
mod session_read_tools;
mod session_tools;
pub(crate) use connector_http::{ConnectorEndpoint, serve_connectors};
pub use read_connection_pool::{ReadConnectionPool, ReaderPoolLimits};
pub(crate) use session_read_http::{
    SessionReadIntercept, is_intercepted_session_tool_call, serve_session_reads,
};
pub use session_read_loads::{SavedLoad, SavedSessionLoads};
#[cfg(test)]
pub(crate) use session_read_tools::FOLLOW_FRAME_NOTIFICATION as FOLLOW_FRAME_NOTIFICATION_FOR_TESTS;
pub use session_read_tools::SessionReadServing;
mod tool_output_contract;
mod wake_tools;
pub(crate) use application_tool_results::call_abandoned_at_shutdown;
use application_tool_results::{
    application_result, caller_cancelled, operation_failure_result, success_result,
    typed_failure_result,
};
use catalog_descriptions::operation_description;
use conversation_operation_tools::register_conversation_operation_tools;
use conversation_tool_requests::{
    ConversationCreatePromptToolRequest, ConversationCreateToolRequest,
    ConversationLoadToolRequest, ConversationPromptToolRequest,
};
#[cfg(test)]
use conversation_tool_results::common_prompt_tool_result;
use conversation_tool_results::{
    conversation_call_cancelled, conversation_create_tool_result, conversation_tool_result,
};
pub(crate) use result_converters::structured_tool_error;
use result_converters::{
    failure, operation_error_result, structured_argument_refusal, structured_result,
    validation_failure,
};
use schema_binding::bind_native_schema_refs;
use tool_output_contract::{McpToolError, McpToolOutput};

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct EmptyToolInput {}

/// Calls between this Mac's own programs. They are served and never listed.
const UNLISTED_TOOLS: [&str; 2] = ["codex_account_folders", "codex_session_server"];

/// One endpoint's tools, routed and with their schemas bound once; every server copy for that
/// endpoint offers exactly these.
pub(crate) struct ToolSurface {
    endpoint: McpEndpoint,
    router: ToolRouter<CollaborationMcpServer>,
    tools: Vec<Tool>,
    re2_tools: Vec<Tool>,
}

impl ToolSurface {
    pub(crate) fn new(
        endpoint: McpEndpoint,
        native_definitions: Option<&NativeSchemaDefinitions>,
    ) -> Self {
        let router = endpoint_tool_router(endpoint);
        let mut tools = resolve_tool_schemas(
            &router,
            native_definitions.map(NativeSchemaDefinitions::definitions),
        );
        tools.retain(|tool| !UNLISTED_TOOLS.contains(&tool.name.as_ref()));
        // The session read and command tools are answered in front of the MCP library, so they
        // take only read credentials. The read tools' and the body range read's replies are
        // handed over inside the revocation gate's lock; the other command tools' replies, which
        // can carry session content such as a pulled-back prompt, go out as the command's effect
        // left them, after the command owner's own checks. They are listed here all the same.
        if endpoint == McpEndpoint::Session {
            tools.extend(session_read_tools::read_tool_catalog());
            tools.extend(session_command_tools::command_tool_catalog());
        }
        crate::tool_hints::annotate_tools(&mut tools);
        let mut re2_tools = tools.clone();
        collaboration_client::re2_schema_patterns::rewrite_tools_for_re2(&mut re2_tools);
        Self {
            endpoint,
            router,
            tools,
            re2_tools,
        }
    }

    #[cfg(test)]
    pub(crate) fn tools(&self) -> &[Tool] {
        &self.tools
    }
}

/// The tools `endpoint` serves, and no other group's: the one authority on which endpoint a
/// tool belongs to.
fn endpoint_tool_router(endpoint: McpEndpoint) -> ToolRouter<CollaborationMcpServer> {
    match endpoint {
        McpEndpoint::Session => {
            let mut router = CollaborationMcpServer::session_tool_router()
                + CollaborationMcpServer::provider_control_tool_router()
                + CollaborationMcpServer::carrier_tool_router();
            register_conversation_operation_tools(&mut router);
            router
        }
        McpEndpoint::Coordination => {
            CollaborationMcpServer::message_tool_router()
                + CollaborationMcpServer::notice_tool_router()
                + CollaborationMcpServer::wake_tool_router()
                + CollaborationMcpServer::schedule_tool_router()
                + CollaborationMcpServer::keep_warm_tool_router()
                + CollaborationMcpServer::approval_tool_router()
        }
        McpEndpoint::Workspace => CollaborationMcpServer::link_tool_router(),
        // The Portal's tools are relayed in front of the MCP library; the Router has none here.
        McpEndpoint::Connectors => ToolRouter::new(),
    }
}

/// The names of every tool `endpoint` serves, read from the same routers the
/// endpoints are built from: the closed catalog a harness may trust as the
/// Router's own tools on that endpoint.
#[must_use]
pub fn endpoint_tool_names(endpoint: McpEndpoint) -> Vec<String> {
    let mut names: Vec<String> = endpoint_tool_router(endpoint)
        .list_all()
        .into_iter()
        .filter(|tool| !UNLISTED_TOOLS.contains(&tool.name.as_ref()))
        .map(|tool| tool.name.to_string())
        .chain(intercepted_tools_served_on(endpoint).map(str::to_owned))
        .collect();
    names.sort();
    names
}

/// The endpoint that serves `tool`, read from the same routers the endpoints are built from.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn endpoint_serving(tool: &str) -> Option<McpEndpoint> {
    McpEndpoint::WITH_ROUTER_TOOLS.into_iter().find(|endpoint| {
        endpoint_tool_router(*endpoint).has_route(tool)
            || intercepted_tools_served_on(*endpoint).any(|served| served == tool)
    })
}

/// The session read and command tools `endpoint` serves in front of the MCP library: all of
/// them on `/mcp/session`, none elsewhere.
fn intercepted_tools_served_on(endpoint: McpEndpoint) -> impl Iterator<Item = &'static str> {
    let (reads, commands): (
        &[crate::session_read_admission::SessionReadTool],
        &[session_command_tools::SessionCommandTool],
    ) = match endpoint {
        McpEndpoint::Session => (
            &session_read_tools::SERVED_READ_TOOLS,
            &session_command_tools::SessionCommandTool::ALL,
        ),
        McpEndpoint::Coordination | McpEndpoint::Workspace | McpEndpoint::Connectors => (&[], &[]),
    };
    reads
        .iter()
        .map(|tool| tool.name())
        .chain(commands.iter().map(|tool| tool.name()))
}

/// The MCP server name an endpoint reports at initialize.
const fn server_name(endpoint: McpEndpoint) -> &'static str {
    match endpoint {
        McpEndpoint::Session => "codex-router-session",
        McpEndpoint::Coordination => "codex-router-coordination",
        McpEndpoint::Workspace => "codex-router-workspace",
        McpEndpoint::Connectors => "codex-router-connectors",
    }
}

/// The handler rmcp builds for each request. It holds the Router's application; its tool
/// calls run through the listener's registry, so shutdown can stop and join them.
#[derive(Clone)]
pub(crate) struct CollaborationMcpServer {
    surface: Arc<ToolSurface>,
    application: CollaborationApplication,
    service_directory: std::path::PathBuf,
    /// How the carrier tools reach the Router: in process, with carrier sockets in this
    /// service directory.
    carrier_access: collaboration_client::CollaborationAccess,
    router_executable_check: Arc<dyn crate::RouterExecutableCheck>,
    /// The listener's running calls, which its shutdown aborts and joins.
    tool_calls: crate::tool_call_registry::ToolCallRegistry,
    /// Optional Hop 1 per-session bearer token authenticator used to reject
    /// bearerless impersonation of token-bound sessions on coordination/workspace tools.
    mcp_token_authenticator: Option<Arc<dyn collaboration_contracts::SessionMcpTokenAuthenticator>>,
    /// Whom the listener this server copy is served on believes without a credential.
    trust: ListenerTrust,
}

impl CollaborationMcpServer {
    pub(crate) fn new(
        config: &CollaborationApiConfig,
        surface: Arc<ToolSurface>,
        tool_calls: crate::tool_call_registry::ToolCallRegistry,
        trust: ListenerTrust,
    ) -> Self {
        Self {
            surface,
            application: config.application.clone(),
            service_directory: config.service_directory.clone(),
            carrier_access: carrier_access(&config.application, &config.service_directory),
            router_executable_check: Arc::clone(&config.router_executable_check),
            tool_calls,
            mcp_token_authenticator: config.mcp_token_authenticator.clone(),
            trust,
        }
    }

    pub(super) fn create_carrier_access(
        &self,
        authenticated: Option<(
            collaboration_contracts::AuthenticatedSessionCreator,
            Option<collaboration_protocol::WorkspaceId>,
        )>,
    ) -> collaboration_client::CollaborationAccess {
        match authenticated {
            Some((creator, workspace)) => collaboration_client::CollaborationAccess::local(
                &self.service_directory,
                Arc::new(
                    crate::local_collaboration::ApplicationCollaboration::for_authenticated_session_create(
                        self.application.clone(),
                        creator,
                        workspace,
                    ),
                ),
            ),
            None => self.carrier_access.clone(),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_application(
        application: CollaborationApplication,
        service_directory: std::path::PathBuf,
    ) -> Self {
        Self {
            surface: Arc::new(ToolSurface::new(McpEndpoint::Session, None)),
            carrier_access: carrier_access(&application, &service_directory),
            service_directory,
            application,
            router_executable_check: Arc::new(crate::FixedRouterExecutableRelation(
                collaboration_protocol::RouterExecutableRelation::Match,
            )),
            tool_calls: crate::tool_call_registry::ToolCallRegistry::new(
                tokio_util::sync::CancellationToken::new(),
            ),
            mcp_token_authenticator: None,
            trust: ListenerTrust::OwnerSocket,
        }
    }

    /// A session-endpoint server over a Router with no stores, for tests that call its tool
    /// methods directly.
    #[cfg(test)]
    pub(crate) fn catalog_only() -> Self {
        Self::for_application(
            (crate::api_test_harness::test_identity()).build(),
            std::env::temp_dir(),
        )
    }

    /// Every endpoint's resolved tools, for tests that read one tool's schema wherever it
    /// is served.
    #[cfg(test)]
    pub(crate) fn every_endpoint_tools() -> Vec<Tool> {
        McpEndpoint::WITH_ROUTER_TOOLS
            .into_iter()
            .flat_map(|endpoint| ToolSurface::new(endpoint, None).tools)
            .collect()
    }
}

fn carrier_access(
    application: &CollaborationApplication,
    service_directory: &std::path::Path,
) -> collaboration_client::CollaborationAccess {
    collaboration_client::CollaborationAccess::local(
        service_directory,
        Arc::new(crate::local_collaboration::ApplicationCollaboration::new(
            application.clone(),
        )),
    )
}

fn resolve_tool_schemas(
    router: &ToolRouter<CollaborationMcpServer>,
    native_definitions: Option<&serde_json::Map<String, serde_json::Value>>,
) -> Vec<Tool> {
    router
        .list_all()
        .into_iter()
        .map(|mut tool| {
            let mut input = serde_json::Value::Object((*tool.input_schema).clone());
            bind_native_schema_refs(&mut input, native_definitions);
            if let serde_json::Value::Object(fields) = input {
                tool.input_schema = Arc::new(fields);
            }
            if let Some(schema) = &tool.output_schema {
                let mut output = serde_json::Value::Object((**schema).clone());
                bind_native_schema_refs(&mut output, native_definitions);
                normalize_boolean_json_schemas(&mut output);
                let success_description = output
                    .pointer("/anyOf/0/$ref")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|reference| reference.strip_prefix('#'))
                    .and_then(|pointer| output.pointer(pointer))
                    .and_then(|success| success.get("description"))
                    .cloned();
                if let serde_json::Value::Object(mut fields) = output {
                    if let Some(description) = success_description {
                        fields.insert("description".to_owned(), description);
                    }
                    fields
                        .entry("type".to_owned())
                        .or_insert_with(|| serde_json::Value::String("object".to_owned()));
                    tool.output_schema = Some(Arc::new(fields));
                }
            }
            tool
        })
        .collect()
}

fn normalize_boolean_json_schemas(schema: &mut serde_json::Value) {
    match schema {
        serde_json::Value::Bool(true) => {
            *schema = serde_json::Value::Object(serde_json::Map::new());
        }
        serde_json::Value::Bool(false) => {
            *schema = serde_json::json!({"not": {}});
        }
        serde_json::Value::Object(fields) => {
            for keyword in [
                "additionalItems",
                "additionalProperties",
                "contains",
                "contentSchema",
                "else",
                "if",
                "items",
                "not",
                "propertyNames",
                "then",
                "unevaluatedItems",
                "unevaluatedProperties",
            ] {
                if let Some(subschema) = fields.get_mut(keyword) {
                    normalize_schema_or_schema_array(subschema);
                }
            }
            for keyword in ["allOf", "anyOf", "oneOf", "prefixItems"] {
                if let Some(serde_json::Value::Array(subschemas)) = fields.get_mut(keyword) {
                    for subschema in subschemas {
                        normalize_boolean_json_schemas(subschema);
                    }
                }
            }
            for keyword in [
                "$defs",
                "definitions",
                "dependentSchemas",
                "patternProperties",
                "properties",
            ] {
                if let Some(serde_json::Value::Object(subschemas)) = fields.get_mut(keyword) {
                    for subschema in subschemas.values_mut() {
                        normalize_boolean_json_schemas(subschema);
                    }
                }
            }
        }
        _ => {}
    }
}

fn normalize_schema_or_schema_array(schema: &mut serde_json::Value) {
    if let serde_json::Value::Array(subschemas) = schema {
        for subschema in subschemas {
            normalize_boolean_json_schemas(subschema);
        }
    } else {
        normalize_boolean_json_schemas(schema);
    }
}

/// How Antigravity names itself on every HTTP request. The server keeps nothing between
/// requests, so the `clientInfo` of an earlier initialize is not there when tools are listed.
const ANTIGRAVITY_USER_AGENT_PREFIX: &[u8] = b"antigravity-client/";

/// Whether the listed schemas must hold only patterns RE2 can read: the address asks for them,
/// or the client is Antigravity, which cannot read the usual form
/// (docs/upstream-workarounds/uw-20-antigravity-re2-tool-schema-patterns.md).
fn requests_re2_schema_patterns(
    context: &rmcp::service::RequestContext<rmcp::service::RoleServer>,
) -> bool {
    context
        .extensions
        .get::<http::request::Parts>()
        .is_some_and(|parts| {
            parts.uri.query().is_some_and(|query| {
                query
                    .split('&')
                    .any(|parameter| parameter == "schemaPatterns=re2")
            }) || parts
                .headers
                .get(http::header::USER_AGENT)
                .is_some_and(|agent| agent.as_bytes().starts_with(ANTIGRAVITY_USER_AGENT_PREFIX))
        })
}

impl ServerHandler for CollaborationMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(
            Implementation::new(
                server_name(self.surface.endpoint),
                env!("CARGO_PKG_VERSION"),
            ),
        )
    }

    /// Works out staleness on demand: each client's initialize asks the Host's check, the
    /// same observation `host status` makes, so no timer keeps it current.
    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> Result<InitializeResult, rmcp::ErrorData> {
        context.peer.set_peer_info(request.clone());
        let relation = self.router_executable_check.observe().await;
        let initialized = self.negotiate_initialize(&request)?;
        Ok(match router_build_warning(&relation) {
            Some(warning) => initialized.with_instructions(warning),
            None => initialized,
        })
    }

    async fn call_tool(
        &self,
        mut request: CallToolRequestParams,
        mut context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> Result<CallToolResponse, rmcp::ErrorData> {
        let caller = context.ct.clone();
        let verified =
            match caller_auth::resolve_agent_caller(caller_auth::verified_http_caller(&context)) {
                Ok(verified) => verified,
                Err(refused) => return Ok(CallToolResponse::Complete(*refused)),
            };
        let authenticated = named_caller::resolve_named_caller(
            verified,
            self.trust,
            named_caller::caller_argument(self.surface.endpoint, request.name.as_ref()),
            request.arguments.as_ref(),
            self.mcp_token_authenticator.as_deref(),
            context.extensions.get_mut::<http::request::Parts>(),
        );
        if matches!(self.surface.endpoint, McpEndpoint::Coordination)
            && coordination_approval_tools::is_approval_tool(request.name.as_ref())
            && let Err(refused) = caller_auth::require_verified_session_caller(
                &authenticated,
                self.mcp_token_authenticator.as_deref(),
                request.arguments.as_ref(),
            )
        {
            return Ok(CallToolResponse::Complete(*refused));
        }
        let bearerless_call = match caller_auth::enforce_bound_caller_session_id(
            self.surface.endpoint,
            self.trust.is_owner_socket(),
            request.name.as_ref(),
            &authenticated,
            self.mcp_token_authenticator.as_deref(),
            &mut request.arguments,
        ) {
            Ok(bearerless_call) => bearerless_call,
            Err(refused) => return Ok(CallToolResponse::Complete(*refused)),
        };
        let admission = context
            .extensions
            .get::<http::request::Parts>()
            .and_then(|parts| parts.extensions.get::<CallAdmission>())
            .cloned();
        let routed = self
            .surface
            .router
            .call(ToolCallContext::new(self, request, context));
        let routed = async move {
            // The listener's request slot belongs to the call until the call ends, and so
            // does a bearerless call's hold on the session it names.
            let _admitted = admission;
            let _bearerless_call = bearerless_call;
            routed.await
        };
        self.tool_calls
            .run(routed, caller, |ended| {
                Ok(CallToolResponse::Complete(match ended {
                    CallEndedEarly::CallerDisconnected => {
                        caller_cancelled(OperationEffect::Unknown)
                    }
                    CallEndedEarly::AbortedAtShutdown => call_abandoned_at_shutdown(),
                }))
            })
            .await
            .map(structured_argument_refusal)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> Result<ListToolsResult, rmcp::ErrorData> {
        let tools = if requests_re2_schema_patterns(&context) {
            &self.surface.re2_tools
        } else {
            &self.surface.tools
        };
        Ok(ListToolsResult::with_all_items(tools.clone())
            .with_ttl_ms(0)
            .with_cache_scope(CacheScope::Private))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.surface
            .tools
            .iter()
            .find(|tool| tool.name == name)
            .cloned()
    }
}

#[cfg(test)]
mod router_relation_instruction_tests;

#[cfg(test)]
mod conversation_result_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "mcp_server_node_tap_test.rs"]
mod node_tap_tests;
