//! Public-API checks of the session hub's typed item view, driven through its owner inbox, and
//! of the session-log writer against real SQLite files and their faults.
#![expect(
    clippy::expect_used,
    reason = "integration fixtures fail immediately when a store or a connection cannot be reached"
)]

mod damaged_groups_property;
mod damaged_rows;
mod damaged_rows_stand;
mod hub_stand;
mod reload_item_identity;
mod v19_stamped_item_bounds;
mod v25_writer_faults;
mod v34_live_drafts;
