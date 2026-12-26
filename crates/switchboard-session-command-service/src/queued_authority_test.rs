use switchboard_session_ports::{
    AdmittedTicketBinding, TicketAuthorityFloors, TicketFence, WorkspaceFence,
};
use switchboard_session_read_service::ReleaseFence;
use workspace_ids::TicketAuthoritySyncId;

use super::queued_authority;
use switchboard_session_read_service::{RevocationGate, WaitingPermission};
fn gate() -> RevocationGate {
    RevocationGate::new(std::sync::Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
}

fn id<Parsed: std::str::FromStr>(suffix: u32) -> Parsed
where
    Parsed::Err: std::fmt::Debug,
{
    format!("019f0000-0000-7000-8000-{suffix:012x}")
        .parse()
        .expect("UUIDv7")
}

fn ticketed(feed_epoch: TicketAuthoritySyncId) -> ReleaseFence {
    ReleaseFence {
        session: None,
        person_id: id(1),
        ticket: Some(TicketFence {
            floors: TicketAuthorityFloors {
                organization_revision: 4,
                person_revision: 7,
            },
            binding: AdmittedTicketBinding {
                kid: id(2),
                expires_at_ms: 9_000,
                feed_epoch,
            },
        }),
        workspaces: vec![WorkspaceFence {
            workspace_id: id(3),
            workspace_auth_epoch: 2,
            allowance_generation: 5,
        }],
    }
}

#[test]
fn a_kept_ticket_needs_the_whole_current_snapshot_but_no_rebinding() {
    let kept = queued_authority(&ticketed(id(10)));
    let gate = gate();
    assert!(matches!(
        gate.waiting_permission(&kept),
        WaitingPermission::Unknown { .. }
    ));
    gate.record_organization(4, Some(true));
    gate.record_person(&id(1), 7, Some(true));
    gate.record_membership(&id(1), &id(3), 2, Some(true));
    gate.record_allowance(&id(3), 5, Some(true));
    gate.ticket_key_published(id(2));
    gate.authority_ready(id(11));
    assert_eq!(gate.waiting_permission(&kept), WaitingPermission::Deliver);
    gate.record_person(&id(1), 6, Some(false));
    assert_eq!(gate.waiting_permission(&kept), WaitingPermission::Deliver);
    gate.record_person(&id(1), 8, Some(false));
    gate.record_person(&id(1), 7, Some(true));
    assert_eq!(gate.waiting_permission(&kept), WaitingPermission::Withdrawn);
}

#[test]
fn the_local_owner_without_a_ticket_needs_no_feed_session() {
    let owner = ReleaseFence {
        session: None,
        person_id: id(1),
        ticket: None,
        workspaces: Vec::new(),
    };
    assert_eq!(
        gate().waiting_permission(&queued_authority(&owner)),
        WaitingPermission::Deliver
    );
}

#[test]
fn the_kept_authority_names_no_secret_and_no_feed_session() {
    let kept = queued_authority(&ticketed(id(10)));
    let stored = serde_json::to_value(&kept).expect("encode");
    let ticket = stored.get("ticket").expect("ticket values");
    let mut keys: Vec<&str> = ticket
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "expiresAtMs",
            "organizationRevision",
            "personRevision",
            "signingKeyId"
        ]
    );
}
