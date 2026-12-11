use super::{
    AllowanceAuthorityChange, AllowanceAuthorityState, CentralRevocationEvent,
    MembershipAuthorityChange, OrganizationFloorAuthorityState, OrganizationFloorChange,
    PersonFloorAuthorityState, PersonFloorChange, RevocationLogAppend,
};
use base64::Engine as _;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use central_storage::{CorruptReason, RowExpectation, SqlValue, StoreFailure};
use fleet_runtime_ports::ML_DSA_65_PUBLIC_KEY_BYTES;
use workspace_model::workspace_membership::{MembershipState, WorkspaceRole};

const KID: &str = "0195c1e0-0000-7000-8000-000000000020";
const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000a001";
const PERSON: &str = "019f0000-0000-7000-8000-00000000a003";
const MACHINE: &str = "019f0000-0000-7000-8000-00000000a005";

fn bad(column: &str) -> Result<CentralRevocationEvent, StoreFailure> {
    Err(StoreFailure::Corrupt {
        reason: CorruptReason::BadValue {
            column: column.to_owned(),
        },
    })
}

fn round_trips(event: &CentralRevocationEvent) {
    let json = serde_json::to_string(event).unwrap();
    assert_eq!(
        CentralRevocationEvent::decode_stored(event.event_kind(), &json),
        Ok(event.clone()),
        "{json}"
    );
}

fn membership(state: MembershipState, role: WorkspaceRole) -> MembershipAuthorityChange {
    MembershipAuthorityChange {
        workspace_id: WORKSPACE.parse().unwrap(),
        person_id: PERSON.parse().unwrap(),
        workspace_auth_epoch: 3,
        state,
        role,
    }
}

#[test]
fn every_kind_round_trips_through_its_stored_form() {
    let public_key_b64url = URL_SAFE_NO_PAD.encode([0xA5_u8; ML_DSA_65_PUBLIC_KEY_BYTES]);
    for event in [
        CentralRevocationEvent::TicketKeyStaged {
            kid: KID.to_owned(),
            public_key_b64url,
        },
        CentralRevocationEvent::TicketKeyActivated {
            kid: KID.to_owned(),
        },
        CentralRevocationEvent::TicketKeyGraced {
            kid: KID.to_owned(),
        },
        CentralRevocationEvent::TicketKeyRetired {
            kid: KID.to_owned(),
        },
        CentralRevocationEvent::TicketKeyRevoked {
            kid: KID.to_owned(),
        },
        CentralRevocationEvent::MembershipChanged(membership(
            MembershipState::Active,
            WorkspaceRole::WorkspaceOperator,
        )),
        CentralRevocationEvent::AllowanceChanged(AllowanceAuthorityChange {
            machine_id: MACHINE.parse().unwrap(),
            workspace_id: WORKSPACE.parse().unwrap(),
            allowance_generation: 2,
            state: AllowanceAuthorityState::Withdrawn,
        }),
        CentralRevocationEvent::PersonFloorChanged(PersonFloorChange {
            person_id: PERSON.parse().unwrap(),
            minimum_revision: 7,
            state: PersonFloorAuthorityState::Inactive,
        }),
        CentralRevocationEvent::OrganizationFloorChanged(OrganizationFloorChange {
            minimum_revision: 9,
            state: OrganizationFloorAuthorityState::Stopped,
        }),
    ] {
        round_trips(&event);
    }
}

/// The SQL `json_object` payload writes the owning row's stored codes; decoding reads them back.
#[test]
fn a_membership_payload_written_from_stored_codes_decodes() {
    let json = format!(
        r#"{{"kind":"membership_changed","workspace_id":"{WORKSPACE}","person_id":"{PERSON}","workspace_auth_epoch":4,"state":"removed","role":"workspace_manager"}}"#
    );
    let decoded = CentralRevocationEvent::decode_stored("membership_changed", &json).unwrap();
    let CentralRevocationEvent::MembershipChanged(change) = decoded else {
        panic!("{decoded:?}");
    };
    assert_eq!(change.workspace_auth_epoch, 4);
    assert_eq!(change.state, MembershipState::Removed);
    assert_eq!(change.role, WorkspaceRole::WorkspaceManager);
    assert!(
        !change.reads_sessions(),
        "a removed membership reads nothing"
    );
}

/// `ReadSessions` comes from the one role resolver: both assignable roles read while active,
/// the reserved member role never does.
#[test]
fn reads_sessions_follows_the_role_resolver_and_the_state() {
    assert!(membership(MembershipState::Active, WorkspaceRole::WorkspaceManager).reads_sessions());
    assert!(membership(MembershipState::Active, WorkspaceRole::WorkspaceOperator).reads_sessions());
    assert!(!membership(MembershipState::Active, WorkspaceRole::WorkspaceMember).reads_sessions());
    assert!(
        !membership(MembershipState::Removed, WorkspaceRole::WorkspaceOperator).reads_sessions()
    );
}

/// `DriveSessions` comes from the same resolver (`mac-cutover/DEL-16`): both assignable roles
/// drive while active; the reserved member role and a removed membership never do.
#[test]
fn drives_sessions_follows_the_role_resolver_and_the_state() {
    assert!(membership(MembershipState::Active, WorkspaceRole::WorkspaceManager).drives_sessions());
    assert!(
        membership(MembershipState::Active, WorkspaceRole::WorkspaceOperator).drives_sessions()
    );
    assert!(!membership(MembershipState::Active, WorkspaceRole::WorkspaceMember).drives_sessions());
    assert!(
        !membership(MembershipState::Removed, WorkspaceRole::WorkspaceManager).drives_sessions()
    );
}

#[test]
fn damaged_authority_payloads_are_corrupt() {
    for (kind, json) in [
        (
            "membership_changed",
            format!(
                r#"{{"kind":"membership_changed","workspace_id":"{WORKSPACE}","person_id":"{PERSON}","workspace_auth_epoch":0,"state":"active","role":"workspace_manager"}}"#
            ),
        ),
        (
            "membership_changed",
            format!(
                r#"{{"kind":"membership_changed","workspace_id":"{WORKSPACE}","person_id":"{PERSON}","workspace_auth_epoch":1,"state":"left","role":"workspace_manager"}}"#
            ),
        ),
        (
            "membership_changed",
            format!(
                r#"{{"kind":"membership_changed","workspace_id":"{WORKSPACE}","person_id":"{PERSON}","workspace_auth_epoch":1,"state":"active","role":"workspaceManager"}}"#
            ),
        ),
        (
            "membership_changed",
            format!(
                r#"{{"kind":"membership_changed","workspace_id":"{WORKSPACE}","person_id":"{PERSON}","workspace_auth_epoch":1,"state":"active","role":"workspace_manager","extra":1}}"#
            ),
        ),
        (
            "allowance_changed",
            format!(
                r#"{{"kind":"allowance_changed","machine_id":"{MACHINE}","workspace_id":"{WORKSPACE}","allowance_generation":1,"state":"paused"}}"#
            ),
        ),
        (
            "allowance_changed",
            format!(
                r#"{{"kind":"allowance_changed","machine_id":"0195c1e0-0000-4000-8000-000000000020","workspace_id":"{WORKSPACE}","allowance_generation":1,"state":"active"}}"#
            ),
        ),
        (
            "person_floor_changed",
            format!(
                r#"{{"kind":"person_floor_changed","person_id":"{PERSON}","minimum_revision":1,"state":"stopped"}}"#
            ),
        ),
        (
            "organization_floor_changed",
            r#"{"kind":"organization_floor_changed","minimum_revision":1,"state":"inactive"}"#
                .to_owned(),
        ),
    ] {
        assert_eq!(
            CentralRevocationEvent::decode_stored(kind, &json),
            bad("payload_json"),
            "{json}"
        );
    }
}

#[test]
fn staged_keys_require_a_canonical_unpadded_1952_byte_public_key() {
    let valid = [0xA5_u8; ML_DSA_65_PUBLIC_KEY_BYTES];
    let canonical = URL_SAFE_NO_PAD.encode(valid);
    let mut non_canonical = canonical;
    // 1952 % 3 == 2: the last symbol carries two unused low bits; setting one is non-canonical.
    let last = non_canonical.pop().unwrap();
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let index = alphabet.iter().position(|&c| c == last as u8).unwrap();
    non_canonical.push(alphabet[index ^ 1] as char);
    for public_key_b64url in [
        "AAAA".to_owned(),
        URL_SAFE.encode(valid),
        non_canonical,
        URL_SAFE_NO_PAD.encode([0xA5_u8; ML_DSA_65_PUBLIC_KEY_BYTES - 1]),
        URL_SAFE_NO_PAD.encode([0xA5_u8; ML_DSA_65_PUBLIC_KEY_BYTES + 1]),
    ] {
        let event = CentralRevocationEvent::TicketKeyStaged {
            kid: KID.to_owned(),
            public_key_b64url,
        };
        let json = serde_json::to_string(&event).unwrap();
        assert_eq!(
            CentralRevocationEvent::decode_stored(event.event_kind(), &json),
            bad("payload_json")
        );
    }
}

#[test]
fn key_ids_must_be_canonical_uuid_v7() {
    for kid in [
        "0195c1e0-0000-4000-8000-000000000020",
        "0195C1E0-0000-7000-8000-000000000020",
        "not-a-uuid",
    ] {
        for event in [
            CentralRevocationEvent::TicketKeyActivated {
                kid: kid.to_owned(),
            },
            CentralRevocationEvent::TicketKeyRevoked {
                kid: kid.to_owned(),
            },
        ] {
            let json = serde_json::to_string(&event).unwrap();
            assert_eq!(
                CentralRevocationEvent::decode_stored(event.event_kind(), &json),
                bad("payload_json")
            );
        }
    }
}

#[test]
fn an_unknown_or_mismatched_kind_is_refused() {
    assert_eq!(
        CentralRevocationEvent::decode_stored(
            "member_revoked_future_v99",
            r#"{"kind":"member_revoked_future_v99"}"#
        ),
        Err(StoreFailure::Corrupt {
            reason: CorruptReason::UnknownKind {
                column: "event_kind".to_owned(),
            },
        })
    );
    assert_eq!(
        CentralRevocationEvent::decode_stored(
            "ticket_key_revoked",
            &format!(r#"{{"kind":"ticket_key_retired","kid":"{KID}"}}"#),
        ),
        bad("event_kind")
    );
}

/// Each authority append reads exactly one owning row, so a missing row fails the whole batch.
#[test]
fn authority_appends_derive_from_exactly_one_owning_row() {
    let append = RevocationLogAppend {
        log_id: "019f0000-0000-7000-8000-00000000c001",
        at: "2026-12-09T10:00:00.000Z",
    };
    let workspace = WORKSPACE.parse().unwrap();
    let person = PERSON.parse().unwrap();
    for (statement, table) in [
        (
            append.membership(&workspace, &person),
            "FROM workspace_members",
        ),
        (
            append.allowance(MACHINE, WORKSPACE),
            "FROM login_machine_allowances",
        ),
        (
            append.person_floor("019f0000-0000-7000-8000-00000000d001", PERSON),
            "FROM signin_person_authorization_floors",
        ),
        (
            append.organization_floor("019f0000-0000-7000-8000-00000000d001"),
            "FROM signin_authorization_floors",
        ),
    ] {
        assert_eq!(statement.expect, RowExpectation::Exactly(1));
        assert!(
            statement.statement.sql.contains(table),
            "{}",
            statement.statement.sql
        );
        assert!(
            statement
                .statement
                .sql
                .starts_with("INSERT INTO central_revocation_log")
        );
        assert_eq!(
            statement.statement.args[0],
            SqlValue::Text(append.log_id.to_owned())
        );
    }
    assert!(
        append
            .ticket_key(&CentralRevocationEvent::MembershipChanged(membership(
                MembershipState::Active,
                WorkspaceRole::WorkspaceManager,
            )))
            .is_err(),
        "authority rows are never written from caller-held values"
    );
}
