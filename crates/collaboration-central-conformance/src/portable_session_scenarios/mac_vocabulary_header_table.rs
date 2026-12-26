//! Shared live-host header table proof for `x-switchboard-mac-vocabulary`
//! across Tokio and Cloudflare hosts.

use central_link_protocol::MAC_VOCABULARY_HEADER;
use workspace_model::central_mail::{CentralMailRefusal, CentralMailResult};

use super::close_session;
use crate::{
    ConformanceResult as Result,
    portable_session_scenarios::{
        MACHINE_B, PortableSessionFixture, register_ordinary, send_direct_mail, utc, uuid_key,
    },
};

/// Verifies the full header-parsing table on the real host:
/// missing, 0, 1, higher, too long, `+1`, with a space, rubbish, twice.
pub async fn run_mac_vocabulary_header_table(fixture: &impl PortableSessionFixture) -> Result<()> {
    let org = fixture.organization_id()?;
    let workspace = fixture.workspace_id()?;
    let new_mac = fixture.machine_a()?;
    let peer_mac = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xf401), true)
        .await?;

    let mut new_socket = fixture.connect_machine(&new_mac.bearer, &[]).await?;
    let target = register_ordinary(
        &mut new_socket,
        &org,
        &workspace,
        &new_mac,
        "vocab-header-target",
        0xf410,
    )
    .await?;
    close_session(&mut new_socket, &org, &target, 0xf412).await?;

    let mut setup_socket = fixture.connect_machine(&peer_mac.bearer, &[]).await?;
    let sender = register_ordinary(
        &mut setup_socket,
        &org,
        &workspace,
        &peer_mac,
        "vocab-header-sender",
        0xf414,
    )
    .await?;
    drop(setup_socket);

    let now = utc(fixture.now_seconds())?;
    let h = MAC_VOCABULARY_HEADER;
    let cases: &[(&str, &[(&str, &str)], bool)] = &[
        ("missing", &[], false),
        ("zero", &[(h, "0")], false),
        ("one", &[(h, "1")], true),
        ("higher", &[(h, "2")], true),
        ("too_long", &[(h, "999999999999999999999999999999")], true),
        ("plus_one", &[(h, "+1")], false),
        ("with_space", &[(h, "1 0")], false),
        ("rubbish", &[(h, "rubbish")], false),
        ("twice", &[(h, "1"), (h, "1")], false),
    ];

    for (index, (label, headers, expects_v1)) in cases.iter().enumerate() {
        let mut socket = fixture
            .connect_machine_with_headers(&peer_mac.bearer, headers)
            .await?;
        let key = 0xf420 + u32::try_from(index)? * 2;
        let reply =
            send_direct_mail(&mut socket, &sender, &target.address, label, now, key).await?;
        let expected = if *expects_v1 {
            CentralMailResult::Refused(CentralMailRefusal::RecipientSessionClosed {
                target: target.address.clone(),
            })
        } else {
            CentralMailResult::Refused(CentralMailRefusal::UnknownSession {
                target: target.address.clone(),
            })
        };
        assert_eq!(
            reply, expected,
            "header table case `{label}` ({headers:?}) returned wrong vocabulary refusal"
        );
    }
    Ok(())
}
