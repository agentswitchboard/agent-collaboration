//! A reader's exact place in a session: in a saved history that outlives a Router restart,
//! or in one in-memory run that does not.

use workspace_ids::{HistoryId, RouterRunId};

use crate::object_reader::wire_enum;
use crate::position_number::IssuedPosition;

wire_enum! {
    /// The last event a reader applied, as the Router issued it.
    pub enum SessionPosition {
        /// An event in a saved history. A Router restart keeps the history, so the position
        /// stays valid until the history is replaced.
        SavedHistory { history_id: HistoryId, event: IssuedPosition },
        /// An event of one in-memory Router run. It is never honoured after that run ends.
        InMemoryRun { router_run_id: RouterRunId, event: IssuedPosition },
    }
}
