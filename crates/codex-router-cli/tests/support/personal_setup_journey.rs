//! `codex-router setup` and `doctor`, compiled, beside the running Host of the journey.
use super::check;
use std::path::Path;

/// `person` becomes a home in which only Codex was used.
pub async fn setup_goes_in_and_out(
    binary: &Path,
    router_root: &Path,
    person: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let file = person.join(".codex/config.toml");
    std::fs::create_dir_all(person.join(".codex"))?;
    std::fs::write(&file, "model = \"mine\"\n")?;
    let run = async |arguments: &[&str]| -> Result<String, Box<dyn std::error::Error>> {
        let output = tokio::process::Command::new(binary)
            .args(arguments)
            .arg("--router-root")
            .arg(router_root)
            .env_clear()
            .env("HOME", person)
            .env("PATH", "/usr/bin:/bin")
            .env("OTEL_SDK_DISABLED", "true")
            .output()
            .await?;
        let errors = String::from_utf8_lossy(&output.stderr);
        check(output.status.success(), &format!("{arguments:?}: {errors}"))?;
        Ok(String::from_utf8(output.stdout)?)
    };

    let before = run(&["doctor"]).await?;
    check(before.contains("agent-router-session: missing"), &before)?;
    run(&["setup", "apply"]).await?;
    let settings = std::fs::read_to_string(&file)?;
    let settings: toml::Table = settings.parse()?;
    let address = settings
        .get("mcp_servers")
        .and_then(|servers| servers.get("agent-router-session")?.get("url")?.as_str())
        .ok_or("the server has no address")?;
    let host: serde_json::Value = serde_json::from_str(&run(&["doctor", "--json"]).await?)?;
    let port = host
        .pointer("/host/mcp_port")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| format!("doctor names no port: {host}"))?;
    check(
        address == format!("http://127.0.0.1:{port}/mcp/session"),
        address,
    )?;
    let after = run(&["setup", "show"]).await?;
    check(after.contains("Codex: 3 of 3 servers"), &after)?;
    run(&["setup", "undo"]).await?;
    check(
        std::fs::read_to_string(&file)? == "model = \"mine\"\n",
        "undo gives the file back",
    )
}
