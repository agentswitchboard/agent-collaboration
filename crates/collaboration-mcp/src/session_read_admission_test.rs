//! The four carriers, checked against a real synced feed, real ML-DSA-65 tickets and real
//! local owner proofs (`mac-cutover/DEL-15`; `pq-cryptography/R3`, `R10`).

use std::time::Duration;

use axum::http::{HeaderMap, HeaderValue, header::AUTHORIZATION};
use switchboard_session_ports::ReadReach;
use switchboard_ticket_authority::LocalOwnerProofAuthority;

use super::*;
use crate::read_ticket_fixture::{MACHINE, NOW_MS, OTHER_PERSON, OWNER, ReadTicketFixture};

struct Rig {
    feed: ReadTicketFixture,
    proofs: LocalOwnerProofAuthority,
}

impl Rig {
    fn synced(workspaces: u16) -> Self {
        Self::over(ReadTicketFixture::synced(workspaces))
    }

    fn over(feed: ReadTicketFixture) -> Self {
        let proofs = LocalOwnerProofAuthority::new(501).unwrap();
        Self { feed, proofs }
    }

    fn admission(&self) -> SessionReadAdmission {
        SessionReadAdmission::new(
            Arc::clone(&self.feed.gate),
            ReadTicketFixture::binding(),
            self.proofs.verifier(),
            MACHINE.parse().expect("machine"),
            self.feed.clock.clone(),
        )
    }

    fn owner_proof(&self) -> String {
        self.proofs
            .issuer()
            .issue(
                &MACHINE.parse().expect("machine"),
                &OWNER.parse().unwrap(),
                NOW_MS,
            )
            .unwrap()
    }

    async fn check(&self, headers: &[(&str, String)]) -> Result<VerifiedHttpCaller, Unauthorized> {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            map.append(
                axum::http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        verify_request_credentials(&map, None, Some(&self.admission())).await
    }

    async fn reader(&self, headers: &[(&str, String)]) -> ReadCaller {
        match self.check(headers).await {
            Ok(VerifiedHttpCaller::Reader(reader)) => reader,
            other => panic!("expected a read caller, got {other:?}"),
        }
    }
}

fn ticket_header(token: &str) -> (&'static str, String) {
    (AUTHORIZATION.as_str(), format!("SwitchboardTicket {token}"))
}

#[tokio::test]
async fn no_credential_is_an_unproven_agent_caller() {
    let rig = Rig::synced(1);
    assert!(matches!(
        rig.check(&[]).await,
        Ok(VerifiedHttpCaller::Agent(McpAuthenticatedCaller::Unproven))
    ));
}

/// One slot per credential: duplicates, a proof without a ticket or beside a bearer or a local
/// owner proof, an unknown scheme, and a read scheme on a listener without read admission are
/// refused at the HTTP layer.
#[tokio::test]
async fn malformed_carriers_are_unauthorized() {
    let rig = Rig::synced(1);
    let ticket = ReadTicketFixture::ticket(OWNER, 1);
    let proof = rig.owner_proof();
    let proof_header = (LOCAL_OWNER_PROOF_HEADER, proof.clone());
    for headers in [
        vec![ticket_header(&ticket), ticket_header(&ticket)],
        vec![
            ticket_header(&ticket),
            proof_header.clone(),
            proof_header.clone(),
        ],
        vec![proof_header.clone()],
        vec![
            (AUTHORIZATION.as_str(), "Bearer some-token".to_owned()),
            proof_header.clone(),
        ],
        vec![
            (AUTHORIZATION.as_str(), format!("LocalOwner {proof}")),
            proof_header.clone(),
        ],
        vec![(AUTHORIZATION.as_str(), format!("Basic {proof}"))],
    ] {
        assert_eq!(
            rig.check(&headers).await.err(),
            Some(Unauthorized),
            "{headers:?}"
        );
    }
    let mut map = HeaderMap::new();
    map.insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("SwitchboardTicket {ticket}")).unwrap(),
    );
    assert_eq!(
        verify_request_credentials(&map, None, None).await.err(),
        Some(Unauthorized),
        "a listener without read admission takes no read credential"
    );
}

/// `pq-cryptography/R3`: the canonical 160-workspace ticket is admitted with every grant.
#[tokio::test]
async fn a_signed_160_workspace_ticket_is_a_person_read_ticket() {
    let rig = Rig::synced(160);
    let token = ReadTicketFixture::ticket(OWNER, 160);
    assert!(token.len() <= workspace_capability_ticket::MAX_SWITCHBOARD_TICKET_BYTES);
    let ReadCaller::PersonReadTicket(principal) = rig.reader(&[ticket_header(&token)]).await else {
        panic!("expected a person read ticket");
    };
    assert_eq!(principal.person_id().as_str(), OWNER);
    assert_eq!(principal.workspace_ticket().unwrap().grants().len(), 160);
    assert!(!principal.is_local_owner());
}

/// The cap stands before decoding: on a feed that cannot check anything, a token at the cap
/// reaches admission (and is unavailable), while one byte over is refused without reaching it.
#[tokio::test]
async fn a_token_one_byte_over_the_cap_is_refused_before_admission() {
    let rig = Rig::over(ReadTicketFixture::unsynced());
    let at_cap = "A".repeat(workspace_capability_ticket::MAX_SWITCHBOARD_TICKET_BYTES);
    let over_cap = "A".repeat(workspace_capability_ticket::MAX_SWITCHBOARD_TICKET_BYTES + 1);
    assert!(matches!(
        rig.reader(&[ticket_header(&at_cap)]).await,
        ReadCaller::AuthorityUnavailable
    ));
    assert!(matches!(
        rig.reader(&[ticket_header(&over_cap)]).await,
        ReadCaller::Refused
    ));
}

#[tokio::test]
async fn a_valid_ticket_the_feed_cannot_check_is_unavailable_not_refused() {
    let rig = Rig::over(ReadTicketFixture::unsynced());
    let token = ReadTicketFixture::ticket(OWNER, 1);
    assert!(matches!(
        rig.reader(&[ticket_header(&token)]).await,
        ReadCaller::AuthorityUnavailable
    ));
}

#[tokio::test]
async fn the_owners_proof_alone_is_the_local_owner() {
    let rig = Rig::synced(1);
    let header = (
        AUTHORIZATION.as_str(),
        format!("LocalOwner {}", rig.owner_proof()),
    );
    let ReadCaller::LocalOwnerOnly(principal) = rig.reader(&[header]).await else {
        panic!("expected the local owner");
    };
    assert_eq!(principal.person_id().as_str(), OWNER);
    assert_eq!(principal.reach(), &ReadReach::LocalOwner);
}

#[tokio::test]
async fn the_owners_proof_with_their_own_ticket_reads_both_reaches() {
    let rig = Rig::synced(2);
    let token = ReadTicketFixture::ticket(OWNER, 2);
    let headers = [
        ticket_header(&token),
        (LOCAL_OWNER_PROOF_HEADER, rig.owner_proof()),
    ];
    let ReadCaller::LocalOwnerWithWorkspaceTicket(principal) = rig.reader(&headers).await else {
        panic!("expected the owner with their ticket");
    };
    assert!(principal.is_local_owner());
    assert_eq!(principal.workspace_ticket().unwrap().grants().len(), 2);
}

/// Refused alike: another person's ticket on the owner's proof, a proof from another Router
/// run's key, an expired proof, a tampered ticket.
#[tokio::test]
async fn every_failed_read_credential_is_the_one_refusal() {
    let rig = Rig::synced(1);
    let outsider = LocalOwnerProofAuthority::new(501).unwrap();
    let outside_proof = outsider
        .issuer()
        .issue(
            &MACHINE.parse().expect("machine"),
            &OWNER.parse().unwrap(),
            NOW_MS,
        )
        .unwrap();
    let owner_ticket = ReadTicketFixture::ticket(OWNER, 1);
    let mut tampered = owner_ticket.clone().into_bytes();
    let last = tampered.len() - 1;
    tampered[last] = if tampered[last] == b'A' { b'B' } else { b'A' };
    let tampered = String::from_utf8(tampered).unwrap();
    let cases = [
        vec![
            ticket_header(&ReadTicketFixture::ticket(OTHER_PERSON, 1)),
            (LOCAL_OWNER_PROOF_HEADER, rig.owner_proof()),
        ],
        vec![(
            AUTHORIZATION.as_str(),
            format!("LocalOwner {outside_proof}"),
        )],
        vec![
            ticket_header(&owner_ticket),
            (LOCAL_OWNER_PROOF_HEADER, outside_proof.clone()),
        ],
        vec![ticket_header(&tampered)],
    ];
    for headers in cases {
        assert!(
            matches!(rig.reader(&headers).await, ReadCaller::Refused),
            "{headers:?}"
        );
    }
    let proof = rig.owner_proof();
    rig.feed.clock.advance(Duration::from_secs(60)).unwrap();
    let expired = (AUTHORIZATION.as_str(), format!("LocalOwner {proof}"));
    assert!(matches!(rig.reader(&[expired]).await, ReadCaller::Refused));
}

/// A ticket alone reads and queries loads but never loads; the local owner loads; a refused
/// credential uses no tool.
#[test]
fn each_reader_reaches_exactly_its_tools() {
    let principal =
        switchboard_session_ports::test_support::local_owner_reader(OWNER.parse().unwrap())
            .unwrap();
    let ticket = ReadCaller::PersonReadTicket(principal.clone());
    let owner = ReadCaller::LocalOwnerOnly(principal.clone());
    let both = ReadCaller::LocalOwnerWithWorkspaceTicket(principal);
    for tool in SessionReadTool::ALL {
        assert_eq!(
            ticket.principal_for(tool).is_some(),
            tool != SessionReadTool::Load,
            "{tool:?}"
        );
        assert!(owner.principal_for(tool).is_some(), "{tool:?}");
        assert!(both.principal_for(tool).is_some(), "{tool:?}");
        assert!(ReadCaller::Refused.principal_for(tool).is_none());
        assert!(
            ReadCaller::AuthorityUnavailable
                .principal_for(tool)
                .is_none()
        );
        assert_eq!(SessionReadTool::named(tool.name()), Some(tool));
    }
}
