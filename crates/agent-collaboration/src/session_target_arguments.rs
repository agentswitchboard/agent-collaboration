//! One CLI grammar for exact session targets.
use clap::Args;
use collaboration_client::protocol::{
    EndpointId, EndpointRef, SessionId, SessionRef, UuidIdentity,
};

#[derive(Args, Clone)]
pub(crate) struct SessionTargetArguments {
    /// Exact SessionRef JSON; copy `.target` from `sessions list --json`. nativeThreadId is not accepted.
    #[arg(long, conflicts_with_all = ["endpoint", "session"])]
    pub(crate) to: Option<String>,
    #[arg(long, conflicts_with = "to")]
    pub(crate) endpoint: Option<String>,
    #[arg(long, conflicts_with = "to")]
    pub(crate) session: Option<String>,
}

pub(crate) enum ParsedSessionTarget {
    Exact(SessionRef),
    Pair {
        endpoint_id: EndpointId,
        session_id: SessionId,
    },
}

impl SessionTargetArguments {
    pub(crate) fn parse(&self) -> Result<ParsedSessionTarget, String> {
        if let Some(value) = &self.to {
            return serde_json::from_str(value)
                .map(ParsedSessionTarget::Exact)
                .map_err(|_| guidance());
        }
        match (&self.endpoint, &self.session) {
            (Some(endpoint), Some(session)) => Ok(ParsedSessionTarget::Pair {
                endpoint_id: endpoint
                    .clone()
                    .try_into()
                    .map_err(|_| "--endpoint must be a lowercase endpoint id, for example codex-local".to_owned())?,
                session_id: session
                    .clone()
                    .try_into()
                    .map_err(|_| "--session must be a non-empty session id, for example target-session".to_owned())?,
            }),
            _ => Err("Provide either --to SessionRef JSON or both --endpoint and --session; for example --to '{\"endpoint\":{\"serviceId\":\"00000000-0000-4000-8000-000000000001\",\"endpointId\":\"codex-local\"},\"sessionId\":\"target-session\"}'".into()),
        }
    }
}

impl ParsedSessionTarget {
    pub(crate) fn resolve(self, service_id: &UuidIdentity) -> Result<SessionRef, String> {
        let target = self.into_mail_recipient(service_id);
        if &target.endpoint.service_id == service_id {
            Ok(target)
        } else {
            Err("--to addresses a different collaboration service".into())
        }
    }
    pub(crate) fn into_mail_recipient(self, local_service: &UuidIdentity) -> SessionRef {
        match self {
            Self::Exact(target) => target,
            Self::Pair {
                endpoint_id,
                session_id,
            } => SessionRef {
                endpoint: EndpointRef {
                    service_id: local_service.clone(),
                    endpoint_id,
                },
                session_id,
            },
        }
    }
    pub(crate) fn endpoint_id(&self) -> EndpointId {
        match self {
            Self::Exact(target) => target.endpoint.endpoint_id.clone(),
            Self::Pair { endpoint_id, .. } => endpoint_id.clone(),
        }
    }
}

fn guidance() -> String {
    "--to must be compact SessionRef JSON with endpoint.serviceId, endpoint.endpointId, and sessionId; for example --to '{\"endpoint\":{\"serviceId\":\"00000000-0000-4000-8000-000000000001\",\"endpointId\":\"codex-local\"},\"sessionId\":\"target-session\"}'. nativeThreadId is a lifecycle address, not a SessionRef. Copy .target from sessions list --json.".into()
}

pub(crate) fn remote_address(
    machine_id: collaboration_client::protocol::remote_sessions::MachineId,
    value: &str,
) -> Result<collaboration_client::protocol::remote_sessions::SessionRef, &'static str> {
    use collaboration_client::protocol::remote_sessions::SessionRef as Address;
    let raw = if value.trim_start().starts_with('{') {
        if let Ok(address) = serde_json::from_str::<Address>(value) {
            if address.machine_id != machine_id {
                return Err("target machineId conflicts with --target-machine-id");
            }
            return Ok(address);
        }
        let nested: SessionRef = serde_json::from_str(value)
            .map_err(|_| "expected a session ID or compact SessionRef JSON")?;
        String::from(nested.session_id)
    } else {
        value.to_owned()
    };
    let session_id = raw.parse().map_err(|_| "invalid remote session ID")?;
    Ok(Address {
        machine_id,
        session_id,
    })
}
