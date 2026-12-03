use super::*;

#[test]
fn the_wake_offer_expiry_fits_the_owning_schema() -> Result<(), Box<dyn std::error::Error>> {
    let message: MessageId = "019f0000-0000-7000-8000-000000000021".parse()?;
    let now: Timestamp = "2030-01-01T00:00:00Z".parse()?;
    macro_rules! check {
        ($file:literal, $($arg:expr),+) => { sqlx::query_file!($file, $($arg),+) };
    }
    let _ = wake_offer_expiry!(check, message, now);
    Ok(())
}

#[test]
fn the_expiry_changes_exactly_the_one_offer_and_retires_its_expiry_entry()
-> Result<(), Box<dyn std::error::Error>> {
    // Arrange
    let message: MessageId = "019f0000-0000-7000-8000-000000000022".parse()?;
    let now: Timestamp = "2030-01-01T00:00:00Z".parse()?;

    // Act
    let statements = plan_wake_offer_expiry(&message, now)?;

    // Assert: the guarded cancel comes first and must change exactly one row; the rest is the
    // due-table removal of the message's own expiry entry.
    let [cancel, removal @ ..] = statements.as_slice() else {
        return Err("expected the cancel and the entry removal".into());
    };
    if cancel.expect != RowExpectation::Exactly(1) {
        return Err(format!("the cancel must change one row, got {:?}", cancel.expect).into());
    }
    if !cancel.statement.sql.contains("state='queued'") {
        return Err("the cancel must touch only a queued offer".into());
    }
    if removal.is_empty() {
        return Err("the offer's own expiry entry must be removed".into());
    }
    Ok(())
}
