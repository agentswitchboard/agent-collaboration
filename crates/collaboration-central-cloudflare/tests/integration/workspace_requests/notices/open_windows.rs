use super::Fixture;
use collaboration_central_conformance::notice_recovery::open_windows::{
    self, Cancellation, EmptyWindow,
};

#[tokio::test]
async fn leave_mute_and_resolution_remove_only_emptied_windows_and_their_controls() {
    for action in [
        Cancellation::Leave,
        Cancellation::Mute,
        Cancellation::Resolve,
    ] {
        for keep_others in [false, true] {
            let fixture = Fixture::new().await;
            open_windows::cancellation_scope(&fixture, action, keep_others)
                .await
                .unwrap();
            fixture.host.close().await;
        }
    }
}

#[tokio::test]
async fn leaving_preserves_a_scheduled_empty_window_but_releases_a_stranded_member() {
    for state in [
        EmptyWindow::Scheduled,
        EmptyWindow::Stranded,
        EmptyWindow::StrandedWaiting,
        EmptyWindow::StrandedRetired,
    ] {
        let fixture = Fixture::new().await;
        open_windows::damaged_window(&fixture, state).await.unwrap();
        fixture.host.close().await;
    }
}

#[tokio::test]
async fn a_mute_cancels_the_window_opened_in_the_same_page() {
    let fixture = Fixture::new().await;
    open_windows::cancel_on_opening_page(&fixture)
        .await
        .unwrap();
    fixture.host.close().await;
}
