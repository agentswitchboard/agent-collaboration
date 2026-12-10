//! Which connection a reader reads through: its own, kept while it is in use, closed when its
//! client closes it, after the idle limit, or as the one unused longest in a full pool.

use std::sync::Arc;
use std::time::Duration;

use switchboard_session_read_service::test_support::OneSessionReader;

use super::{McpSessionId, ReadConnectionPool, ReaderKey, ReaderPoolLimits};
use crate::read_ticket_fixture::{MACHINE, OTHER_PERSON, OWNER, ReadTicketFixture, workspace};

const IDLE_AFTER: Duration = Duration::from_secs(300);

struct PoolRig {
    pool: ReadConnectionPool,
    feed: ReadTicketFixture,
    _session: OneSessionReader,
    _directory: tempfile::TempDir,
}

async fn pool(readers: usize) -> PoolRig {
    let feed = ReadTicketFixture::synced(2);
    let directory = tempfile::tempdir().expect("tempdir");
    let session = OneSessionReader::open(
        directory.path(),
        MACHINE.parse().expect("machine"),
        &workspace(2).parse().expect("workspace"),
        Arc::clone(feed.gate.gate()),
        feed.clock.clone(),
    )
    .await
    .expect("session log");
    let pool = ReadConnectionPool::new(
        session.service(),
        MACHINE.parse().expect("machine"),
        feed.clock.clone(),
        ReaderPoolLimits {
            idle_after: IDLE_AFTER,
            readers,
        },
    );
    PoolRig {
        pool,
        feed,
        _session: session,
        _directory: directory,
    }
}

fn key(person: &str, mcp_session: Option<&str>) -> ReaderKey {
    ReaderKey {
        person_id: person.parse().expect("person"),
        mcp_session: mcp_session.map(|name| McpSessionId::parse(name.as_bytes()).expect("id")),
    }
}

#[tokio::test]
async fn a_reader_keeps_its_connection_and_other_readers_get_their_own() {
    let rig = pool(8).await;
    let reader = key(OWNER, Some("a"));

    let first = rig.pool.reader(reader.clone());

    assert!(Arc::ptr_eq(&first, &rig.pool.reader(reader)));
    for other in [
        key(OWNER, Some("b")),
        key(OWNER, None),
        key(OTHER_PERSON, None),
        key(OTHER_PERSON, Some("a")),
    ] {
        assert!(
            !Arc::ptr_eq(&first, &rig.pool.reader(other.clone())),
            "{other:?}"
        );
    }
}

#[tokio::test]
async fn a_reader_unused_for_the_idle_limit_gets_a_new_connection() {
    let rig = pool(8).await;
    let reader = key(OWNER, Some("a"));
    let first = rig.pool.reader(reader.clone());

    rig.feed
        .clock
        .advance(IDLE_AFTER - Duration::from_millis(1))
        .expect("advance");
    let kept = rig.pool.reader(reader.clone());
    rig.feed.clock.advance(IDLE_AFTER).expect("advance");
    let renewed = rig.pool.reader(reader);

    assert!(Arc::ptr_eq(&first, &kept), "still in use");
    assert!(!Arc::ptr_eq(&kept, &renewed), "idle past the limit");
}

#[tokio::test]
async fn a_full_pool_closes_the_reader_unused_longest() {
    let rig = pool(2).await;
    let (oldest, newer, newest) = (
        key(OWNER, Some("1")),
        key(OWNER, Some("2")),
        key(OWNER, Some("3")),
    );
    let oldest_connection = rig.pool.reader(oldest.clone());
    rig.feed
        .clock
        .advance(Duration::from_secs(1))
        .expect("advance");
    let newer_connection = rig.pool.reader(newer.clone());
    rig.feed
        .clock
        .advance(Duration::from_secs(1))
        .expect("advance");

    rig.pool.reader(newest);

    assert!(Arc::ptr_eq(&newer_connection, &rig.pool.reader(newer)));
    assert!(!Arc::ptr_eq(&oldest_connection, &rig.pool.reader(oldest)));
}

#[tokio::test]
async fn closing_a_reader_drops_its_connection() {
    let rig = pool(8).await;
    let reader = key(OWNER, Some("a"));
    let first = rig.pool.reader(reader.clone());

    assert!(rig.pool.close(&reader));
    assert!(!rig.pool.close(&reader), "already closed");
    assert!(!Arc::ptr_eq(&first, &rig.pool.reader(reader)));
}

#[test]
fn an_mcp_session_id_is_visible_ascii() {
    for valid in [&b"a"[..], b"019abcde-f001", b"~!}"] {
        assert!(McpSessionId::parse(valid).is_some(), "{valid:?}");
    }
    for invalid in [&b""[..], b"a b", b"tab\t", "é".as_bytes(), b"\x7f"] {
        assert!(McpSessionId::parse(invalid).is_none(), "{invalid:?}");
    }
}
