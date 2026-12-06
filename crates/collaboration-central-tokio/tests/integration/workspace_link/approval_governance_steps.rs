//! The alphabet of steps the V12 governance oracle generates, one per
//! production entrance, and how Hegel draws them.
use hegel::{TestCase, generators as gs};

/// One generated step through a production entrance.
#[derive(Clone, Copy, Debug)]
pub(super) enum Step {
    MachineRaise,
    BotRaise {
        bound: bool,
    },
    /// Moves the home workspace's collaboration with `PEERS[peer]` one state
    /// on: proposed by home, accepted by the peer, revoked by home.
    Collaborate {
        peer: usize,
    },
    Record(RecordFault),
    Replay,
}

/// How the owner's first record of the decision is disturbed.
#[derive(Clone, Copy, Debug)]
pub(super) enum RecordFault {
    None,
    /// A Workspace trigger aborts the tag insert inside the owning batch.
    TagAbort,
    /// The batch commits and the reply is lost.
    ReplyLoss,
}

pub(super) fn draw_step(tc: &TestCase) -> Step {
    match tc.draw(gs::integers::<u8>().min_value(0).max_value(8)) {
        0 => Step::MachineRaise,
        1 => Step::BotRaise { bound: true },
        2 => Step::BotRaise { bound: false },
        3 => Step::Collaborate { peer: 0 },
        4 => Step::Collaborate { peer: 1 },
        5 => Step::Record(RecordFault::None),
        6 => Step::Record(RecordFault::TagAbort),
        7 => Step::Record(RecordFault::ReplyLoss),
        _ => Step::Replay,
    }
}
