//! The skills in the four programs of a person, brought by the compiled Host at its start.
use super::check;
use router_clock::{RuntimeClock as _, SystemRuntimeClock, timeout};
use std::{path::Path, time::Duration};

/// The person has used all four programs before the Host starts.
pub fn programs_were_used(home: &Path) -> std::io::Result<()> {
    for folder in [".claude", ".codex", ".gemini/antigravity-cli", ".cursor"] {
        std::fs::create_dir_all(home.join(folder))?;
    }
    Ok(())
}

/// Nobody ran a command for it, and `doctor` says it too.
pub async fn the_host_brought_the_skill(
    binary: &Path,
    router_root: &Path,
    home: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let source = include_str!("../../../../agent-skills/agent-collaboration/SKILL.md");
    // The start step works beside the Host's start. Cursor's is the last file that it writes.
    let last = home.join(".cursor/skills/agent-collaboration/SKILL.md");
    let clock = SystemRuntimeClock::new();
    timeout(&clock, Duration::from_secs(20), async {
        while !last.exists() {
            clock.sleep_for(Duration::from_millis(20)).await;
        }
    })
    .await
    .map_err(|_| "the Host's start brought no skill")?;
    for skills in [
        ".claude/skills",
        ".codex/skills",
        ".gemini/config/skills",
        ".cursor/skills",
    ] {
        let folder = home.join(skills).join("agent-collaboration");
        check(
            std::fs::read_to_string(folder.join("SKILL.md"))?.starts_with(source),
            skills,
        )?;
        check(folder.join("references/mcp-usage.md").is_file(), skills)?;
    }
    let doctor = tokio::process::Command::new(binary)
        .args(["doctor", "--router-root"])
        .arg(router_root)
        .env("HOME", home)
        .env("OTEL_SDK_DISABLED", "true")
        .output()
        .await?;
    let told = String::from_utf8(doctor.stdout)?;
    for program in ["Claude", "Codex", "Antigravity", "Cursor"] {
        check(
            told.contains(&format!("{program} agent-collaboration: current")),
            &told,
        )?;
    }
    Ok(())
}
