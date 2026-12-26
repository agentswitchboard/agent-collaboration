use super::*;
use crate::NativeGenerationGate;
use hegel::generators as gs;
use std::collections::BTreeSet;

/// Three servers start and stop in any order. Each gate accepts every number it gets, and
/// no number is ever seen on two servers.
#[test]
fn servers_that_start_in_any_order_never_share_a_generation() {
    hegel::Hegel::new(|case| {
        let sequence = CodexGenerationSequence::new(crate::new_service_uuid().unwrap());
        let gates: [NativeGenerationGate; 3] = Default::default();
        let mut used = BTreeSet::new();
        for _ in 0..case.draw(gs::integers::<u8>().min_value(3).max_value(40)) {
            let gate = &gates[usize::from(case.draw(gs::integers::<u8>().max_value(2)))];
            gate.retire().unwrap();
            // A clone counts with the others: the shared server and the workers hold one each.
            let generation = sequence.clone().next_generation().unwrap();
            assert!(used.insert(u64::from(generation.generation)));
            gate.activate(generation.clone(), "/server.sock".into(), None)
                .unwrap();
            assert_eq!(gate.acquire().unwrap().generation(), &generation);
        }
    })
    .run();
}
