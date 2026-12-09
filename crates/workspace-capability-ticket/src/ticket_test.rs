use super::{
    MAX_SWITCHBOARD_TICKET_BYTES, MAX_TICKET_TTL_MS, MAX_WORKSPACE_GRANTS,
    ML_DSA_65_SIGNATURE_BYTES, TICKET_V1_SIGNED_PREFIX, TicketBody, TicketBuildError,
    WorkspaceGrant,
};
use crate::identifiers::{
    MachineId, OrganizationId, PersonId, TicketId, TicketKeyId, WorkspaceId, WorkspacePermissions,
};

fn v7_with_u16_tail(tail: u16) -> [u8; 16] {
    let [hi, lo] = tail.to_be_bytes();
    [
        0x01, 0xa2, 0x57, 0x00, 0x00, 0x00, 0x70, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, hi, lo,
    ]
}

fn sample_body() -> TicketBody {
    TicketBody::try_new(
        "01a25700-0000-7000-8000-000000000001".parse().unwrap(),
        "01a25700-0000-7000-8000-000000000002".parse().unwrap(),
        "01a25700-0000-7000-8000-000000000003".parse().unwrap(),
        "01a25700-0000-7000-8000-000000000004".parse().unwrap(),
        "01a25700-0000-7000-8000-000000000005".parse().unwrap(),
        1_800_000_000_000,
        1_800_000_300_000,
        7,
        3,
        vec![
            WorkspaceGrant {
                workspace_id: "01a25700-0000-7000-8000-000000000010".parse().unwrap(),
                permissions: WorkspacePermissions::Read,
                workspace_auth_epoch: 11,
                allowance_generation: 21,
            },
            WorkspaceGrant {
                workspace_id: "01a25700-0000-7000-8000-000000000011".parse().unwrap(),
                permissions: WorkspacePermissions::ReadWrite,
                workspace_auth_epoch: 12,
                allowance_generation: 22,
            },
        ],
    )
    .unwrap()
}

#[test]
fn encoded_body_matches_independently_built_track1_wire_layout() {
    let body = sample_body();
    let encoded = body.encode_body();

    // Independent Track 1 §1.1 assembly (offset by offset).
    let mut expected = Vec::new();
    expected.extend_from_slice(&[0x01, 0x01]);
    expected.extend_from_slice(&v7_with_u16_tail(0x0001));
    expected.extend_from_slice(&v7_with_u16_tail(0x0002));
    expected.extend_from_slice(&v7_with_u16_tail(0x0003));
    expected.extend_from_slice(&v7_with_u16_tail(0x0004));
    expected.extend_from_slice(&v7_with_u16_tail(0x0005));
    expected.extend_from_slice(&1_800_000_000_000_u64.to_be_bytes());
    expected.extend_from_slice(&1_800_000_300_000_u64.to_be_bytes());
    expected.extend_from_slice(&7_i64.to_be_bytes());
    expected.extend_from_slice(&3_i64.to_be_bytes());
    expected.extend_from_slice(&2_u16.to_be_bytes());
    expected.extend_from_slice(&v7_with_u16_tail(0x0010));
    expected.push(0x01);
    expected.extend_from_slice(&11_u64.to_be_bytes());
    expected.extend_from_slice(&21_u64.to_be_bytes());
    expected.extend_from_slice(&v7_with_u16_tail(0x0011));
    expected.push(0x03);
    expected.extend_from_slice(&12_u64.to_be_bytes());
    expected.extend_from_slice(&22_u64.to_be_bytes());
    expected.extend_from_slice(&0_u16.to_be_bytes());

    assert_eq!(encoded.len(), 118 + 33 * 2);
    assert_eq!(encoded, expected);

    let signed_message = body.signed_message();
    assert!(signed_message.starts_with(TICKET_V1_SIGNED_PREFIX));
    assert_eq!(&signed_message[TICKET_V1_SIGNED_PREFIX.len()..], encoded);
}

#[test]
fn worst_case_160_workspace_ticket_matches_r1_wire_and_base64url_sizes() {
    let grants: Vec<WorkspaceGrant> = (1_u16..=160)
        .map(|index| WorkspaceGrant {
            workspace_id: WorkspaceId::from_bytes(v7_with_u16_tail(0x1000 + index)).unwrap(),
            permissions: WorkspacePermissions::ReadWrite,
            workspace_auth_epoch: u64::from(index),
            allowance_generation: u64::from(index) + 100,
        })
        .collect();
    let body = TicketBody::try_new(
        TicketKeyId::from_bytes(v7_with_u16_tail(1)).unwrap(),
        TicketId::from_bytes(v7_with_u16_tail(2)).unwrap(),
        OrganizationId::from_bytes(v7_with_u16_tail(3)).unwrap(),
        PersonId::from_bytes(v7_with_u16_tail(4)).unwrap(),
        MachineId::from_bytes(v7_with_u16_tail(5)).unwrap(),
        1_800_000_000_000,
        1_800_000_300_000,
        1,
        1,
        grants,
    )
    .unwrap();
    let encoded_body = body.encode_body();
    assert_eq!(encoded_body.len() + ML_DSA_65_SIGNATURE_BYTES, 8_707);

    let signature = Box::new([0xA5_u8; ML_DSA_65_SIGNATURE_BYTES]);
    let token = body.encode_signed_token(&signature);
    assert_eq!(token.len(), 11_610);
    assert!(token.len() <= MAX_SWITCHBOARD_TICKET_BYTES);
    assert!(!token.contains('='));
}

#[test]
fn ticket_body_constructor_rejects_invalid_grant_counts_order_and_ttl() {
    let kid = TicketKeyId::from_bytes(v7_with_u16_tail(1)).unwrap();
    let tid = TicketId::from_bytes(v7_with_u16_tail(2)).unwrap();
    let org = OrganizationId::from_bytes(v7_with_u16_tail(3)).unwrap();
    let person = PersonId::from_bytes(v7_with_u16_tail(4)).unwrap();
    let machine = MachineId::from_bytes(v7_with_u16_tail(5)).unwrap();
    let ws1 = WorkspaceGrant {
        workspace_id: WorkspaceId::from_bytes(v7_with_u16_tail(10)).unwrap(),
        permissions: WorkspacePermissions::Read,
        workspace_auth_epoch: 1,
        allowance_generation: 1,
    };
    let ws2 = WorkspaceGrant {
        workspace_id: WorkspaceId::from_bytes(v7_with_u16_tail(11)).unwrap(),
        permissions: WorkspacePermissions::Write,
        workspace_auth_epoch: 2,
        allowance_generation: 2,
    };

    assert_eq!(
        TicketBody::try_new(kid, tid, org, person, machine, 1_000, 2_000, 1, 1, vec![]),
        Err(TicketBuildError::InvalidGrantCount { count: 0 })
    );

    let too_many: Vec<_> = (1_u16..=(u16::try_from(MAX_WORKSPACE_GRANTS).unwrap() + 1))
        .map(|i| WorkspaceGrant {
            workspace_id: WorkspaceId::from_bytes(v7_with_u16_tail(i)).unwrap(),
            permissions: WorkspacePermissions::Read,
            workspace_auth_epoch: 1,
            allowance_generation: 1,
        })
        .collect();
    assert_eq!(
        TicketBody::try_new(kid, tid, org, person, machine, 1_000, 2_000, 1, 1, too_many),
        Err(TicketBuildError::InvalidGrantCount { count: 161 })
    );

    assert_eq!(
        TicketBody::try_new(
            kid,
            tid,
            org,
            person,
            machine,
            1_000,
            2_000,
            1,
            1,
            vec![ws2, ws1]
        ),
        Err(TicketBuildError::UnsortedOrDuplicateGrants)
    );
    assert_eq!(
        TicketBody::try_new(
            kid,
            tid,
            org,
            person,
            machine,
            1_000,
            2_000,
            1,
            1,
            vec![ws1, ws1]
        ),
        Err(TicketBuildError::UnsortedOrDuplicateGrants)
    );
    assert_eq!(
        TicketBody::try_new(
            kid,
            tid,
            org,
            person,
            machine,
            1_000,
            1_000,
            1,
            1,
            vec![ws1]
        ),
        Err(TicketBuildError::InvalidTimeOrder)
    );
    assert_eq!(
        TicketBody::try_new(
            kid,
            tid,
            org,
            person,
            machine,
            2_000,
            1_000,
            1,
            1,
            vec![ws1]
        ),
        Err(TicketBuildError::InvalidTimeOrder)
    );
    assert_eq!(
        TicketBody::try_new(
            kid,
            tid,
            org,
            person,
            machine,
            1_000,
            1_000 + MAX_TICKET_TTL_MS + 1,
            1,
            1,
            vec![ws1],
        ),
        Err(TicketBuildError::TtlExceedsMaximum)
    );
}
