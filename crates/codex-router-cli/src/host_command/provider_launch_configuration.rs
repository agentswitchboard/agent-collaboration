//! Merge owner-edited provider defaults with explicit Host flags for this start.
use super::HostCommandError;
use codex_router_host::{
    ExternalProviderLaunchBinding, ExternalProviderStartup, ProviderConfigurationEntry,
    load_or_create_provider_settings, router_settings_path,
};
use collaboration_protocol::ProviderKind;
use std::path::{Path, PathBuf};

pub(super) fn configured_provider_startups(
    router_root: &Path,
    explicit_launches: &[ExternalProviderLaunchBinding],
) -> Result<Vec<ExternalProviderStartup>, HostCommandError> {
    let configuration = load_or_create_provider_settings(router_root);
    match configuration {
        Ok(configuration) => {
            // The work roots sessions started in auto use (D1 R18), expanded
            // under this Host's home and system temp folder.
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default();
            let work_roots = configuration.work_roots(&home, &std::env::temp_dir());
            let mut startups = vec![
                configured_provider(
                    ProviderKind::ClaudeCode,
                    configuration.claude(),
                    explicit_launches,
                )?
                .with_work_roots(&work_roots),
                configured_provider(
                    ProviderKind::Cursor,
                    configuration.cursor(),
                    explicit_launches,
                )?
                .with_work_roots(&work_roots),
            ];
            // Antigravity is opt-in: its settings entry or its explicit flag
            // starts it; neither means no Antigravity endpoint at all.
            if let Some(startup) =
                opted_in_antigravity(configuration.antigravity(), explicit_launches)?
            {
                startups.push(startup.with_work_roots(&work_roots));
            }
            Ok(startups)
        }
        Err(error) => {
            let reason = error.to_string();
            let fix = format!(
                "correct the \"providers\" section of {} and restart the Host",
                router_settings_path(router_root).display()
            );
            let mut startups = vec![
                unavailable(ProviderKind::ClaudeCode, reason.clone(), fix.clone())?,
                unavailable(ProviderKind::Cursor, reason.clone(), fix.clone())?,
            ];
            // A broken section can't say whether Antigravity was opted in;
            // only an explicit flag for this start says it was.
            if explicit_launches
                .iter()
                .any(|binding| binding.provider() == ProviderKind::Antigravity)
            {
                startups.push(unavailable(ProviderKind::Antigravity, reason, fix)?);
            }
            Ok(startups)
        }
    }
}

/// The Antigravity startup when the owner opted in, by its settings entry
/// or by an explicit flag for this start.
fn opted_in_antigravity(
    entry: Option<&ProviderConfigurationEntry>,
    explicit_launches: &[ExternalProviderLaunchBinding],
) -> Result<Option<ExternalProviderStartup>, HostCommandError> {
    let explicit = explicit_launches
        .iter()
        .any(|binding| binding.provider() == ProviderKind::Antigravity);
    match entry {
        Some(entry) => {
            configured_provider(ProviderKind::Antigravity, entry, explicit_launches).map(Some)
        }
        None if explicit => configured_provider(
            ProviderKind::Antigravity,
            &ProviderConfigurationEntry {
                enabled: true,
                executable: None,
                arguments: vec!["acp".to_owned()],
                cache_warm: None,
            },
            explicit_launches,
        )
        .map(Some),
        None => Ok(None),
    }
}

/// Every launched agent can reach the Router's MCP endpoints over stdio
/// through `router_executable mcp-stdio-bridge`, the Host's own executable;
/// an agent whose hello advertises HTTP MCP still gets HTTP (D84).
pub(super) fn with_router_mcp_stdio_bridge(
    startups: Vec<ExternalProviderStartup>,
    router_executable: Option<PathBuf>,
) -> Vec<ExternalProviderStartup> {
    let Some(executable) = router_executable else {
        return startups;
    };
    startups
        .into_iter()
        .map(|startup| match startup {
            ExternalProviderStartup::Launch(binding) => ExternalProviderStartup::Launch(
                binding.with_mcp_stdio_bridge(codex_router_host::McpStdioBridge {
                    executable: executable.clone(),
                    arguments: vec!["mcp-stdio-bridge".to_owned()],
                }),
            ),
            unavailable @ ExternalProviderStartup::Unavailable { .. } => unavailable,
        })
        .collect()
}

fn configured_provider(
    provider: ProviderKind,
    entry: &ProviderConfigurationEntry,
    explicit_launches: &[ExternalProviderLaunchBinding],
) -> Result<ExternalProviderStartup, HostCommandError> {
    if let Some(explicit) = explicit_launches
        .iter()
        .find(|binding| binding.provider() == provider)
    {
        return Ok(ExternalProviderStartup::Launch(with_entry_cache_warm(
            explicit.clone(),
            entry,
        )));
    }
    if !entry.enabled {
        return unavailable(
            provider,
            "disabled in settings.jsonc".to_owned(),
            "enable this provider in the \"providers\" section of settings.jsonc at the router root and restart the Host"
                .to_owned(),
        );
    }
    let executable = entry.executable.clone().unwrap_or_else(|| {
        PathBuf::from(ExternalProviderLaunchBinding::default_executable(provider))
    });
    let binding = match ExternalProviderLaunchBinding::built_in(
        provider,
        executable,
        entry.arguments.clone(),
    ) {
        Ok(binding) => binding,
        // A settings entry that switches every check off leaves this agent
        // unavailable, saying why; the other agents still start.
        Err(reason) if reason == codex_router_host::FULL_ACCESS_LAUNCH_REFUSAL => {
            return unavailable(
                    provider,
                    reason.to_owned(),
                    "remove the dangerously-skip-permissions argument from this provider's \"arguments\" in the settings.jsonc providers section and restart the Host".to_owned(),
                );
        }
        Err(error) => return Err(HostCommandError::RouterRoot(error.to_owned())),
    };
    Ok(ExternalProviderStartup::Launch(with_entry_cache_warm(
        binding, entry,
    )))
}

/// Carries the Claude entry's cache-warm setting, or its default, to the Host
/// with the startup. Only Claude keeps a prompt cache warm.
fn with_entry_cache_warm(
    binding: ExternalProviderLaunchBinding,
    entry: &ProviderConfigurationEntry,
) -> ExternalProviderLaunchBinding {
    match binding.provider() {
        ProviderKind::ClaudeCode => binding.with_cache_warm(entry.effective_cache_warm()),
        ProviderKind::Cursor | ProviderKind::Antigravity => binding,
    }
}

fn unavailable(
    provider: ProviderKind,
    reason: String,
    fix: String,
) -> Result<ExternalProviderStartup, HostCommandError> {
    ExternalProviderStartup::unavailable(provider, reason, fix)
        .map_err(|error| HostCommandError::RouterRoot(error.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Oracle: D84 — the Router's tools reach an agent without HTTP MCP over
    /// stdio, through the Host's own executable's bridge subcommand.
    #[test]
    fn launched_agents_carry_the_hosts_own_stdio_bridge() {
        let root = tempfile::tempdir().expect("router root");
        let startups = configured_provider_startups(root.path(), &[]).expect("defaults");

        let bridged =
            with_router_mcp_stdio_bridge(startups, Some(PathBuf::from("/opt/bin/codex-router")));

        for startup in bridged {
            let ExternalProviderStartup::Launch(binding) = startup else {
                panic!("defaults launch")
            };
            assert_eq!(
                binding.mcp_stdio_bridge,
                Some(codex_router_host::McpStdioBridge {
                    executable: PathBuf::from("/opt/bin/codex-router"),
                    arguments: vec!["mcp-stdio-bridge".to_owned()],
                })
            );
        }
    }

    /// Oracle: D1 R19 — a launch that switches every permission check off is
    /// refused: from settings, Antigravity is published unavailable saying why;
    /// from the flag, the start is refused.
    #[test]
    fn antigravity_full_access_flag_is_refused_from_settings_and_flags() {
        for flag in [
            "--dangerously-skip-permissions",
            "--dangerously-skip-permissions=true",
            "-dangerously-skip-permissions",
            "-dangerously-skip-permissions=true",
            "-dangerously-skip-permissions=1",
        ] {
            let root = tempfile::tempdir().expect("router root");
            let bytes = format!(
                r#"{{"providers": {{"version":1,"providers":{{"claude":{{"enabled":true,"executable":null,"arguments":[]}},"cursor":{{"enabled":true,"executable":null,"arguments":["acp"]}},"antigravity":{{"enabled":true,"executable":null,"arguments":["acp","{flag}"]}}}}}}}}"#
            );
            std::fs::write(root.path().join("settings.jsonc"), bytes).expect("settings");

            let startups =
                configured_provider_startups(root.path(), &[]).expect("other agents start");
            let flagged = ExternalProviderLaunchBinding::antigravity(
                PathBuf::from("/opt/agy"),
                vec!["acp".to_owned(), flag.to_owned()],
            );

            let [
                _,
                _,
                ExternalProviderStartup::Unavailable {
                    provider: ProviderKind::Antigravity,
                    reason,
                    ..
                },
            ] = startups.as_slice()
            else {
                panic!("Antigravity must be unavailable: {startups:?}")
            };
            assert!(
                String::from(reason.clone()).contains("D1 R19"),
                "{reason:?}"
            );
            assert_eq!(flagged, Err(codex_router_host::FULL_ACCESS_LAUNCH_REFUSAL));
        }
    }

    #[test]
    fn default_file_selects_both_providers_without_flags() {
        let root = tempfile::tempdir().expect("router root");

        let startups = configured_provider_startups(root.path(), &[]).expect("defaults");

        assert_eq!(startups.len(), 2);
        let ExternalProviderStartup::Launch(claude) = &startups[0] else {
            panic!("Claude should launch")
        };
        assert_eq!(claude.launch.executable, PathBuf::from("claude-agent-acp"));
        let ExternalProviderStartup::Launch(cursor) = &startups[1] else {
            panic!("Cursor should launch")
        };
        assert_eq!(cursor.launch.executable, PathBuf::from("agent"));
        assert_eq!(cursor.launch.arguments, vec!["acp"]);
        assert!(root.path().join("settings.jsonc").exists());
    }

    #[test]
    fn flag_overrides_disabled_entry_for_one_start_only() {
        let root = tempfile::tempdir().expect("router root");
        let path = root.path().join("settings.jsonc");
        let bytes = br#"{
  // owner-edited providers
  "providers": {"version":1,"providers":{"claude":{"enabled":false,"executable":null,"arguments":[]},"cursor":{"enabled":true,"executable":"/configured/agent","arguments":["acp"]}}},
}"#;
        std::fs::write(&path, bytes).expect("configuration");
        let explicit = ExternalProviderLaunchBinding::claude(
            PathBuf::from("/override/claude-agent-acp"),
            vec!["--flag".to_owned()],
        )
        .expect("explicit launch");

        let startups = configured_provider_startups(root.path(), &[explicit]).expect("merged");

        let ExternalProviderStartup::Launch(claude) = &startups[0] else {
            panic!("explicit Claude should launch")
        };
        assert_eq!(
            claude.launch.executable,
            PathBuf::from("/override/claude-agent-acp")
        );
        assert_eq!(claude.launch.arguments, vec!["--flag"]);
        let ExternalProviderStartup::Launch(cursor) = &startups[1] else {
            panic!("configured Cursor should launch")
        };
        assert_eq!(cursor.launch.executable, PathBuf::from("/configured/agent"));
        assert_eq!(std::fs::read(&path).expect("unchanged file"), bytes);
    }

    #[test]
    fn malformed_file_marks_both_unavailable_without_replacement() {
        let root = tempfile::tempdir().expect("router root");
        let path = root.path().join("settings.jsonc");
        let bytes = b"{not-json";
        std::fs::write(&path, bytes).expect("malformed file");

        let startups = configured_provider_startups(root.path(), &[]).expect("isolated failure");

        for startup in startups {
            let ExternalProviderStartup::Unavailable { reason, fix, .. } = startup else {
                panic!("malformed file cannot launch a provider")
            };
            assert!(String::from(reason).contains(&path.display().to_string()));
            assert!(String::from(fix).contains("correct"));
        }
        assert_eq!(std::fs::read(&path).expect("preserved file"), bytes);
    }

    #[test]
    fn broken_providers_section_marks_both_unavailable_naming_the_section() {
        let root = tempfile::tempdir().expect("router root");
        let path = root.path().join("settings.jsonc");
        let bytes = br#"{"providers": {"version": 9}, "ports": {"router": 28741}}"#;
        std::fs::write(&path, bytes).expect("settings");

        let startups = configured_provider_startups(root.path(), &[]).expect("isolated failure");

        assert_eq!(startups.len(), 2);
        for startup in startups {
            let ExternalProviderStartup::Unavailable { reason, .. } = startup else {
                panic!("a broken providers section cannot launch a provider")
            };
            let reason = String::from(reason);
            assert!(reason.contains(&path.display().to_string()), "{reason}");
            assert!(reason.contains("\"providers\""), "{reason}");
        }
        assert_eq!(std::fs::read(&path).expect("preserved file"), bytes);
    }

    #[test]
    fn duplicate_member_inside_providers_marks_both_unavailable_naming_the_section() {
        let root = tempfile::tempdir().expect("router root");
        let path = root.path().join("settings.jsonc");
        let bytes = br#"{"providers": {"version":1,"version":1,"providers":{"claude":{"enabled":true,"executable":null,"arguments":[]},"cursor":{"enabled":true,"executable":null,"arguments":["acp"]}}}, "ports": {"router": 28741}}"#;
        std::fs::write(&path, bytes).expect("settings");

        let startups = configured_provider_startups(root.path(), &[]).expect("isolated failure");

        for startup in startups {
            let ExternalProviderStartup::Unavailable { reason, .. } = startup else {
                panic!("a repeated member in providers cannot launch a provider")
            };
            let reason = String::from(reason);
            assert!(reason.contains("\"providers\" section"), "{reason}");
            assert!(reason.contains("appears more than once"), "{reason}");
        }
    }

    #[test]
    fn broken_ports_section_keeps_configured_providers_launchable() {
        let root = tempfile::tempdir().expect("router root");
        let bytes = br#"{"ports": {"router": "not-a-port"}, "providers": {"version":1,"providers":{"claude":{"enabled":true,"executable":"/configured/claude-agent-acp","arguments":[]},"cursor":{"enabled":true,"executable":null,"arguments":["acp"]}}}}"#;
        std::fs::write(root.path().join("settings.jsonc"), bytes).expect("settings");

        let startups = configured_provider_startups(root.path(), &[]).expect("providers");

        let ExternalProviderStartup::Launch(claude) = &startups[0] else {
            panic!("Claude should launch from its own valid section")
        };
        assert_eq!(
            claude.launch.executable,
            PathBuf::from("/configured/claude-agent-acp")
        );
    }

    #[test]
    fn claude_startup_carries_the_cache_warm_setting_and_cursor_carries_none() {
        let root = tempfile::tempdir().expect("router root");
        let bytes = br#"{"providers": {"version":1,"providers":{"claude":{"enabled":true,"executable":null,"arguments":[],"cacheWarm":{"enabled":true,"everyMinutes":30,"forHours":2}},"cursor":{"enabled":true,"executable":null,"arguments":["acp"]}}}}"#;
        std::fs::write(root.path().join("settings.jsonc"), bytes).expect("settings");

        let startups = configured_provider_startups(root.path(), &[]).expect("providers");

        let ExternalProviderStartup::Launch(claude) = &startups[0] else {
            panic!("Claude should launch")
        };
        assert_eq!(
            claude.cache_warm,
            Some(codex_router_host::CacheWarmSetting {
                enabled: true,
                every_minutes: 30,
                for_hours: 2,
            })
        );
        let ExternalProviderStartup::Launch(cursor) = &startups[1] else {
            panic!("Cursor should launch")
        };
        assert_eq!(cursor.cache_warm, None);
    }

    /// Oracle: DEL-12 Slice 1, Antigravity is opt-in: no entry and no flag
    /// starts no Antigravity endpoint at all.
    #[test]
    fn antigravity_starts_only_when_opted_in() {
        let root = tempfile::tempdir().expect("router root");

        let startups = configured_provider_startups(root.path(), &[]).expect("defaults");

        assert!(startups.iter().all(|startup| !matches!(
            startup,
            ExternalProviderStartup::Launch(binding) if binding.provider() == ProviderKind::Antigravity
        )));
        assert_eq!(startups.len(), 2);
    }

    #[test]
    fn an_antigravity_entry_without_executable_starts_agy_acp_under_its_endpoint() {
        let root = tempfile::tempdir().expect("router root");
        let bytes = br#"{"providers": {"version":1,"providers":{"claude":{"enabled":true,"executable":null,"arguments":[]},"cursor":{"enabled":true,"executable":null,"arguments":["acp"]},"antigravity":{"enabled":true,"executable":null,"arguments":["acp"]}}}}"#;
        std::fs::write(root.path().join("settings.jsonc"), bytes).expect("settings");

        let startups = configured_provider_startups(root.path(), &[]).expect("providers");

        let [_, _, ExternalProviderStartup::Launch(antigravity)] = startups.as_slice() else {
            panic!("Antigravity should launch third: {startups:?}")
        };
        assert_eq!(antigravity.provider(), ProviderKind::Antigravity);
        assert_eq!(
            String::from(antigravity.endpoint_id.clone()),
            "antigravity-local"
        );
        assert_eq!(antigravity.launch.executable, PathBuf::from("agy"));
        assert_eq!(antigravity.launch.arguments, vec!["acp"]);
        assert_eq!(antigravity.cache_warm, None);
    }

    #[test]
    fn a_disabled_antigravity_entry_is_published_unavailable() {
        let root = tempfile::tempdir().expect("router root");
        let bytes = br#"{"providers": {"version":1,"providers":{"claude":{"enabled":true,"executable":null,"arguments":[]},"cursor":{"enabled":true,"executable":null,"arguments":["acp"]},"antigravity":{"enabled":false,"executable":null,"arguments":["acp"]}}}}"#;
        std::fs::write(root.path().join("settings.jsonc"), bytes).expect("settings");

        let startups = configured_provider_startups(root.path(), &[]).expect("providers");

        assert!(
            matches!(
                startups.as_slice(),
                [
                    _,
                    _,
                    ExternalProviderStartup::Unavailable {
                        provider: ProviderKind::Antigravity,
                        ..
                    }
                ]
            ),
            "{startups:?}"
        );
    }

    #[test]
    fn the_antigravity_flag_starts_it_without_an_entry_and_overrides_the_entry() {
        let root = tempfile::tempdir().expect("router root");
        let explicit = ExternalProviderLaunchBinding::antigravity(
            PathBuf::from("/override/agy"),
            vec!["acp".to_owned(), "--add-dir".to_owned()],
        )
        .expect("explicit launch");

        let startups =
            configured_provider_startups(root.path(), &[explicit]).expect("flag-only start");

        let [_, _, ExternalProviderStartup::Launch(antigravity)] = startups.as_slice() else {
            panic!("the flag should start Antigravity: {startups:?}")
        };
        assert_eq!(
            antigravity.launch.executable,
            PathBuf::from("/override/agy")
        );
        assert_eq!(antigravity.launch.arguments, vec!["acp", "--add-dir"]);
    }

    #[test]
    fn a_broken_section_marks_antigravity_unavailable_only_when_flagged() {
        let root = tempfile::tempdir().expect("router root");
        std::fs::write(root.path().join("settings.jsonc"), b"{not-json").expect("malformed");
        let explicit =
            ExternalProviderLaunchBinding::antigravity(PathBuf::from("/override/agy"), Vec::new())
                .expect("explicit launch");

        let unflagged = configured_provider_startups(root.path(), &[]).expect("isolated");
        let flagged =
            configured_provider_startups(root.path(), &[explicit]).expect("isolated flagged");

        assert_eq!(unflagged.len(), 2);
        assert!(
            matches!(
                flagged.as_slice(),
                [
                    _,
                    _,
                    ExternalProviderStartup::Unavailable {
                        provider: ProviderKind::Antigravity,
                        ..
                    }
                ]
            ),
            "{flagged:?}"
        );
    }

    #[test]
    fn claude_without_the_setting_carries_the_default_on_55_and_8() {
        let root = tempfile::tempdir().expect("router root");

        let startups = configured_provider_startups(root.path(), &[]).expect("defaults");

        let ExternalProviderStartup::Launch(claude) = &startups[0] else {
            panic!("Claude should launch")
        };
        assert_eq!(
            claude.cache_warm,
            Some(codex_router_host::CacheWarmSetting::default())
        );
    }
}
