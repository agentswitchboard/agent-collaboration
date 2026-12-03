#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
#![expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "The fixture fails at an invalid session identity or registration reply."
)]
//! Session registration and the issued proofs used by the joined wake tests.

use std::{
    future::{Future, ready},
    pin::Pin,
    time::Duration,
};

use central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc;
use collaboration_central_tokio::test_support::MachineLinkFixture;
use collaboration_service::collaboration_application::message_operations::{
    MessageSessionDirectory, MessageSessionPresence,
};
use router_clock::RuntimeClock;
use serde_json::json;
use switchboard_coordination_ports::wake_tools::{AdmittedLocalSession, WakeOperationFuture};
use switchboard_message_custody::recipient_sessions::{
    RecipientSessionAnswer, RecipientSessionDirectory,
};
use switchboard_message_system::{
    CentralWorkOutcome,
    test_support::RunningFixtureMac,
    wake_tool_port::{CentralSessionId, LocalSessionCentralProof, LocalSessionProofProvider},
};
use workspace_ids::{SessionId, SessionRef};

pub(super) const CALLER: &str = "wake-author";
const SESSION_WORKSPACE: &str = "019f0000-0000-7000-8000-00000000c5f0";
pub(super) const RECIPIENT: &str = "wake-recipient";
pub(super) const OTHER_RECIPIENT: &str = "wake-other-recipient";

pub(in super::super) struct Target {
    pub(in super::super) address: SessionRef,
    pub(in super::super) central_id: CentralSessionId,
}

pub(super) struct FixtureSessions;

impl RecipientSessionDirectory for FixtureSessions {
    fn query_recipient_session<'call>(
        &'call self,
        session: &'call SessionId,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'call>> {
        Box::pin(ready(
            if [RECIPIENT, OTHER_RECIPIENT].contains(&session.as_str()) {
                RecipientSessionAnswer::KnownOnce
            } else {
                RecipientSessionAnswer::UnknownSession
            },
        ))
    }
}

impl MessageSessionDirectory for FixtureSessions {
    fn lookup<'call>(
        &'call self,
        session: &'call SessionId,
    ) -> Pin<Box<dyn Future<Output = MessageSessionPresence> + Send + 'call>> {
        Box::pin(ready(
            if [CALLER, RECIPIENT, OTHER_RECIPIENT].contains(&session.as_str()) {
                MessageSessionPresence::KnownOnce
            } else {
                MessageSessionPresence::UnknownSession
            },
        ))
    }
}

pub(super) struct IssuedProof {
    pub(super) caller: SessionRef,
    pub(super) proof: LocalSessionCentralProof,
}

impl LocalSessionProofProvider for IssuedProof {
    fn proof_for<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>> {
        assert_eq!(caller.address(), &self.caller);
        let proof = &self.proof;
        Box::pin(ready(Ok(Some(LocalSessionCentralProof {
            organization_id: proof.organization_id.clone(),
            central_session_id: proof.central_session_id.clone(),
            secret: proof.secret.clone(),
        }))))
    }
}

pub(super) struct CallerSession {
    pub(super) address: SessionRef,
    pub(super) proof: LocalSessionCentralProof,
}

impl CallerSession {
    pub(super) async fn register(
        central: &MachineLinkFixture,
        mac: &RunningFixtureMac,
        local: &SessionRef,
        name: &str,
    ) -> Self {
        let outcome = mac.system.central_calls().call::<RegisterFleetSessionRpc>(
            central.organization_id.clone(),
            serde_json::from_value(json!({
                "agentSessionId":name,"workspaceId":SESSION_WORKSPACE,"creator":{"kind":"routerOperator"},
                "agentProgram":"codex","sessionKind":{"kind":"ordinary"},"mode":{"kind":"initial"},
            })).unwrap(),
            central.clock.monotonic_now().after(Duration::from_secs(10)),
        ).await;
        let CentralWorkOutcome::Answered(reply) = outcome else {
            panic!("Central did not answer session registration");
        };
        let mut wire = serde_json::to_value(reply).unwrap();
        assert_eq!(
            wire.get("result").and_then(serde_json::Value::as_str),
            Some("registered")
        );
        Self {
            address: SessionRef {
                machine_id: local.machine_id.clone(),
                session_id: name.parse().unwrap(),
            },
            proof: LocalSessionCentralProof {
                organization_id: central.organization_id.clone(),
                central_session_id: serde_json::from_value(
                    wire.get_mut("centralSessionId").unwrap().take(),
                )
                .unwrap(),
                secret: serde_json::from_value(wire.get_mut("secret").unwrap().take()).unwrap(),
            },
        }
    }

    pub(super) fn target(self) -> Target {
        Target {
            address: self.address,
            central_id: self.proof.central_session_id,
        }
    }
}
