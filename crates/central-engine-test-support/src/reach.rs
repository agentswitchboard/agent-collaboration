//! Required observations in a test history, recorded after their assertions pass.
use std::collections::BTreeMap;

#[cfg(test)]
#[path = "reach_test.rs"]
mod tests;

/// `Debug` prints every label's count: the campaign's reachability receipt.
#[derive(Debug)]
pub struct ReachTracker {
    counts: BTreeMap<&'static str, usize>,
}

impl ReachTracker {
    #[must_use]
    pub fn new(required: &[&'static str]) -> Self {
        let counts: BTreeMap<_, _> = required.iter().map(|&label| (label, 0)).collect();
        assert_eq!(counts.len(), required.len(), "duplicate reach label");
        Self { counts }
    }

    #[expect(clippy::panic, reason = "an unknown label is a misconfigured test")]
    pub fn mark(&mut self, label: &'static str) {
        let count = self
            .counts
            .get_mut(label)
            .unwrap_or_else(|| panic!("unknown reach label: {label}"));
        *count += 1;
    }

    pub fn assert_all_reached(&self) {
        let unreached: Vec<_> = self
            .counts
            .iter()
            .filter_map(|(&label, &count)| (count == 0).then_some(label))
            .collect();
        assert!(
            unreached.is_empty(),
            "unreached labels ({}/{}): {unreached:?}; reach counts: {:?}",
            unreached.len(),
            self.counts.len(),
            self.counts
        );
    }
}
