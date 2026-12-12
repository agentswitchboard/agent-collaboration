use super::ProviderOperationStoreError;
use std::num::NonZeroU32;
/// Default terminal provider-operation retention is two calendar months.
pub const PROVIDER_OPERATION_RETENTION_MONTHS: u32 = 2;

/// Uses the default calendar-month window unless the CLI supplies a day override.
pub fn provider_operation_retention_cutoff_ms(
    now_ms: i64,
    retention_days_override: Option<NonZeroU32>,
) -> Result<i64, ProviderOperationStoreError> {
    if now_ms < 0 {
        return Err(ProviderOperationStoreError::InvalidRecord);
    }
    if let Some(days) = retention_days_override {
        let duration_ms = i64::from(days.get())
            .checked_mul(24 * 60 * 60 * 1_000)
            .ok_or(ProviderOperationStoreError::InvalidRecord)?;
        return now_ms
            .checked_sub(duration_ms)
            .ok_or(ProviderOperationStoreError::InvalidRecord);
    }
    let now = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(now_ms)
        .ok_or(ProviderOperationStoreError::InvalidRecord)?;
    let cutoff =
        sqlite_storage_maintenance::months_before(now, PROVIDER_OPERATION_RETENTION_MONTHS)
            .ok_or(ProviderOperationStoreError::InvalidRecord)?;
    Ok(cutoff.timestamp_millis())
}

/// The first moment at or after `now_ms` when [`provider_operation_retention_cutoff_ms`]
/// passes an operation that settled at `terminal_at_ms`: its cutoff must be strictly after
/// the settlement.
pub(super) fn first_retention_ms(
    terminal_at_ms: i64,
    retention_days_override: Option<NonZeroU32>,
    now_ms: i64,
) -> Result<i64, ProviderOperationStoreError> {
    if let Some(days) = retention_days_override {
        return i64::from(days.get())
            .checked_mul(24 * 60 * 60 * 1_000)
            .and_then(|duration_ms| terminal_at_ms.checked_add(duration_ms))
            .and_then(|cutoff_equals_stamp_ms| cutoff_equals_stamp_ms.checked_add(1))
            .map(|first_ms| first_ms.max(now_ms))
            .ok_or(ProviderOperationStoreError::InvalidRecord);
    }
    let moment = |millis: i64| {
        chrono::DateTime::<chrono::Utc>::from_timestamp_millis(millis)
            .ok_or(ProviderOperationStoreError::InvalidRecord)
    };
    sqlite_storage_maintenance::first_deletable_at(
        moment(terminal_at_ms)?,
        PROVIDER_OPERATION_RETENTION_MONTHS,
        moment(now_ms)?,
    )
    .map(|due| due.timestamp_millis())
    .ok_or(ProviderOperationStoreError::InvalidRecord)
}
