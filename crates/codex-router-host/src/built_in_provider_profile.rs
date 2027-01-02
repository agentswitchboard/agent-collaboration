//! The closed list of built-in agents the Host can start (D82, R43): every
//! Host fact that differs between them, kept in one place. The ACP harness
//! names none of them; the Host picks one of these by kind and hands its
//! specifics to the harness as parameters. The canonical endpoint of each
//! lives on `ProviderKind` itself, where the session store and inventories
//! read it.
use collaboration_protocol::ProviderKind;

/// Everything the Host needs to start, publish and explain one built-in agent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct BuiltInProviderProfile {
    /// The name a person sees for this agent.
    pub label: &'static str,
    /// The runtime name published when the agent's hello names none.
    pub fallback_runtime_name: &'static str,
    /// The executable a settings entry without one starts.
    pub default_executable: &'static str,
    /// The Host flags that override this agent's launch for one start.
    pub command_flags: (&'static str, Option<&'static str>),
    /// This agent's binding generation ordinal, unique among built-ins.
    pub generation_ordinal: u64,
    /// How the agent's model picker is negotiated at initialize.
    pub model_picker: acp_client_runtime::ProviderModelPicker,
    /// Where the agent keeps a remembered permission choice.
    pub persistence_target: acp_client_runtime::ProviderPersistenceTarget,
    /// What to do when the agent cannot be launched or initialized.
    pub install_fix: &'static str,
    /// The launch argument that switches every permission check off, which
    /// the Host refuses (D1 R19); `None` when the agent has none.
    pub full_access_flag: Option<&'static str>,
}

/// The profile of one built-in agent.
pub(crate) const fn built_in_provider_profile(
    provider: ProviderKind,
) -> Result<BuiltInProviderProfile, &'static str> {
    Ok(match provider {
        ProviderKind::Codex => return Err("Codex uses the native backend"),
        ProviderKind::ClaudeCode => BuiltInProviderProfile {
            label: "Claude Code",
            fallback_runtime_name: "claude-code",
            default_executable: "node",
            command_flags: ("--claude-sdk-path", None),
            generation_ordinal: 1,
            model_picker: acp_client_runtime::ProviderModelPicker::Standard,
            persistence_target: acp_client_runtime::ProviderPersistenceTarget::Disclosed(
                "May add a Claude Code permission rule to its local settings, or apply only to this Session; Claude chooses and does not report which.",
            ),
            install_fix: "install Node 22 or later, global Claude Code and @anthropic-ai/claude-agent-sdk@0.3.341, or set --claude-sdk-path for the SDK",
            // Claude's run-everything is its bypassPermissions mode, refused at create.
            full_access_flag: None,
        },
        ProviderKind::Cursor => BuiltInProviderProfile {
            label: "Cursor",
            fallback_runtime_name: "cursor",
            default_executable: "agent",
            command_flags: ("--cursor-acp-executable", Some("--cursor-acp-arguments")),
            generation_ordinal: 2,
            model_picker: acp_client_runtime::ProviderModelPicker::Parameterized,
            persistence_target: acp_client_runtime::ProviderPersistenceTarget::Disclosed(
                "Cursor allowlist (Cursor decides whether global or per-project)",
            ),
            install_fix: "install Cursor agent or set the Cursor executable in the settings.jsonc providers section or --cursor-acp-executable",
            full_access_flag: None,
        },
        ProviderKind::Antigravity => BuiltInProviderProfile {
            label: "Antigravity",
            fallback_runtime_name: "antigravity",
            default_executable: "agy",
            command_flags: (
                "--antigravity-acp-executable",
                Some("--antigravity-acp-arguments"),
            ),
            generation_ordinal: 3,
            model_picker: acp_client_runtime::ProviderModelPicker::Standard,
            // Antigravity offers only one-time choices and reports no store.
            persistence_target: acp_client_runtime::ProviderPersistenceTarget::Unspecified,
            install_fix: "install the Antigravity CLI (agy) or set the Antigravity executable in the settings.jsonc providers section or --antigravity-acp-executable",
            full_access_flag: Some("--dangerously-skip-permissions"),
        },
    })
}

#[cfg(test)]
#[path = "built_in_provider_profile_test.rs"]
mod tests;
