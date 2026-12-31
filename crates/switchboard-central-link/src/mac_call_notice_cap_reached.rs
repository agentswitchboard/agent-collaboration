//! The admission campaign's tally: how many generated arrivals reached each outcome of the
//! admission order, so the campaign can show it reached every one, not only kept the model.

use central_link_protocol::LinkCallRefusal;

use super::super::MacCallArrival;
use super::{Arrival, SEEN_BOUND};

/// How many generated arrivals reached each admission outcome, across a whole campaign.
#[derive(Debug, Default)]
pub(super) struct Reached {
    pub(super) duplicate: usize,
    pub(super) history_recycled: usize,
    pub(super) unannounced_refused: usize,
    pub(super) wrong_target_refused: usize,
    pub(super) notice_cap_refused: usize,
    pub(super) shared_cap_closed: usize,
    /// Handed over, per announced kind: notice, ending, schedule start.
    pub(super) handed_over: [usize; 3],
}

impl Reached {
    /// Counts one arrival's outcome; `seen` is how many correlations the lane has seen.
    pub(super) fn record(&mut self, arrival: Arrival, outcome: MacCallArrival, seen: usize) {
        match outcome {
            MacCallArrival::Duplicate => self.duplicate += 1,
            MacCallArrival::Refuse(LinkCallRefusal::UnknownCall) if seen == SEEN_BOUND => {
                self.history_recycled += 1;
            }
            MacCallArrival::CloseConnection => self.shared_cap_closed += 1,
            MacCallArrival::Refuse(LinkCallRefusal::UnknownCall) => self.unannounced_refused += 1,
            MacCallArrival::Refuse(LinkCallRefusal::WrongTarget) => self.wrong_target_refused += 1,
            MacCallArrival::Refuse(LinkCallRefusal::CentralFault) => self.notice_cap_refused += 1,
            MacCallArrival::HandedOver => match arrival {
                Arrival::Notice => self.handed_over[0] += 1,
                Arrival::Ending => self.handed_over[1] += 1,
                Arrival::Schedule => self.handed_over[2] += 1,
                Arrival::WrongMachineNotice
                | Arrival::WrongRunEnding
                | Arrival::UnannouncedCreate => {}
            },
            MacCallArrival::Refuse(_) => {}
        }
    }
}
