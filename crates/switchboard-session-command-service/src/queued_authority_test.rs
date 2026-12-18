use switchboard_session_ports::{
    AdmittedTicketBinding, TicketAuthorityFloors, TicketFence, WorkspaceFence,
};
use switchboard_session_read_service::ReleaseFence;
use workspace_ids::TicketAuthoritySyncId;

use super::{queued_authority, restored_fence};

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
fn a_kept_ticket_fence_is_rebound_to_the_feed_session_ready_now_and_nothing_else_changes() {
    let admitted = ticketed(id(10));
    let kept = queued_authority(&admitted);
    assert_eq!(
        restored_fence(&kept, Some(id(11))),
        Some(ticketed(id(11))),
        "every kept value returns; only the feed session is the one ready now"
    );
}

#[test]
fn a_kept_ticket_fence_has_no_fence_while_no_feed_session_is_ready() {
    let kept = queued_authority(&ticketed(id(10)));
    assert_eq!(restored_fence(&kept, None), None);
}

#[test]
fn the_local_owner_without_a_ticket_needs_no_feed_session() {
    let owner = ReleaseFence {
        session: None,
        person_id: id(1),
        ticket: None,
        workspaces: Vec::new(),
    };
    assert_eq!(restored_fence(&queued_authority(&owner), None), Some(owner));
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
