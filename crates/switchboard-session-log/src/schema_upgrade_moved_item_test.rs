//! Read the same moved item at both historical positions after upgrade.
use super::SessionReads;
use crate::{ItemAsOf, ItemCut, PlaceWindow, SessionLogStore};

pub(super) async fn read_both_versions(
    store: &mut SessionLogStore,
    session: &SessionReads,
) -> [Vec<ItemAsOf>; 2] {
    let mut pages = [Vec::new(), Vec::new()];
    for (page, event_number) in pages.iter_mut().zip([1, 2]) {
        *page = store
            .items_as_of(
                &session.head.history_id,
                ItemCut {
                    event_number,
                    ..session.cut
                },
                PlaceWindow::Newer {
                    after: 0,
                    limit: 10,
                },
            )
            .await
            .expect("page of moved item");
    }
    pages
}
