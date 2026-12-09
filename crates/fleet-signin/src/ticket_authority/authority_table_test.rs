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
            table.apply_published_keys(&[PublishedTicketKey {
                kid: kid(1),
                lifecycle: PublishedKeyState::Active,
                public_key: text,
            }]),
            Err(AuthorityTableError::MalformedPublicKey { kid: kid(1) })
        );
    }
}

#[test]
fn a_snapshot_key_set_with_a_repeated_kid_is_refused_whole_and_leaves_the_table_unchanged() {
    let mut table = TicketAuthorityTable::default();
    let key = |index: usize, lifecycle| PublishedTicketKey {
        kid: kid(index),
        lifecycle,
        public_key: public_key(u8::try_from(index).unwrap() + 1),
    };
    assert_eq!(
        table.apply_published_keys(&[
            key(0, PublishedKeyState::Active),
            key(1, PublishedKeyState::Staged),
            key(0, PublishedKeyState::Grace),
        ]),
        Err(AuthorityTableError::DuplicateKey { kid: kid(0) })
    );
    assert_eq!(table.key_changes(), 0);
    assert!(table.key_set().unwrap().is_empty());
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

/// A key's lifecycle as Central committed it, independent of the table under test.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ModelKey {
    Staged,
    Active,
    Grace,
    Retired,
}

/// The reference model: the authority a prefix of the history leaves, computed from the history
/// alone. Every generated value is a per-key counter, so the newest value for a key is the last
/// one committed for it; a retired key is no longer usable.
#[derive(Default)]
struct ReferenceAuthority {
    floors: std::collections::BTreeMap<String, AuthorityFloor>,
    keys: std::collections::BTreeMap<String, ModelKey>,
}

impl ReferenceAuthority {
    fn of(history: &[Change]) -> Self {
        let mut model = Self::default();
        for change in history {
            match change {
                Change::Floor(floor) => {
                    model.floors.insert(floor_position(floor).0, floor.clone());
                }
                Change::Key(delta) => {
                    let (kid, state) = match delta {
                        AuthorityDelta::TicketKeyStaged { kid, .. } => (kid, ModelKey::Staged),
                        AuthorityDelta::TicketKeyActivated { kid } => (kid, ModelKey::Active),
                        AuthorityDelta::TicketKeyGraced { kid } => (kid, ModelKey::Grace),
                        AuthorityDelta::TicketKeyRetired { kid }
                        | AuthorityDelta::TicketKeyRevoked { kid } => (kid, ModelKey::Retired),
                        // The generator carries floors as `Change::Floor`, never here.
                        AuthorityDelta::Floor { .. } => continue,
                    };
                    model.keys.insert(kid.as_str().to_owned(), state);
                }
            }
        }
        model
    }

    /// What Central's snapshot carries: every floor, and every key not yet retired.
    fn snapshot(&self) -> (Vec<AuthorityFloor>, Vec<(String, PublishedKeyState)>) {
        let keys = self
            .keys
            .iter()
            .filter_map(|(kid, state)| {
                let published = match state {
                    ModelKey::Staged => PublishedKeyState::Staged,
                    ModelKey::Active => PublishedKeyState::Active,
                    ModelKey::Grace => PublishedKeyState::Grace,
                    ModelKey::Retired => return None,
                };
                Some((kid.clone(), published))
            })
            .collect();
        (self.floors.values().cloned().collect(), keys)
    }

    fn usable_keys(&self) -> Vec<(String, ModelKey)> {
        self.keys
            .iter()
            .filter(|(_, state)| **state != ModelKey::Retired)
            .map(|(kid, state)| (kid.clone(), *state))
            .collect()
    }
}

/// The table's floors keyed as the model keys them.
fn floors_by_position(table: &TicketAuthorityTable) -> Vec<(String, AuthorityFloor)> {
    let mut floors: Vec<_> = table
        .floors()
        .map(|floor| (floor_position(&floor).0, floor))
        .collect();
    floors.sort_by(|left, right| left.0.cmp(&right.0));
    floors
}

/// The table's usable keys in the model's terms.
fn usable_keys(table: &TicketAuthorityTable) -> Vec<(String, ModelKey)> {
    let mut keys: Vec<_> = table
        .key_set()
        .unwrap()
        .iter()
        .map(|key| {
            let text = super::super::authority_ids::ticket_id_text(key.kid().as_bytes()).unwrap();
            let state = match key.state() {
                workspace_capability_ticket::KeyState::Staged => ModelKey::Staged,
                workspace_capability_ticket::KeyState::Active => ModelKey::Active,
                workspace_capability_ticket::KeyState::Grace => ModelKey::Grace,
                workspace_capability_ticket::KeyState::Retired
                | workspace_capability_ticket::KeyState::Revoked => ModelKey::Retired,
            };
            (text, state)
        })
        .collect();
    keys.sort_by(|left, right| left.0.cmp(&right.0));
    keys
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

/// Receiver convergence (durable-cut catch-up, plan §3): the snapshot Central publishes for the
/// first `cut` changes, followed by the changes from any `replay_from <= cut` onward, leaves the
/// receiver holding exactly the authority the whole history leaves, as an independent reference
/// model computes it from the history alone. Overlap (changes the snapshot already reflects,
/// replayed again) is what a delayed or repeated catch-up row looks like.
///
/// Wrong-build falsifiers: a table that kept the last value it received instead of the newest
/// regresses on the first overlapping replay; a table that ignored floors, or revived a retired
/// key on a staged replay, ends unlike the model.
#[test]
fn hegel_snapshot_then_overlapping_catch_up_converges_on_the_full_history() {
    let mut reach = ReachTracker::new(&[
        "overlap_replayed",
        "older_value_ignored",
        "staged_replay_ignored",
        "keys_published",
        "key_retired",
    ]);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let history = draw_history(&case);
        let cut = usize::from(case.draw(gs::integers::<u8>())) % (history.len() + 1);
        let replay_from = usize::from(case.draw(gs::integers::<u8>())) % (cut + 1);

        let expected = ReferenceAuthority::of(&history);
        let (floors, keys) = ReferenceAuthority::of(&history[..cut]).snapshot();
        let mut receiver = TicketAuthorityTable::default();
        let published: Vec<PublishedTicketKey> = keys
            .iter()
            .map(|(kid, state)| {
                let index = KIDS.iter().position(|text| *text == kid.as_str()).unwrap();
                PublishedTicketKey {
                    kid: kid.parse().unwrap(),
                    lifecycle: *state,
                    public_key: public_key(u8::try_from(index).unwrap() + 1),
                }
            })
            .collect();
        receiver.apply_published_keys(&published).unwrap();
        for floor in &floors {
            receiver.apply_floor(floor);
        }
        let (mut overlapped, mut older_ignored, mut staged_ignored) = (false, false, false);
        for (index, change) in history.iter().enumerate().skip(replay_from) {
            let before = receiver.clone();
            apply(&mut receiver, change);
            assert_never_behind(&before, &receiver);
            if index < cut {
                overlapped = true;
                older_ignored |= matches!(change, Change::Floor(_)) && before == receiver;
                staged_ignored |=
                    matches!(change, Change::Key(AuthorityDelta::TicketKeyStaged { .. }))
                        && usable_keys(&before) == usable_keys(&receiver);
            }
        }

        let expected_floors: Vec<_> = expected
            .floors
            .iter()
            .map(|(position, floor)| (position.clone(), floor.clone()))
            .collect();
        assert_eq!(
            floors_by_position(&receiver),
            expected_floors,
            "floors diverged from the model"
        );
        assert_eq!(
            usable_keys(&receiver),
            expected.usable_keys(),
            "usable keys diverged from the model"
        );
        // Credited only after the deciding assertions above.
        if overlapped {
            reach.mark("overlap_replayed");
        }
        if older_ignored {
            reach.mark("older_value_ignored");
        }
        if staged_ignored {
            reach.mark("staged_replay_ignored");
        }
        if !keys.is_empty() {
            reach.mark("keys_published");
        }
        if expected
            .keys
            .values()
            .any(|state| *state == ModelKey::Retired)
        {
            reach.mark("key_retired");
        }
    })
    .settings(hegel::Settings::new().test_cases(400))
    .run();
    reach.assert_all_reached();
}
