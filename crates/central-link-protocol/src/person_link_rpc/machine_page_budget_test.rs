use super::*;
use crate::{
    CentralLinkRpc, CorrelationId, DataFrame, LINK_MAX_EGRESS_TEXT_BYTES, LinkFrame,
    TypedCallResult, encode_central_egress,
};
use fleet_rpc::Envelope;

const ORGANIZATION: &str = "019ac19f-aa00-7000-8000-0000000000aa";
const CORRELATION: &str = "019ac19f-aa00-7000-8000-0000000000cc";

fn id(prefix: u16, suffix: u16) -> String {
    format!("019ac19f-aa00-7000-{prefix:04x}-{suffix:012x}")
}

/// Machine `n` with `allowances` named workspaces, each name as long as allowed.
fn machine(n: u16, allowances: u16) -> OrganizationMachine {
    OrganizationMachine {
        machine_id: id(0x8000, n).parse().unwrap(),
        enrollment_id: id(0x8001, n).try_into().unwrap(),
        enrollment_generation: NonZeroU64::new(1).unwrap(),
        label: format!("Machine {n}"),
        state: OrganizationMachineState::Active,
        presence: OrganizationMachinePresence::Unknown {},
        allowed_workspaces: (0..allowances)
            .map(|workspace| OrganizationMachineWorkspaceAllowance {
                workspace_id: id(0x8002, workspace).parse().unwrap(),
                workspace_name: Some(ResourceName::try_from("w".repeat(256)).unwrap()),
                state: MachineAllowanceState::Active,
                updated_at_millis: UnixMillis::try_from(1_700_000_000_000).unwrap(),
            })
            .collect(),
        created_at_millis: UnixMillis::try_from(1_700_000_000_000).unwrap(),
        updated_at_millis: UnixMillis::try_from(1_700_000_000_000).unwrap(),
    }
}

/// Pages through `all` as the store does: up to `limit` machines after the
/// cursor, with the lookahead saying whether more follow. Returns each page.
fn page_through(
    all: &[OrganizationMachine],
    limit: usize,
    budget: usize,
) -> Vec<OrganizationMachinePage> {
    let mut pages = Vec::new();
    let mut start = 0;
    loop {
        let fetched: Vec<_> = all.iter().skip(start).take(limit).cloned().collect();
        let more = all.len() > start + limit;
        let page = OrganizationMachinePage::fill_within(fetched, more, budget).unwrap();
        assert!(
            !page.machines.is_empty() || all.len() == start,
            "a page must move forward"
        );
        start += page.machines.len();
        let next = page.next.clone();
        pages.push(page);
        match next {
            Some(cursor) => assert_eq!(
                Some(&cursor),
                all.get(start - 1).map(|machine| &machine.machine_id),
                "the cursor names the last machine sent"
            ),
            None => return pages,
        }
    }
}

fn reply_frame(page: OrganizationMachinePage) -> LinkFrame {
    LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id: CORRELATION.parse::<CorrelationId>().unwrap(),
        result: Box::new(TypedCallResult::Answered {
            reply: ListOrganizationMachinesRpc::reply(Envelope {
                target: ORGANIZATION.to_owned().try_into().unwrap(),
                body: page,
            }),
        }),
    })
}

#[test]
fn a_full_page_of_machines_with_many_allowances_splits_under_the_link_frame() {
    // Arrange: 100 machines with 100 long-named allowances each encode to
    // several MiB, so the count limit alone would overflow one frame.
    let all: Vec<_> = (0..100).map(|n| machine(n, 100)).collect();
    let unbounded = OrganizationMachinePage {
        machines: all.clone(),
        next: None,
    };
    assert!(serde_json::to_vec(&unbounded).unwrap().len() > LINK_MAX_EGRESS_TEXT_BYTES);

    // Act
    let pages = page_through(
        &all,
        usize::from(PERSON_MACHINE_PAGE_LIMIT),
        MACHINE_PAGE_BODY_BUDGET_BYTES,
    );

    // Assert: every machine arrives exactly once, in order, and every reply
    // frame is sent as it is rather than replaced by a fault.
    assert!(pages.len() > 1);
    let visited: Vec<_> = pages
        .iter()
        .flat_map(|page| {
            page.machines
                .iter()
                .map(|machine| machine.machine_id.clone())
        })
        .collect();
    let expected: Vec<_> = all
        .iter()
        .map(|machine| machine.machine_id.clone())
        .collect();
    assert_eq!(visited, expected);
    for page in pages {
        let (text, oversized) =
            encode_central_egress(&reply_frame(page), crate::EgressReader::Person)
                .unwrap()
                .into_parts();
        assert_eq!(oversized, None);
        assert!(text.len() <= LINK_MAX_EGRESS_TEXT_BYTES);
    }
}

#[test]
fn every_budget_that_holds_the_largest_machine_pages_through_each_machine_once() {
    // Arrange: machines of uneven size, fetched in limits of 1 to 4.
    let all: Vec<_> = (0..9).map(|n| machine(n, n % 4)).collect();
    let largest = all
        .iter()
        .map(|machine| serde_json::to_vec(machine).unwrap().len())
        .max()
        .unwrap();
    let smallest_budget = 13 + 9 + 1 + 38 + largest;

    for budget in smallest_budget..smallest_budget + 3_000 {
        for limit in 1..=4 {
            // Act
            let pages = page_through(&all, limit, budget);

            // Assert
            let visited: usize = pages.iter().map(|page| page.machines.len()).sum();
            assert_eq!(visited, all.len(), "budget {budget}, limit {limit}");
            for page in &pages {
                assert!(page.machines.len() <= limit);
                assert!(serde_json::to_vec(page).unwrap().len() <= budget);
            }
        }
    }
}

#[test]
fn a_page_that_fits_whole_sets_next_only_when_the_store_has_more() {
    // Arrange
    let all: Vec<_> = (0..3).map(|n| machine(n, 1)).collect();

    // Act
    let last =
        OrganizationMachinePage::fill_within(all.clone(), false, MACHINE_PAGE_BODY_BUDGET_BYTES)
            .unwrap();
    let more =
        OrganizationMachinePage::fill_within(all.clone(), true, MACHINE_PAGE_BODY_BUDGET_BYTES)
            .unwrap();
    let empty =
        OrganizationMachinePage::fill_within(Vec::new(), false, MACHINE_PAGE_BODY_BUDGET_BYTES)
            .unwrap();

    // Assert
    assert_eq!(last.machines, all);
    assert_eq!(last.next, None);
    assert_eq!(more.machines, all);
    assert_eq!(more.next, Some(all[2].machine_id.clone()));
    assert_eq!(
        empty,
        OrganizationMachinePage {
            machines: Vec::new(),
            next: None
        }
    );
}

#[test]
fn a_machine_at_the_allowance_limit_with_the_longest_escaped_names_fits_one_frame() {
    // Arrange: every allowance the bound permits, each name 256 control
    // characters that JSON escapes to six bytes apiece, and the longest label
    // that escapes to two bytes per byte.
    let worst_name = ResourceName::try_from("\u{1}".repeat(256)).unwrap();
    assert_eq!(
        serde_json::to_string(&worst_name).unwrap().len(),
        2 + 6 * 256
    );
    let mut largest = machine(0, 0);
    largest.label = "\"".repeat(256);
    largest.allowed_workspaces = (0..u16::try_from(MAX_ACTIVE_ALLOWANCES_PER_MACHINE).unwrap())
        .map(|workspace| OrganizationMachineWorkspaceAllowance {
            workspace_id: id(0x8002, workspace).parse().unwrap(),
            workspace_name: Some(worst_name.clone()),
            state: MachineAllowanceState::Active,
            updated_at_millis: UnixMillis::try_from(9_007_199_254_740_991).unwrap(),
        })
        .collect();

    // Act: the store found more machines after it, so `next` is set too.
    let page = OrganizationMachinePage::fill_within(
        vec![largest.clone()],
        true,
        MACHINE_PAGE_BODY_BUDGET_BYTES,
    )
    .unwrap();

    // Assert
    assert_eq!(page.machines, vec![largest]);
    let (text, oversized) = encode_central_egress(&reply_frame(page), crate::EgressReader::Person)
        .unwrap()
        .into_parts();
    assert_eq!(oversized, None);
    assert!(text.len() <= LINK_MAX_EGRESS_TEXT_BYTES, "{}", text.len());
}

#[test]
fn a_machine_too_large_for_any_page_is_refused_rather_than_skipped() {
    // Arrange
    let large = machine(1, 10);
    let bytes = serde_json::to_vec(&large).unwrap().len();

    // Act
    let refused =
        OrganizationMachinePage::fill_within(vec![large.clone(), machine(2, 0)], false, bytes);

    // Assert
    assert_eq!(
        refused,
        Err(MachinePageBudgetError::MachineTooLarge {
            machine_id: large.machine_id,
            bytes,
        })
    );
}
