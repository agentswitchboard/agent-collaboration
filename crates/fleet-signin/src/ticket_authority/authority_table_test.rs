use super::{AuthorityTableError, TicketAuthorityTable};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_engine_test_support::reach::ReachTracker;
use central_link_protocol::ticket_authority_feed::{
    AuthorityDelta, AuthorityFloor, PublishedKeyState, PublishedTicketKey,
};
use hegel::generators as gs;
use workspace_ids::{PersonId, TicketSigningKeyId, WorkspaceId};

const PEOPLE: [&str; 2] = [
    "019f0000-0000-7000-8000-00000000f001",
    "019f0000-0000-7000-8000-00000000f002",
];
const WORKSPACES: [&str; 2] = [
    "019f0000-0000-7000-8000-00000000f101",
    "019f0000-0000-7000-8000-00000000f102",
];
const KIDS: [&str; 2] = [
    "019f0000-0000-7000-8000-00000000f201",
    "019f0000-0000-7000-8000-00000000f202",
];

fn person(index: usize) -> PersonId {
    PEOPLE[index].parse().unwrap()
}

fn workspace(index: usize) -> WorkspaceId {
    WORKSPACES[index].parse().unwrap()
}

fn kid(index: usize) -> TicketSigningKeyId {
    KIDS[index].parse().unwrap()
}

fn public_key(fill: u8) -> String {
    URL_SAFE_NO_PAD.encode([fill; 1_952])
}

fn membership(epoch: u64, reads: bool) -> AuthorityFloor {
    AuthorityFloor::Membership {
        person_id: person(0),
        workspace_id: workspace(0),
        workspace_auth_epoch: epoch,
        reads_sessions: reads,
    }
}

#[test]
fn a_floor_moves_forward_only_and_an_equal_replay_changes_nothing() {
    let mut table = TicketAuthorityTable::default();
    assert!(table.apply_floor(&membership(2, true)).is_some());
    assert_eq!(table.apply_floor(&membership(1, true)), None, "older epoch");
    assert_eq!(table.apply_floor(&membership(2, false)), None, "same epoch");
    assert!(table.apply_floor(&membership(3, false)).is_some());
    let current = table.membership(&person(0), &workspace(0)).unwrap();
    assert_eq!(current.workspace_auth_epoch, 3);
    assert!(!current.reads_sessions);
}

/// A staged-key replay after the key was retired never makes it usable again.
#[test]
fn an_ended_key_stays_ended() {
    let mut table = TicketAuthorityTable::default();
    let staged = AuthorityDelta::TicketKeyStaged {
        kid: kid(0),
        public_key: public_key(1),
    };
    table.apply_delta(&staged).unwrap();
    table
        .apply_delta(&AuthorityDelta::TicketKeyActivated { kid: kid(0) })
        .unwrap();
    assert_eq!(table.key_set().unwrap().len(), 1);
    table
        .apply_delta(&AuthorityDelta::TicketKeyRetired { kid: kid(0) })
        .unwrap();
    table.apply_delta(&staged).unwrap();
    assert!(table.key_set().unwrap().is_empty());
}

#[test]
fn a_key_that_is_not_canonical_1952_byte_base64url_is_refused() {
    let mut table = TicketAuthorityTable::default();
    for text in ["AAAA".to_owned(), format!("{}=", public_key(2))] {
        assert_eq!(
            table.apply_published_key(&PublishedTicketKey {
                kid: kid(1),
                lifecycle: PublishedKeyState::Active,
                public_key: text,
            }),
            Err(AuthorityTableError::MalformedPublicKey { kid: kid(1) })
        );
    }
}

/// One Central-side change, as the log orders them. Values are per-key counters, so the
/// generator can only produce histories Central could commit.
#[derive(Clone, Debug)]
enum Change {
    Floor(AuthorityFloor),
    Key(AuthorityDelta),
}

fn draw_history(case: &hegel::TestCase) -> Vec<Change> {
    let mut epochs = [[0_u64; 2]; 2];
    let mut generations = [0_u64; 2];
    let mut revisions = [0_i64; 2];
    let mut organization = 0_i64;
    let mut key_steps = [0_u8; 2];
    let mut history = Vec::new();
    for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(30)) {
        match case.draw(gs::integers::<u8>().max_value(4)) {
            0 => {
                let (p, w) = (
                    usize::from(case.draw(gs::booleans())),
                    usize::from(case.draw(gs::booleans())),
                );
                epochs[p][w] += 1;
                history.push(Change::Floor(AuthorityFloor::Membership {
                    person_id: person(p),
                    workspace_id: workspace(w),
                    workspace_auth_epoch: epochs[p][w],
                    reads_sessions: case.draw(gs::booleans()),
                }));
            }
            1 => {
                let w = usize::from(case.draw(gs::booleans()));
                generations[w] += 1;
                history.push(Change::Floor(AuthorityFloor::Allowance {
                    workspace_id: workspace(w),
                    allowance_generation: generations[w],
                    active: case.draw(gs::booleans()),
                }));
            }
            2 => {
                let p = usize::from(case.draw(gs::booleans()));
                revisions[p] += 1;
                history.push(Change::Floor(AuthorityFloor::Person {
                    person_id: person(p),
                    revision: revisions[p],
                    admits: case.draw(gs::booleans()),
                }));
            }
            3 => {
                organization += 1;
                history.push(Change::Floor(AuthorityFloor::Organization {
                    revision: organization,
                    admits: case.draw(gs::booleans()),
                }));
            }
            _ => {
                let k = usize::from(case.draw(gs::booleans()));
                let delta = match key_steps[k] {
                    0 => AuthorityDelta::TicketKeyStaged {
                        kid: kid(k),
                        public_key: public_key(u8::try_from(k).unwrap() + 1),
                    },
                    1 => AuthorityDelta::TicketKeyActivated { kid: kid(k) },
                    2 => AuthorityDelta::TicketKeyGraced { kid: kid(k) },
                    3 => AuthorityDelta::TicketKeyRetired { kid: kid(k) },
                    _ => continue,
                };
                key_steps[k] += 1;
                history.push(Change::Key(delta));
            }
        }
    }
    history
}

fn apply(table: &mut TicketAuthorityTable, change: &Change) {
    match change {
        Change::Floor(floor) => {
            table.apply_floor(floor);
        }
        Change::Key(delta) => {
            table.apply_delta(delta).unwrap();
        }
    }
}

/// The published form of a table: what Central's snapshot would carry for it.
fn snapshot_of(
    table: &TicketAuthorityTable,
) -> (
    Vec<AuthorityFloor>,
    Vec<(TicketSigningKeyId, PublishedKeyState)>,
) {
    let keys = table
        .key_set()
        .unwrap()
        .iter()
        .map(|key| {
            let text = super::super::authority_ids::ticket_id_text(key.kid().as_bytes()).unwrap();
            let state = match key.state() {
                workspace_capability_ticket::KeyState::Staged => PublishedKeyState::Staged,
                workspace_capability_ticket::KeyState::Active => PublishedKeyState::Active,
                workspace_capability_ticket::KeyState::Grace
                | workspace_capability_ticket::KeyState::Retired
                | workspace_capability_ticket::KeyState::Revoked => PublishedKeyState::Grace,
            };
            (text.parse().unwrap(), state)
        })
        .collect();
    (table.floors().collect(), keys)
}

/// The value a floor is ordered by.
fn floor_position(floor: &AuthorityFloor) -> (String, i128) {
    match floor {
        AuthorityFloor::Organization { revision, .. } => ("org".to_owned(), i128::from(*revision)),
        AuthorityFloor::Person {
            person_id,
            revision,
            ..
        } => (format!("person/{person_id}"), i128::from(*revision)),
        AuthorityFloor::Membership {
            person_id,
            workspace_id,
            workspace_auth_epoch,
            ..
        } => (
            format!("member/{person_id}/{workspace_id}"),
            i128::from(*workspace_auth_epoch),
        ),
        AuthorityFloor::Allowance {
            workspace_id,
            allowance_generation,
            ..
        } => (
            format!("allowance/{workspace_id}"),
            i128::from(*allowance_generation),
        ),
    }
}

/// No floor ever moves backwards, so a live table is never weaker than one it already served.
fn assert_never_behind(before: &TicketAuthorityTable, after: &TicketAuthorityTable) {
    let after: std::collections::BTreeMap<_, _> =
        after.floors().map(|f| floor_position(&f)).collect();
    for (key, value) in before.floors().map(|f| floor_position(&f)) {
        assert!(
            after.get(&key).is_some_and(|now| *now >= value),
            "{key} moved backwards from {value}"
        );
    }
}

/// Receiver convergence (durable-cut catch-up, plan §3): a snapshot of the first `cut` changes,
/// followed by the changes from any `replay_from <= cut` onward, leaves exactly the table the
/// whole history leaves. Overlap (changes the snapshot already reflects, replayed again) is what
/// a delayed or repeated catch-up row looks like.
///
/// Wrong-build falsifier: a table that stored the last value it received instead of the
/// newest would regress on the first overlapping replay of an older epoch.
#[test]
fn hegel_snapshot_then_overlapping_catch_up_converges_on_the_full_history() {
    let mut reach = ReachTracker::new(&[
        "overlap_replayed",
        "older_value_ignored",
        "staged_replay_ignored",
        "keys_published",
    ]);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let history = draw_history(&case);
        let cut = usize::from(case.draw(gs::integers::<u8>())) % (history.len() + 1);
        let replay_from = usize::from(case.draw(gs::integers::<u8>())) % (cut + 1);

        let mut expected = TicketAuthorityTable::default();
        for change in &history {
            apply(&mut expected, change);
        }
        let mut at_cut = TicketAuthorityTable::default();
        for change in &history[..cut] {
            apply(&mut at_cut, change);
        }

        let (floors, keys) = snapshot_of(&at_cut);
        let mut receiver = TicketAuthorityTable::default();
        for (kid, state) in &keys {
            let index = KIDS.iter().position(|text| *text == kid.as_str()).unwrap();
            receiver
                .apply_published_key(&PublishedTicketKey {
                    kid: kid.clone(),
                    lifecycle: *state,
                    public_key: public_key(u8::try_from(index).unwrap() + 1),
                })
                .unwrap();
        }
        for floor in &floors {
            receiver.apply_floor(floor);
        }
        for (index, change) in history.iter().enumerate().skip(replay_from) {
            let before = receiver.clone();
            apply(&mut receiver, change);
            assert_never_behind(&before, &receiver);
            if index < cut {
                reach.mark("overlap_replayed");
                if matches!(change, Change::Floor(_)) && before == receiver {
                    reach.mark("older_value_ignored");
                }
                if matches!(change, Change::Key(AuthorityDelta::TicketKeyStaged { .. }))
                    && before.key_set().unwrap().len() == receiver.key_set().unwrap().len()
                {
                    reach.mark("staged_replay_ignored");
                }
            }
        }
        if !keys.is_empty() {
            reach.mark("keys_published");
        }

        assert_eq!(
            receiver.floors().collect::<Vec<_>>(),
            expected.floors().collect::<Vec<_>>(),
            "floors diverged"
        );
        let usable = |table: &TicketAuthorityTable| {
            table
                .key_set()
                .unwrap()
                .iter()
                .map(|key| (key.kid(), key.state()))
                .collect::<Vec<_>>()
        };
        assert_eq!(usable(&receiver), usable(&expected), "usable keys diverged");
    })
    .settings(hegel::Settings::new().test_cases(400))
    .run();
    reach.assert_all_reached();
}
