//! Test fixture: a real ticket authority feed, synced into a real gate, and tickets signed with
//! a real ML-DSA-65 key over the canonical v1 message, for the session read and command
//! admission tests. Declared once by the package's unit tests and once by its integration
//! aggregate.

use std::sync::Arc;

use aws_lc_rs::signature::{KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_link_protocol::ticket_authority_feed::{
    AuthorityFloor, PublishedKeyState, PublishedTicketKey, RevocationSyncChunk,
    RevocationSyncReady, TicketAuthorityFeedFrame,
};
use router_clock::{ManualClock, RuntimeClock};
use switchboard_central_link::ticket_authority_lane::TicketAuthoritySink;
use switchboard_session_read_service::RevocationGate;
use switchboard_ticket_authority::{FeedBinding, TicketAuthorityGate};
use workspace_capability_ticket::{
    ML_DSA_65_SIGNATURE_BYTES, MachineId, OrganizationId, PersonId, TicketBody, TicketId,
    TicketKeyId, WorkspaceGrant, WorkspaceId as TicketWorkspaceId, WorkspacePermissions,
};

/// 2027-01-15T08:00:00Z.
pub(crate) const NOW_MS: u64 = 1_800_000_000_000;
pub(crate) const ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000c001";
pub(crate) const MACHINE: &str = "019f0000-0000-7000-8000-00000000c003";
/// The Mac's enrolled owner.
pub(crate) const OWNER: &str = "019f0000-0000-7000-8000-00000000c002";
/// Another member of the organization.
pub(crate) const OTHER_PERSON: &str = "019f0000-0000-7000-8000-00000000c00a";
const KID: &str = "019f0000-0000-7000-8000-00000000c006";
const SYNC: &str = "019f0000-0000-7000-8000-00000000c008";

/// A UUIDv7 text whose last two bytes are `tail`.
pub(crate) fn v7(tail: u16) -> String {
    format!("019f0000-0000-7000-8000-00000000{tail:04x}")
}

fn bytes(text: &str) -> [u8; 16] {
    uuid::Uuid::parse_str(text).expect("uuid").into_bytes()
}

/// The `index`th workspace the fixture's members read, from 1.
pub(crate) fn workspace(index: u16) -> String {
    v7(0x1000 + index)
}

fn key_pair() -> PqdsaKeyPair {
    PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[11_u8; 32]).expect("key")
}

/// A synced feed over `workspaces` workspaces: the owner reads all of them, the other person
/// reads only the first.
pub(crate) struct ReadTicketFixture {
    pub(crate) clock: Arc<ManualClock>,
    pub(crate) gate: Arc<TicketAuthorityGate>,
    workspaces: u16,
}

impl ReadTicketFixture {
    pub(crate) fn synced(workspaces: u16) -> Self {
        let clock = Arc::new(ManualClock::new(
            chrono::DateTime::from_timestamp_millis(i64::try_from(NOW_MS).expect("ms"))
                .expect("time"),
        ));
        let runtime_clock: Arc<dyn RuntimeClock> = clock.clone();
        let gate = Arc::new(TicketAuthorityGate::new(
            Arc::new(RevocationGate::new(Arc::clone(&runtime_clock))),
            runtime_clock,
        ));
        let fixture = Self {
            clock,
            gate,
            workspaces,
        };
        fixture.sync();
        fixture
    }

    /// A gate whose feed never synced: every ticket is unavailable.
    pub(crate) fn unsynced() -> Self {
        let fixture = Self::synced(1);
        fixture.gate.link_lost();
        fixture
    }

    fn sync(&self) {
        let sync_id: workspace_ids::TicketAuthoritySyncId = SYNC.parse().expect("sync");
        let mut floors = vec![
            AuthorityFloor::Organization {
                revision: 1,
                admits: true,
            },
            AuthorityFloor::Person {
                person_id: OWNER.parse().expect("owner"),
                revision: 1,
                admits: true,
            },
            AuthorityFloor::Person {
                person_id: OTHER_PERSON.parse().expect("other"),
                revision: 1,
                admits: true,
            },
            AuthorityFloor::Membership {
                person_id: OTHER_PERSON.parse().expect("other"),
                workspace_id: workspace(1).parse().expect("workspace"),
                workspace_auth_epoch: 1,
                reads_sessions: true,
            },
        ];
        for index in 1..=self.workspaces {
            let workspace_id: workspace_ids::WorkspaceId =
                workspace(index).parse().expect("workspace");
            floors.push(AuthorityFloor::Membership {
                person_id: OWNER.parse().expect("owner"),
                workspace_id: workspace_id.clone(),
                workspace_auth_epoch: 1,
                reads_sessions: true,
            });
            floors.push(AuthorityFloor::Allowance {
                workspace_id,
                allowance_generation: 1,
                active: true,
            });
        }
        self.gate.begin(sync_id.clone());
        assert!(
            self.gate
                .receive(TicketAuthorityFeedFrame::SyncChunk(RevocationSyncChunk {
                    sync_id: sync_id.clone(),
                    snapshot_seq: 1,
                    chunk_index: 0,
                    is_last_chunk: true,
                    ticket_keys: vec![PublishedTicketKey {
                        kid: KID.parse().expect("kid"),
                        lifecycle: PublishedKeyState::Active,
                        public_key: URL_SAFE_NO_PAD.encode(key_pair().public_key().as_ref()),
                    }],
                    floors,
                }))
        );
        assert!(
            self.gate
                .receive(TicketAuthorityFeedFrame::Ready(RevocationSyncReady {
                    sync_id,
                    last_stream_seq: 0,
                    ready_durable_seq: 1,
                }))
        );
    }

    pub(crate) fn binding() -> FeedBinding {
        FeedBinding::router(ORGANIZATION, &MACHINE.parse().expect("machine")).expect("binding")
    }

    /// A ticket for `person` granting read and write on workspaces `1..=count`, signed with the
    /// feed's key: admitted, it reads and drives their sessions.
    pub(crate) fn ticket(person: &str, count: u16) -> String {
        Self::ticket_granting(person, count, WorkspacePermissions::ReadWrite)
    }

    /// A ticket for `person` granting `permissions` on workspaces `1..=count`, signed with the
    /// feed's key.
    pub(crate) fn ticket_granting(
        person: &str,
        count: u16,
        permissions: WorkspacePermissions,
    ) -> String {
        let grants = (1..=count)
            .map(|index| WorkspaceGrant {
                workspace_id: TicketWorkspaceId::from_bytes(bytes(&workspace(index)))
                    .expect("workspace"),
                permissions,
                workspace_auth_epoch: 1,
                allowance_generation: 1,
            })
            .collect();
        let body = TicketBody::try_new(
            TicketKeyId::from_bytes(bytes(KID)).expect("kid"),
            TicketId::from_bytes(bytes(&v7(0xc007))).expect("ticket id"),
            OrganizationId::from_bytes(bytes(ORGANIZATION)).expect("organization"),
            PersonId::from_bytes(bytes(person)).expect("person"),
            MachineId::from_bytes(bytes(MACHINE)).expect("machine"),
            NOW_MS - 1_000,
            NOW_MS + 299_000,
            1,
            1,
            grants,
        )
        .expect("ticket body");
        let mut signature = [0_u8; ML_DSA_65_SIGNATURE_BYTES];
        key_pair()
            .sign(&body.signed_message(), &mut signature)
            .expect("sign");
        body.encode_signed_token(&signature)
    }
}
