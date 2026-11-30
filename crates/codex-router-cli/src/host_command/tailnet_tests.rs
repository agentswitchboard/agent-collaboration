//! Literal CLI scenarios from the private Tailnet MCP contract, R1 and R7.

use std::ffi::OsString;

use super::{HostAction, HostCommand};

fn parse_host(arguments: &[&str]) -> Result<HostCommand, String> {
    HostCommand::parse(arguments.iter().map(OsString::from).collect())
}

#[test]
fn tailnet_access_accepts_the_mode_and_retains_explicit_port_authority() {
    let implicit_port = parse_host(&["--remote-access", "tailscale"])
        .expect("R1: opt-in Tailscale access is a valid Host launch");
    let explicit_port = parse_host(&[
        "--remote-access",
        "tailscale",
        "--tailscale-https-port",
        "19743",
    ])
    .expect("R1: the literal default port is valid");

    assert!(implicit_port.runs_foreground());
    assert_eq!(implicit_port.remote_access, explicit_port.remote_access);
    assert_eq!(implicit_port.tailscale_https_port, None);
    assert_eq!(
        explicit_port.tailscale_https_port,
        std::num::NonZeroU16::new(19743)
    );
    assert_ne!(
        implicit_port,
        parse_host(&[]).expect("existing local-only launch"),
        "the opt-in must survive parsing"
    );
}

#[test]
fn tailnet_access_retains_a_selected_nonzero_https_port() {
    let default_port =
        parse_host(&["--remote-access", "tailscale"]).expect("Tailscale access with default port");
    for selected_port in ["9443", "65535"] {
        let selected = parse_host(&[
            "--remote-access",
            "tailscale",
            "--tailscale-https-port",
            selected_port,
        ])
        .expect("R1: a selected nonzero HTTPS port is valid");

        assert_ne!(selected, default_port, "port {selected_port} was discarded");
    }
}

#[test]
fn tailnet_access_options_are_rejected_on_restart_instead_of_silently_ignored() {
    let error = parse_host(&[
        "restart",
        "--remote-access",
        "tailscale",
        "--tailscale-https-port",
        "9443",
    ])
    .expect_err("start-only Tailscale options must not be silently dropped by host restart");

    assert!(error.contains("--remote-access"), "{error}");
    assert!(error.contains("settings.jsonc"), "{error}");

    let root_only = parse_host(&["restart", "--router-root", "/tmp/tailnet-root"])
        .expect("router-root remains global across host subcommands");
    assert_eq!(root_only.action(), HostAction::Restart);
    assert!(!root_only.runs_foreground());
}

#[test]
fn tailnet_access_rejects_unsupported_modes_and_invalid_port_combinations() {
    let rejected_arguments: &[&[&str]] = &[
        &["--remote-access", "funnel"],
        &["--remote-access", "lan"],
        &["--remote-access"],
        &["--tailscale-https-port", "9443"],
        &[
            "--remote-access",
            "tailscale",
            "--tailscale-https-port",
            "0",
        ],
        &[
            "--remote-access",
            "tailscale",
            "--tailscale-https-port",
            "65536",
        ],
        &[
            "--remote-access",
            "tailscale",
            "--tailscale-https-port",
            "-1",
        ],
        &["--remote-access", "tailscale", "--tailscale-https-port"],
    ];

    for arguments in rejected_arguments {
        assert!(
            parse_host(arguments).is_err(),
            "R1 requires rejecting {arguments:?} before launch"
        );
    }
}
