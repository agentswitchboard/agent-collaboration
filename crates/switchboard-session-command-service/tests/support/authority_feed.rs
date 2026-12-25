//! Drive the production receiver with the same grants the command rig issues.
use super::command_rig::{person, workspace};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use central_link_protocol::ticket_authority_feed::{
    AuthorityFloor, PublishedKeyState, PublishedTicketKey, RevocationSyncChunk,
    RevocationSyncReady, TicketAuthorityFeedFrame,
};
use switchboard_central_link::ticket_authority_lane::TicketAuthoritySink;
use switchboard_session_ports::test_support::FIXTURE_TICKET_KID;
use switchboard_ticket_authority::TicketAuthorityGate;
use workspace_ids::TicketAuthoritySyncId;

pub fn snapshot(sync_id: TicketAuthoritySyncId) -> RevocationSyncChunk {
    let mut floors = vec![AuthorityFloor::Organization {
        revision: 1,
        admits: true,
    }];
    for user in [1, 2, 3, 4, 9] {
        floors.push(AuthorityFloor::Person {
            person_id: person(user),
            revision: 1,
            admits: true,
        });
        for space in [1, 7, 9] {
            floors.push(AuthorityFloor::Membership {
                person_id: person(user),
                workspace_id: workspace(space),
                workspace_auth_epoch: 1,
                reads_sessions: true,
            });
        }
    }
    for space in [1, 7, 9] {
        floors.push(AuthorityFloor::Allowance {
            workspace_id: workspace(space),
            allowance_generation: 1,
            active: true,
        });
    }
    RevocationSyncChunk {
        sync_id,
        snapshot_seq: 1,
        chunk_index: 0,
        is_last_chunk: true,
        ticket_keys: vec![PublishedTicketKey {
            kid: FIXTURE_TICKET_KID.parse().expect("fixture key"),
            lifecycle: PublishedKeyState::Active,
            public_key: URL_SAFE_NO_PAD.encode([11_u8; 1952]),
        }],
        floors,
    }
}

pub fn sync(receiver: &TicketAuthorityGate, chunk: RevocationSyncChunk) {
    let sync_id = chunk.sync_id.clone();
    receiver.begin(sync_id.clone());
    assert!(receiver.receive(TicketAuthorityFeedFrame::SyncChunk(chunk)));
    assert!(
        receiver.receive(TicketAuthorityFeedFrame::Ready(RevocationSyncReady {
            sync_id,
            last_stream_seq: 0,
            ready_durable_seq: 1,
        }))
    );
}
