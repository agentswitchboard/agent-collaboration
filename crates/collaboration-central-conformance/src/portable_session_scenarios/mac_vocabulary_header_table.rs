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

struct HeaderCase {
    label: &'static str,
    headers: &'static [(&'static str, &'static str)],
    expects_v1: bool,
}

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
    const H: &str = MAC_VOCABULARY_HEADER;
    let cases = [
        HeaderCase {
            label: "missing",
            headers: &[],
            expects_v1: false,
        },
        HeaderCase {
            label: "zero",
            headers: &[(H, "0")],
            expects_v1: false,
        },
        HeaderCase {
            label: "one",
            headers: &[(H, "1")],
            expects_v1: true,
        },
        HeaderCase {
            label: "higher",
            headers: &[(H, "2")],
            expects_v1: true,
        },
        HeaderCase {
            label: "too_long",
            headers: &[(H, "999999999999999999999999999999")],
            expects_v1: true,
        },
        HeaderCase {
            label: "plus_one",
            headers: &[(H, "+1")],
            expects_v1: false,
        },
        HeaderCase {
            label: "with_space",
            headers: &[(H, "1 0")],
            expects_v1: false,
        },
        HeaderCase {
            label: "rubbish",
            headers: &[(H, "rubbish")],
            expects_v1: false,
        },
        HeaderCase {
            label: "twice",
            headers: &[(H, "1"), (H, "1")],
            expects_v1: false,
        },
    ];

    for (index, case) in cases.iter().enumerate() {
        let mut socket = fixture
            .connect_machine_with_headers(&peer_mac.bearer, case.headers)
            .await?;
        let key = 0xf420 + u32::try_from(index)? * 2;
        let reply =
            send_direct_mail(&mut socket, &sender, &target.address, case.label, now, key).await?;
        let expected = if case.expects_v1 {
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
            "header table case `{}` ({:?}) returned wrong vocabulary refusal",
            case.label, case.headers
        );
    }
    Ok(())
}
