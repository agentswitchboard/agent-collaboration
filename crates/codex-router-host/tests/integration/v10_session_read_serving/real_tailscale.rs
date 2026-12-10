//! This machine's real Tailscale, for V10 case 7's real-route freeze gate (`pq-cryptography/V2`,
//! Reviewer A1): its CLI's JSON answers, and a caller that reaches the session endpoint as a
//! tailnet peer does, over HTTPS at this node's own name with normal certificate checks.

use std::num::NonZeroU16;

use serde_json::Value;

use super::read_client::DirectReader;

/// The variable that names the isolated HTTPS port the caller allocated for the gate.
pub(super) const REAL_TAILSCALE_PORT_ENV: &str = "V10_REAL_TAILSCALE_HTTPS_PORT";

/// Serve-status reads made while the stopped Host's foreground Serve leaves the configuration;
/// each is one real CLI exchange, so no clock is read while it waits.
const SERVE_STATUS_ATTEMPTS: usize = 200;

/// The isolated HTTPS port the caller allocated, or a failure naming the variable.
pub(super) fn allocated_https_port() -> NonZeroU16 {
    let value = std::env::var(REAL_TAILSCALE_PORT_ENV)
        .unwrap_or_else(|_| panic!("{REAL_TAILSCALE_PORT_ENV} must name the isolated HTTPS port"));
    value.parse().unwrap_or_else(|_| {
        panic!("{REAL_TAILSCALE_PORT_ENV}={value:?} is not a port from 1 to 65535")
    })
}

/// The JSON `tailscale <arguments>` prints.
pub(super) fn tailscale_json(arguments: &[&str]) -> Value {
    let output = std::process::Command::new("tailscale")
        .args(arguments)
        .output()
        .expect("the tailscale CLI runs");
    assert!(
        output.status.success(),
        "tailscale {arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("tailscale prints JSON")
}

/// The session endpoint as another tailnet node reaches it through Tailscale Serve on
/// `https_port`.
pub(super) fn tailnet_https_reader(https_port: NonZeroU16) -> DirectReader {
    let status = tailscale_json(&["status", "--json"]);
    let name = status["Self"]["DNSName"]
        .as_str()
        .expect("this node's tailnet name")
        .trim_end_matches('.')
        .to_owned();
    DirectReader::remote(format!("https://{name}:{https_port}/mcp/session"))
}

/// Waits until `tailscale serve status --json` reads `before` again, answering what it read
/// last.
pub(super) fn serve_status_after_stop(before: &Value) -> Value {
    let mut status = tailscale_json(&["serve", "status", "--json"]);
    for _ in 0..SERVE_STATUS_ATTEMPTS {
        if &status == before {
            break;
        }
        std::thread::yield_now();
        status = tailscale_json(&["serve", "status", "--json"]);
    }
    status
}
