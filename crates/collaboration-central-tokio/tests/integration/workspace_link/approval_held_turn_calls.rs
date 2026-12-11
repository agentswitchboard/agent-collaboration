//! Approval calls on the native host while the test holds the organization
//! turn: delegate and parent calls answer, run registration waits.
use super::{
    Cell, NativeApprovalFixture, RefCell, Result, signed_clock, start_session_link_fixture,
};
use collaboration_central_conformance::parent_approval_scenarios::{
    holder_calls_answer_while_the_turn_is_held, parent_calls_answer_while_the_turn_is_held,
};

async fn approval_fixture() -> Result<NativeApprovalFixture> {
    Ok(NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    })
}

#[tokio::test]
async fn tokio_holder_raise_and_stop_answer_while_register_run_waits_for_the_turn() -> Result<()> {
    let fixture = approval_fixture().await?;
    let runtime = fixture
        .link
        .host
        .central(&fixture.link.organization_id)
        .await?;
    let execution = runtime.runtime();
    let result = holder_calls_answer_while_the_turn_is_held(
        &fixture,
        async { Ok(execution.take_central_turn().await) },
        async |count| {
            execution.until_admission_waiting(count).await;
            Ok(())
        },
    )
    .await;
    fixture.link.close().await?;
    result
}

#[tokio::test]
async fn tokio_parent_list_read_pass_and_decide_answer_while_the_turn_is_held() -> Result<()> {
    let fixture = approval_fixture().await?;
    let runtime = fixture
        .link
        .host
        .central(&fixture.link.organization_id)
        .await?;
    let execution = runtime.runtime();
    let result = parent_calls_answer_while_the_turn_is_held(
        &fixture,
        async { Ok(execution.take_central_turn().await) },
        async |count| {
            execution.until_admission_waiting(count).await;
            Ok(())
        },
    )
    .await;
    fixture.link.close().await?;
    result
}
