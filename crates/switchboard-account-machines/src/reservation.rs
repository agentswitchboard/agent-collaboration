use std::collections::{BTreeMap, VecDeque};
use switchboard_account_contracts::{AccountProfileId, ProfileLoadSnapshot, ReservationId};

pub const ACTIVE_SESSION_ROLLUP_BUCKET_MS: i64 = 300_000;
#[derive(Debug)]
struct Reservation {
    profile: AccountProfileId,
    active: bool,
}

#[derive(Debug, Default)]
pub struct ReservationBook {
    reservations: BTreeMap<ReservationId, Reservation>,
    // Exact rolling interval. Coalesce concurrent commits at the same clock sample.
    recent: BTreeMap<AccountProfileId, VecDeque<(i64, u32)>>,
}
impl ReservationBook {
    pub fn reserve(
        &mut self,
        id: ReservationId,
        profile: AccountProfileId,
        is_load_bearing: bool,
    ) -> bool {
        if !is_load_bearing {
            return true;
        }
        if self.reservations.contains_key(&id) {
            return false;
        }
        self.reservations.insert(
            id,
            Reservation {
                profile,
                active: false,
            },
        );
        true
    }
    pub fn activate(&mut self, id: ReservationId, now_ms: i64) {
        let Some(entry) = self.reservations.get_mut(&id) else {
            return;
        };
        if entry.active {
            return;
        }
        entry.active = true;
        let recent = self.recent.entry(entry.profile).or_default();
        Self::expire(recent, now_ms);
        if let Some((at, units)) = recent.back_mut()
            && *at == now_ms
        {
            *units = units.saturating_add(1);
        } else {
            recent.push_back((now_ms, 1));
        }
    }
    pub fn release(&mut self, id: ReservationId) {
        self.reservations.remove(&id);
    }
    fn expire(recent: &mut VecDeque<(i64, u32)>, now_ms: i64) {
        recent.retain(|(at, _)| now_ms.saturating_sub(*at) < ACTIVE_SESSION_ROLLUP_BUCKET_MS);
    }
    pub fn snapshot(&self, profile: AccountProfileId, now_ms: i64) -> ProfileLoadSnapshot {
        let mut load = ProfileLoadSnapshot::default();
        for reservation in self.reservations.values().filter(|r| r.profile == profile) {
            if reservation.active {
                load.active_sessions = load.active_sessions.saturating_add(1);
            } else {
                load.in_flight_reservations = load.in_flight_reservations.saturating_add(1);
            }
        }
        if let Some(recent) = self.recent.get(&profile) {
            load.five_min_load_units = recent
                .iter()
                .filter(|(at, _)| now_ms.saturating_sub(*at) < ACTIVE_SESSION_ROLLUP_BUCKET_MS)
                .map(|(_, units)| *units)
                .fold(0, u32::saturating_add);
        }
        load
    }
}

#[cfg(test)]
#[path = "reservation_test.rs"]
mod tests;
