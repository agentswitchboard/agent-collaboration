//! The scripted ACP agents and their wire receipts for the joined Host tests.

#![expect(
    clippy::panic,
    reason = "Report an unreadable fixture receipt immediately."
)]

use super::agent_output::HeldScript;
use crate::provider_fixture_launch;
use codex_router_host::ExternalProviderLaunch;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// The scripted agent behind the session's endpoint.
#[derive(Clone, Copy, Debug)]
pub(super) enum FixtureAgent {
    /// `provider-steering-agent.ts send-race`: steers by a `_session/steering` call. Its first
    /// prompt's turn runs until `<receipt>.release`; later prompts end at once; a cancel ends
    /// the running turn as cancelled. It never echoes the user message back.
    Steering,
    Cursor,
    /// The same agent with `no-steering`: it advertises no steering.
    NoSteering,
    /// `antigravity-acp-agent.ts reactive`: steers by a concurrent second `session/prompt`, as
    /// `agy acp` does. Its first prompt's turn runs until `<receipt>.release`. It never echoes
    /// the user message back.
    Antigravity,
    /// agy while one of its asks is open: it refuses the steer's prompt, and its held turn ends
    /// on the rig's output signal.
    AskOpen,
    /// Record the competing prompt and both queued prompts across the output barrier.
    HeldQueue,
    /// [`Self::HeldQueue`] that reads a stop of its held turn before the barrier, and then ends
    /// that turn as finished rather than cancelled.
    FinishesDespiteStop,
    /// `scripted-acp-agent.ts` playing one prompt's turn: it holds the turn's output until the
    /// rig signals it over [`super::rig::Rig::output_signal_path`], then answers and ends the turn. With
    /// `echo_prompt` it first echoes that text back as a `user_message_chunk`, as real agents
    /// do. It records no frames.
    HeldOutput {
        echo_prompt: Option<&'static str>,
    },
}

pub(super) fn output_signal_path(receipt: &Path) -> PathBuf {
    receipt.with_file_name("output.sock")
}

impl FixtureAgent {
    pub(super) fn launch(
        self,
        receipt: &Path,
    ) -> (
        ExternalProviderLaunch,
        Arc<dyn acp_client_runtime::ProviderBehavior>,
    ) {
        let receipt = receipt.display().to_string();
        match self {
            Self::Steering | Self::NoSteering | Self::Cursor => {
                let mut arguments = vec!["send-race".to_owned(), receipt];
                if matches!(self, Self::Cursor) {
                    arguments.push("cursor-login".into());
                }
                if matches!(self, Self::NoSteering) {
                    arguments.push("no-steering".to_owned());
                }
                (
                    provider_fixture_launch::launch("provider-steering-agent.ts", arguments),
                    if matches!(self, Self::Cursor) {
                        Arc::new(acp_provider_adapters::CursorAcpBehavior)
                    } else {
                        Arc::new(acp_provider_adapters::StandardAcpBehavior)
                    },
                )
            }
            Self::Antigravity => (
                provider_fixture_launch::launch(
                    "antigravity-acp-agent.ts",
                    vec!["reactive".to_owned(), receipt],
                ),
                Arc::new(acp_provider_adapters::AntigravityAcpBehavior),
            ),
            Self::AskOpen => (
                super::agent_output::ask_open_agent(&output_signal_path(Path::new(&receipt))),
                Arc::new(acp_provider_adapters::AntigravityAcpBehavior),
            ),
            Self::HeldQueue | Self::FinishesDespiteStop => (
                super::agent_output::held_output_agent(
                    &output_signal_path(Path::new(&receipt)),
                    None,
                    if matches!(self, Self::HeldQueue) {
                        HeldScript::Queue
                    } else {
                        HeldScript::QueueAfterStop
                    },
                ),
                Arc::new(acp_provider_adapters::StandardAcpBehavior),
            ),
            Self::HeldOutput { echo_prompt } => (
                super::agent_output::held_output_agent(
                    &output_signal_path(Path::new(&receipt)),
                    echo_prompt,
                    HeldScript::OnePrompt,
                ),
                Arc::new(acp_provider_adapters::StandardAcpBehavior),
            ),
        }
    }
}

/// Every frame the agent read. The fixture rewrites the whole receipt on each frame, so a read
/// can meet a half-written file; it is read again until it parses whole.
pub(super) fn agent_frame_list(receipt: &Path) -> Vec<Value> {
    loop {
        match std::fs::read(receipt) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(error) => panic!("receipt {}: {error}", receipt.display()),
            Ok(bytes) => {
                if let Ok(frames) = serde_json::from_slice::<Vec<Value>>(&bytes) {
                    return frames;
                }
            }
        }
        std::thread::yield_now();
    }
}
