use super::{
    InvalidPermissions, InvalidUuidV7, MachineId, OrganizationId, PersonId, TicketId, TicketKeyId,
    WorkspaceId, WorkspacePermissions,
};

fn sample_v7_bytes(tail: u8) -> [u8; 16] {
    [
        0x01, 0xa2, 0x57, 0x00, 0x00, 0x00, 0x70, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        tail,
    ]
}

#[test]
fn workspace_permissions_accepts_only_nonzero_read_write_bits() {
    for raw in 0_u8..=u8::MAX {
        let parsed = WorkspacePermissions::from_byte(raw);
        match raw {
            0x01 => {
                let perms = parsed.unwrap();
                assert_eq!(perms, WorkspacePermissions::Read);
                assert_eq!(perms.as_byte(), 0x01);
                assert!(perms.allows_read());
                assert!(!perms.allows_write());
            }
            0x02 => {
                let perms = parsed.unwrap();
                assert_eq!(perms, WorkspacePermissions::Write);
                assert_eq!(perms.as_byte(), 0x02);
                assert!(!perms.allows_read());
                assert!(perms.allows_write());
            }
            0x03 => {
                let perms = parsed.unwrap();
                assert_eq!(perms, WorkspacePermissions::ReadWrite);
                assert_eq!(perms.as_byte(), 0x03);
                assert!(perms.allows_read());
                assert!(perms.allows_write());
            }
            other => {
                assert_eq!(parsed, Err(InvalidPermissions { raw: other }));
            }
        }
    }
}

#[test]
fn uuid_v7_identifiers_enforce_version_variant_and_canonical_text() {
    let bytes = sample_v7_bytes(0x01);
    let canonical = "01a25700-0000-7000-8000-000000000001";
    let kid = TicketKeyId::from_bytes(bytes).unwrap();
    assert_eq!(kid.as_bytes(), &bytes);
    assert_eq!(kid.to_string(), canonical);
    assert_eq!(canonical.parse::<TicketKeyId>().unwrap(), kid);
    assert_eq!(canonical.parse::<TicketId>().unwrap().as_bytes(), &bytes);
    assert_eq!(
        canonical.parse::<OrganizationId>().unwrap().as_bytes(),
        &bytes
    );
    assert_eq!(canonical.parse::<PersonId>().unwrap().as_bytes(), &bytes);
    assert_eq!(canonical.parse::<MachineId>().unwrap().as_bytes(), &bytes);
    assert_eq!(canonical.parse::<WorkspaceId>().unwrap().as_bytes(), &bytes);

    let mut v4_bytes = bytes;
    v4_bytes[6] = (v4_bytes[6] & 0x0F) | 0x40;
    assert_eq!(
        TicketKeyId::from_bytes(v4_bytes),
        Err(InvalidUuidV7::WrongVersion {
            field: "TicketKeyId"
        })
    );

    let mut bad_variant = bytes;
    bad_variant[8] &= 0x3F;
    assert_eq!(
        WorkspaceId::from_bytes(bad_variant),
        Err(InvalidUuidV7::WrongVariant {
            field: "WorkspaceId"
        })
    );

    assert_eq!(
        "01A25700-0000-7000-8000-000000000001".parse::<TicketKeyId>(),
        Err(InvalidUuidV7::NonCanonicalText {
            field: "TicketKeyId"
        })
    );
    assert_eq!(
        "not-a-uuid".parse::<TicketKeyId>(),
        Err(InvalidUuidV7::MalformedText {
            field: "TicketKeyId"
        })
    );
}

#[test]
fn random_uuid_bytes_accept_iff_rfc4122_v7() {
    use hegel::generators as gs;
    use std::collections::BTreeMap;

    let mut reached = BTreeMap::from([
        ("accepted", 0_usize),
        ("wrong_version", 0),
        ("wrong_variant", 0),
    ]);
    hegel::Hegel::new(|tc| {
        let mode = tc.draw(gs::integers::<u8>().min_value(0).max_value(2));
        let mut bytes = [0_u8; 16];
        for byte in &mut bytes {
            *byte = tc.draw(gs::integers::<u8>());
        }
        match mode {
            0 => {
                bytes[6] = (bytes[6] & 0x0F) | 0x70;
                bytes[8] = (bytes[8] & 0x3F) | 0x80;
            }
            1 => {
                let bad_version = tc.draw(gs::integers::<u8>().min_value(0).max_value(15));
                let bad_version = if bad_version == 7 { 4 } else { bad_version };
                bytes[6] = (bytes[6] & 0x0F) | (bad_version << 4);
                bytes[8] = (bytes[8] & 0x3F) | 0x80;
            }
            _ => {
                bytes[6] = (bytes[6] & 0x0F) | 0x70;
                bytes[8] &= 0x7F;
            }
        }

        let uuid = uuid::Uuid::from_bytes(bytes);
        let is_valid = uuid.get_version_num() == 7 && uuid.get_variant() == uuid::Variant::RFC4122;
        let parsed = WorkspaceId::from_bytes(bytes);
        assert_eq!(parsed.is_ok(), is_valid);
        match parsed {
            Ok(id) => {
                *reached.get_mut("accepted").unwrap() += 1;
                assert_eq!(id.to_string().parse::<WorkspaceId>(), Ok(id));
            }
            Err(InvalidUuidV7::WrongVersion { .. }) => {
                *reached.get_mut("wrong_version").unwrap() += 1;
            }
            Err(InvalidUuidV7::WrongVariant { .. }) => {
                *reached.get_mut("wrong_variant").unwrap() += 1;
            }
            Err(other) => panic!("unexpected binary UUID error: {other:?}"),
        }
    })
    .run();
    for (label, count) in reached {
        assert!(count > 0, "Hegel campaign did not reach {label}");
    }
}
