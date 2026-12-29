//! Human-readable rendering for `codex-router doctor`.

use std::io::Write;

use super::{
    AgentSkillDoctorReport, EnrollmentDoctorReport, HostDoctorReport, LocalDoctorReport,
    ProviderBinaryReport, ProviderVersionStatus, RexDoctorReport, SettingsStatus,
};
use codex_router_host::RexPaneReport;
use switchboard_agent_skill::SkillState;

pub(super) fn write_text_report(
    stdout: &mut impl Write,
    report: &LocalDoctorReport,
) -> std::io::Result<()> {
    writeln!(stdout, "version: {}", report.version)?;
    let root = &report.router_root;
    if !root.exists {
        writeln!(stdout, "router_root: {} (missing)", root.path)?;
    } else if !root.is_directory {
        writeln!(stdout, "router_root: {} (not a directory)", root.path)?;
    } else if let (Some(mode), Some(private)) = (&root.permissions_octal, root.private_permissions)
    {
        let note = if private {
            "ok"
        } else {
            "warning: expected 0700"
        };
        writeln!(
            stdout,
            "router_root: {} (exists, mode {mode}, {note})",
            root.path
        )?;
    } else {
        writeln!(stdout, "router_root: {} (exists)", root.path)?;
    }
    match &report.host {
        HostDoctorReport::Running {
            readiness,
            router_port,
            mcp_port,
            tailscale_https_port,
            ..
        } => {
            let mut details = vec![format!("readiness={readiness}")];
            for (label, port) in [
                ("router_port", router_port),
                ("mcp_port", mcp_port),
                ("tailscale_https_port", tailscale_https_port),
            ] {
                if let Some(port) = port {
                    details.push(format!("{label}={port}"));
                }
            }
            writeln!(stdout, "host: running ({})", details.join(", "))?;
        }
        HostDoctorReport::NotRunning => writeln!(stdout, "host: not running")?,
        HostDoctorReport::Error { message } => writeln!(stdout, "host: error ({message})")?,
    }
    match &report.enrollment {
        #[cfg(unix)]
        EnrollmentDoctorReport::Enrolled {
            machine_id,
            organization_id,
            sign_in,
        } => writeln!(
            stdout,
            "enrollment: enrolled (machine={machine_id}, organization={organization_id}, sign_in={sign_in})"
        )?,
        #[cfg(unix)]
        EnrollmentDoctorReport::NotEnrolled {
            machine_id: Some(id),
        } => {
            writeln!(stdout, "enrollment: not enrolled (machine={id})")?;
        }
        #[cfg(unix)]
        EnrollmentDoctorReport::NotEnrolled { machine_id: None } => {
            writeln!(stdout, "enrollment: not enrolled")?;
        }
        #[cfg(unix)]
        EnrollmentDoctorReport::Ended {
            machine_id,
            organization_id,
        } => writeln!(
            stdout,
            "enrollment: ended (machine={machine_id}, organization={organization_id})"
        )?,
        #[cfg(unix)]
        EnrollmentDoctorReport::Error { message } => {
            writeln!(stdout, "enrollment: error ({message})")?;
        }
        #[cfg(not(unix))]
        EnrollmentDoctorReport::Unsupported => writeln!(stdout, "enrollment: unsupported")?,
    }
    match &report.settings.status {
        SettingsStatus::Valid => writeln!(stdout, "settings: {} (valid)", report.settings.path)?,
        SettingsStatus::Absent => writeln!(
            stdout,
            "settings: {} (absent; using defaults)",
            report.settings.path
        )?,
        SettingsStatus::Invalid { message } => writeln!(
            stdout,
            "settings: {} (invalid: {message})",
            report.settings.path
        )?,
    }
    writeln!(stdout, "providers:")?;
    for provider in &report.providers {
        let state = if !provider.configured {
            "not configured"
        } else if provider.enabled {
            "enabled"
        } else {
            "disabled"
        };
        match &provider.resolved_path {
            Some(path) => writeln!(
                stdout,
                "  {}: {state}, executable={}, found ({path})",
                provider.provider, provider.executable
            )?,
            None => writeln!(
                stdout,
                "  {}: {state}, executable={}, missing",
                provider.provider, provider.executable
            )?,
        }
        write_provider_version(stdout, provider)?;
    }
    if let Some(sdk) = &report.claude_sdk {
        writeln!(
            stdout,
            "Claude SDK: @anthropic-ai/claude-agent-sdk {} (requires >= 0.3.341)",
            sdk.installed_version.as_deref().unwrap_or("unavailable")
        )?;
        writeln!(
            stdout,
            "  Node: {} (requires >= 22)",
            sdk.node_version.as_deref().unwrap_or("unconfirmed")
        )?;
        if let Some(path) = &sdk.sdk_path {
            writeln!(stdout, "  SDK module: {}", path.display())?;
        }
        match &sdk.global_claude {
            Some(path) => writeln!(stdout, "  Global claude: {}", path.display())?,
            None => writeln!(
                stdout,
                "  Global claude: missing. Install Claude Code on PATH."
            )?,
        }
        if let Some(warning) = &sdk.warning {
            writeln!(stdout, "  warning: {warning}")?;
        }
    }
    write_rex_chats(stdout, &report.rex)?;
    write_agent_skills(stdout, &report.agent_skills)
}

/// Every chat in Rex: whether a waiting message can reach it, and how the last try ended.
fn write_rex_chats(stdout: &mut impl Write, rex: &RexDoctorReport) -> std::io::Result<()> {
    let panes = match rex {
        RexDoctorReport::Listed(panes) => panes,
        RexDoctorReport::Unknown { message } => {
            return writeln!(stdout, "rex: unknown ({message})");
        }
    };
    let setting = "rex_fallback.enabled in settings.jsonc";
    match (panes.enabled, panes.chats.is_empty()) {
        (true, true) => return writeln!(stdout, "rex: messages on, no chats seen"),
        (false, true) => return writeln!(stdout, "rex: messages off ({setting}), no chats seen"),
        (true, false) => writeln!(stdout, "rex: messages on")?,
        (false, false) => writeln!(
            stdout,
            "rex: messages off ({setting}), so no message reaches these chats"
        )?,
    }
    for chat in &panes.chats {
        match &chat.pane {
            RexPaneReport::Bound => write!(stdout, "  {}: bound", chat.session_id)?,
            RexPaneReport::NotBound { reason } => {
                write!(stdout, "  {}: not bound, {reason}", chat.session_id)?;
            }
        }
        match &chat.last_try {
            Some(tried) => writeln!(stdout, "; last try {}: {}", tried.at, tried.outcome)?,
            None => writeln!(stdout, "; no message waited yet")?,
        }
    }
    if panes.omitted > 0 {
        writeln!(stdout, "  and {} more", panes.omitted)?;
    }
    Ok(())
}

fn write_agent_skills(
    stdout: &mut impl Write,
    report: &AgentSkillDoctorReport,
) -> std::io::Result<()> {
    let (enabled, skills) = match report {
        AgentSkillDoctorReport::Looked { enabled, skills } => (enabled, skills),
        AgentSkillDoctorReport::CannotLook { problem } => {
            return writeln!(stdout, "agent skills: {problem}");
        }
    };
    let enabled = match enabled {
        Some(true) => "on",
        Some(false) => "off",
        None => "agent-skill.json cannot be read",
    };
    writeln!(stdout, "agent skills: {enabled}")?;
    for skill in skills {
        let state = match &skill.state {
            SkillState::Current => "current",
            SkillState::Outdated => {
                "from another version; the Router brings it up to date at its next start"
            }
            SkillState::Missing => "missing",
            SkillState::PersonsOwn => "your own, left as it is",
            SkillState::NotUsable(reason) => reason,
            SkillState::NotUsed => "not used on this Mac",
        };
        writeln!(
            stdout,
            "  {} {}: {state}",
            skill.program.name(),
            skill.skill
        )?;
    }
    Ok(())
}

/// The adapter version lines under a provider's line, when doctor read one.
fn write_provider_version(
    stdout: &mut impl Write,
    provider: &ProviderBinaryReport,
) -> std::io::Result<()> {
    let Some(status) = provider.version_status else {
        return Ok(());
    };
    let status = match status {
        ProviderVersionStatus::Qualified => "qualified",
        ProviderVersionStatus::Outdated => "outdated",
        ProviderVersionStatus::UnqualifiedNewer => "unqualified newer",
        ProviderVersionStatus::Unknown => "unknown",
    };
    let installed = provider.installed_version.as_deref().unwrap_or("unknown");
    match provider.qualified_version {
        Some(qualified) => writeln!(
            stdout,
            "    version: {installed} ({status}; Router qualifies {qualified})"
        )?,
        None => writeln!(stdout, "    version: {installed} ({status})")?,
    }
    if let Some(warning) = &provider.version_warning {
        writeln!(stdout, "    warning: {warning}")?;
    }
    Ok(())
}
