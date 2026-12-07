//! Prints the caller's own SessionRef so agents can pass it to MCP tools as `from`/`actor`,
//! and the session's direct-message address (`dmAddress`) as the message system stamps it.
use crate::current_session_identity::{
    CallerSessionIdentity, HarnessSessionIdentity, SessionIdentitySource,
    read_caller_session_identity,
};
use crate::endpoint_commands::{report_failure, resolve_directory, result_envelope};
use clap::Parser;
use collaboration_client::{
    ClientError, CollaborationClient,
    protocol::SessionRef,
    switchboard_coordination_ports::message_tools::{
        MessageAddressArguments, MessageToolRefusal, MessageToolResult, SessionId,
        SessionRef as MessageAddress,
    },
};
use serde::Serialize;
use serde_json::json;
use std::{
    ffi::OsString,
    io::{self, Write},
    path::PathBuf,
};

#[derive(Parser)]
#[command(name = "whoami")]
struct WhoamiArguments {
    #[arg(long)]
    service_directory: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

struct ResolvedCurrentSession {
    session: Option<SessionRef>,
    session_id: String,
    endpoint_registered: bool,
    /// The local Router install id. It is never a message address.
    service_id: String,
    peer_id: String,
    machine_label: String,
    dm_address: DmAddressLookup,
}

/// What the Router answered when asked for this session's message address.
enum DmAddressLookup {
    Known(MessageAddress),
    Unavailable(DmAddressUnavailable),
}

impl DmAddressLookup {
    fn address(&self) -> Option<&MessageAddress> {
        match self {
            Self::Known(address) => Some(address),
            Self::Unavailable(_) => None,
        }
    }
}

/// Why whoami could not print a message address; whoami still succeeds.
#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum DmAddressUnavailable {
    /// The Router's message system refused the lookup (enrollment state, unknown session, ...).
    Refused {
        refusal: MessageToolRefusal,
        message: String,
    },
    /// The running Router predates the `message_address` tool.
    RouterOutdated { message: String },
    /// The lookup call itself failed.
    Unavailable { message: String },
}

impl DmAddressUnavailable {
    fn message(&self) -> &str {
        match self {
            Self::Refused { message, .. }
            | Self::RouterOutdated { message }
            | Self::Unavailable { message } => message,
        }
    }

    fn refused(refusal: MessageToolRefusal) -> Self {
        Self::Refused {
            message: refusal.to_string(),
            refusal,
        }
    }
}

/// Resolves the calling session and binds it to the running Router service.
pub fn run_whoami_command(arguments: Vec<OsString>) -> i32 {
    let arguments =
        match crate::automation_argument_feedback::parse_arguments::<WhoamiArguments>(arguments) {
            Ok(value) => value,
            Err(code) => return code,
        };
    let machine_output = arguments.json;
    let caller = match read_caller_session_identity() {
        Ok(value) => value,
        Err(error) => {
            return report_failure("identityUnavailable", &error.to_string(), 2, machine_output);
        }
    };
    let directory = match resolve_directory(arguments.service_directory) {
        Ok(value) => value,
        Err(message) => return report_failure("invalidUsage", &message, 2, machine_output),
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return report_failure(
            "unavailable",
            "Client runtime unavailable",
            3,
            machine_output,
        );
    };
    match runtime.block_on(resolve_current_session(&directory, &caller)) {
        Ok(resolved) => print_current_session(&caller, &resolved, machine_output),
        Err(ResolveFailure::Invalid(message)) => {
            report_failure("identityUnavailable", &message, 2, machine_output)
        }
        Err(ResolveFailure::Client(ClientError::Protocol(message))) => {
            report_failure("unavailable", message, 3, machine_output)
        }
        Err(ResolveFailure::Client(error @ ClientError::UnsupportedCapability(_))) => {
            report_failure(
                "unsupportedCapability",
                &error.to_string(),
                3,
                machine_output,
            )
        }
        Err(ResolveFailure::Client(error)) => {
            crate::permission_diagnostic_reporting::report_actionable_client_error(
                &error,
                crate::permission_diagnostic_reporting::PermissionDiagnosticRendering::Command,
                machine_output,
            )
            .unwrap_or_else(|| {
                report_failure(
                    "unavailable",
                    "Router service unavailable",
                    3,
                    machine_output,
                )
            })
        }
    }
}

enum ResolveFailure {
    Invalid(String),
    Client(ClientError),
}

async fn resolve_current_session(
    directory: &std::path::Path,
    caller: &CallerSessionIdentity,
) -> Result<ResolvedCurrentSession, ResolveFailure> {
    let client = crate::caller_token::connect_as_caller(directory)
        .await
        .map_err(ResolveFailure::Client)?;
    let service_id = client.identity().service_id.clone();
    let machine_label = client.machine_label().as_str().to_owned();
    let inventory = client
        .list_endpoints()
        .await
        .map_err(ResolveFailure::Client)?;
    let installation = client
        .installation_show()
        .await
        .map_err(ResolveFailure::Client)?;
    let (session, endpoint_registered) = match caller.source {
        SessionIdentitySource::Harness(harness) => {
            let session = HarnessSessionIdentity {
                harness,
                session_id: caller.session_id.clone(),
            }
            .session_ref(&service_id)
            .map_err(ResolveFailure::Invalid)?;
            let registered = inventory
                .endpoints
                .iter()
                .any(|entry| entry.endpoint == session.endpoint);
            (Some(session), registered)
        }
        SessionIdentitySource::SwitchboardOverride => {
            let _validated: collaboration_client::protocol::SessionId =
                caller.session_id.clone().try_into().map_err(|_| {
                    ResolveFailure::Invalid(format!(
                        "{} must contain a non-empty session ID without NUL",
                        caller.source.environment_variable()
                    ))
                })?;
            (None, false)
        }
    };
    let dm_address = look_up_dm_address(&client, &caller.session_id).await;
    Ok(ResolvedCurrentSession {
        session,
        session_id: caller.session_id.clone(),
        endpoint_registered,
        service_id: String::from(service_id),
        peer_id: installation.peer_id.as_str().to_owned(),
        machine_label,
        dm_address,
    })
}

/// Asks the Router's message system for the caller's address; any failure is reported beside
/// the identity rather than failing whoami.
async fn look_up_dm_address(client: &CollaborationClient, session_id: &str) -> DmAddressLookup {
    let Ok(caller_session_id) = session_id.parse::<SessionId>() else {
        return DmAddressLookup::Unavailable(DmAddressUnavailable::refused(
            MessageToolRefusal::InvalidCaller,
        ));
    };
    let answer = client
        .message_address(MessageAddressArguments {
            caller_session_id: Some(caller_session_id),
        })
        .await;
    match answer {
        Ok(MessageToolResult::Returned(found)) => DmAddressLookup::Known(found.address),
        Ok(MessageToolResult::Refused(refusal)) => {
            DmAddressLookup::Unavailable(DmAddressUnavailable::refused(refusal))
        }
        Err(error @ ClientError::UnsupportedCapability(_)) => {
            DmAddressLookup::Unavailable(DmAddressUnavailable::RouterOutdated {
                message: error.to_string(),
            })
        }
        Err(error) => DmAddressLookup::Unavailable(DmAddressUnavailable::Unavailable {
            message: error.to_string(),
        }),
    }
}

fn print_current_session(
    caller: &CallerSessionIdentity,
    resolved: &ResolvedCurrentSession,
    machine_output: bool,
) -> i32 {
    let mut out = io::stdout().lock();
    let source = caller.source.environment_variable();
    let dm_address = resolved.dm_address.address();
    let printed = if machine_output {
        let mut record = json!({
            "session": resolved.session,
            "sessionId": resolved.session_id,
            "source": source,
            "endpointRegistered": resolved.endpoint_registered,
            "machineId": dm_address.map(|address| address.machine_id.as_str()),
            "serviceId": resolved.service_id,
            "peerId": resolved.peer_id,
            "machineLabel": resolved.machine_label,
            "dmAddress": dm_address,
        });
        if let (DmAddressLookup::Unavailable(reason), Some(fields)) =
            (&resolved.dm_address, record.as_object_mut())
        {
            fields.insert("dmAddressUnavailable".to_owned(), json!(reason));
        }
        writeln!(out, "{}", result_envelope(record))
    } else {
        let machine_label =
            collaboration_client::protocol::escape_push_line_field(&resolved.machine_label);
        let machine_id = dm_address.map_or("unavailable", |address| address.machine_id.as_str());
        let dm_line = match &resolved.dm_address {
            DmAddressLookup::Known(address) => {
                let Ok(address) = serde_json::to_string(address) else {
                    return 3;
                };
                format!("dm address: {address}")
            }
            DmAddressLookup::Unavailable(reason) => {
                format!("dm address: unavailable: {}", reason.message())
            }
        };
        let header = format!(
            "machine: {machine_id} · {machine_label}\nservice: {}\npeer: {}\n{dm_line}",
            resolved.service_id, resolved.peer_id
        );
        match (&resolved.session, caller.source) {
            (Some(session), SessionIdentitySource::Harness(harness)) => {
                let Ok(session) = serde_json::to_string(session) else {
                    return 3;
                };
                // Direct messages reach the dm address whatever the local endpoint inventory
                // says; only endpoint-addressed conversation prompts need the endpoint.
                let registration = match (resolved.endpoint_registered, dm_address) {
                    (true, _) => String::new(),
                    (false, Some(_)) => format!(
                        "\nnote: endpoint {} is not registered with this Router; conversation prompts addressed to this endpoint cannot reach this session, but direct messages to the dm address can",
                        harness.endpoint_id
                    ),
                    (false, None) => format!(
                        "\nnote: endpoint {} is not registered with this Router; others cannot deliver to this session",
                        harness.endpoint_id
                    ),
                };
                writeln!(out, "{header}\n{session}\nsource: {source}{registration}")
            }
            _ => writeln!(
                out,
                "{header}\nsessionId: {}\nsource: {source}\nnote: {source} identifies this session for boards and messages without binding a harness endpoint",
                resolved.session_id
            ),
        }
    };
    if printed.is_err() { 3 } else { 0 }
}
