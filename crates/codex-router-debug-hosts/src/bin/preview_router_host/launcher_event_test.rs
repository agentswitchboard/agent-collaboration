use super::*;

const MACHINE: &str = "019f0000-0000-7000-8000-000000000003";

/// The words that `verification/preview/preview-schemas.ts` reads.
#[test]
fn events_keep_the_names_that_preview_up_reads() {
    let machine_id: MachineId = MACHINE.parse().unwrap();
    let service_id = UuidIdentity::try_from(MACHINE.to_owned()).unwrap();
    let code = LauncherEvent::DeviceCode {
        user_code: "SHOP-LION",
        verification_link: "http://127.0.0.1:45003/device",
        machine_id: &machine_id,
    };
    assert_eq!(
        serde_json::to_value(&code).unwrap(),
        serde_json::json!({
            "event": "deviceCode",
            "userCode": "SHOP-LION",
            "verificationLink": "http://127.0.0.1:45003/device",
            "machineId": MACHINE,
        })
    );
    let ready = LauncherEvent::Ready {
        machine_id: &machine_id,
        service_id: &service_id,
        mcp_port: 45002,
        router_port: 45001,
        child_pids: vec![7, 9],
    };
    assert_eq!(
        serde_json::to_value(&ready).unwrap(),
        serde_json::json!({
            "event": "ready",
            "machineId": MACHINE,
            "serviceId": MACHINE,
            "mcpPort": 45002,
            "routerPort": 45001,
            "childPids": [7, 9],
        })
    );
}

#[test]
fn only_this_hosts_own_children_are_named() {
    let listing = "  10     1 /sbin/launchd\n  71    70 /x/codex-router\n  72    70 /x/codex\n  73    71 /x/other\n  74    70 /bin/ps\n";
    assert_eq!(children_in(listing, 70), [71, 72]);
}
