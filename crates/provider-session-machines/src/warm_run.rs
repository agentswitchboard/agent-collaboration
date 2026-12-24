use crate::{SessionGeneration, session_owner::OwnerAddress};

/// Identifies one live session owner incarnation for warm prompt submission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WarmRun {
    pub owner_seq: u64,
    pub owner: OwnerAddress,
    pub generation: SessionGeneration,
}

impl WarmRun {
    #[must_use]
    pub const fn order_key(&self) -> (u64, u64) {
        (self.owner_seq, self.generation.number())
    }

    #[must_use]
    pub const fn is_older_than(&self, other: &Self) -> bool {
        let (owner_seq, generation) = self.order_key();
        let (other_owner_seq, other_generation) = other.order_key();
        owner_seq < other_owner_seq
            || (owner_seq == other_owner_seq && generation < other_generation)
    }
}
