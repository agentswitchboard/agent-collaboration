use std::collections::BTreeMap;
use switchboard_account_contracts::AccountProfileId;

#[derive(Debug, Default)]
pub struct WeightedDeficitSelector {
    deficits: BTreeMap<AccountProfileId, i64>,
}

impl WeightedDeficitSelector {
    /// Accumulate each eligible profile's share and charge the winner one round.
    pub fn select(
        &mut self,
        weights: &BTreeMap<AccountProfileId, u32>,
    ) -> Option<AccountProfileId> {
        let mut total = 0_i64;
        let mut best = None;
        for (&id, &weight) in weights {
            if weight == 0 {
                continue;
            }
            let score = self.deficits.entry(id).or_default();
            *score = score.saturating_add(i64::from(weight));
            total = total.saturating_add(i64::from(weight));
            if best.is_none_or(|(_, top)| *score > top) {
                best = Some((id, *score));
            }
        }
        let (id, score) = best?;
        self.deficits.insert(id, score.saturating_sub(total));
        Some(id)
    }
}
