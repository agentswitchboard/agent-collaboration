use super::merge_newest_first;
use hegel::generators as gs;
use std::collections::BTreeSet;
use workspace_ids::PostId;

fn post(serial: u64) -> PostId {
    format!("01890f2e-7b4c-7cc0-98c4-{serial:012x}")
        .parse()
        .unwrap()
}

/// The cross-workspace inbox walk, from any split of distinct posts across
/// workspaces and any page limit, is exactly the newest `limit` posts of the
/// union in descending `postId` order, and says more follow exactly when the
/// union holds more than `limit`.
#[hegel::test(test_cases = 300)]
fn merged_inbox_is_the_newest_posts_of_every_workspace(case: hegel::TestCase) {
    let serials: BTreeSet<u64> = case
        .draw(gs::vecs(gs::integers::<u64>().max_value(0xffff_ffff)).max_size(40))
        .into_iter()
        .collect();
    let workspaces = case.draw(gs::integers::<usize>().min_value(1).max_value(4));
    let limit = case.draw(gs::integers::<usize>().min_value(1).max_value(12));
    let mut walks: Vec<Vec<PostId>> = vec![Vec::new(); workspaces];
    for serial in &serials {
        let home = case.draw(gs::integers::<usize>().max_value(workspaces - 1));
        walks[home].push(post(*serial));
    }
    for walk in &mut walks {
        walk.sort_by(|left, right| right.cmp(left));
        // Each workspace answers at most `limit + 1` of its newest posts.
        walk.truncate(limit + 1);
    }
    let reachable: usize = walks.iter().map(Vec::len).sum();
    let (merged, more) = merge_newest_first(walks, |id| id, limit);

    let mut expected: Vec<PostId> = serials.iter().rev().map(|serial| post(*serial)).collect();
    expected.truncate(limit);
    assert_eq!(merged, expected);
    assert_eq!(more, serials.len() > limit);
    assert!(reachable >= merged.len());
}
