//! Where the runtime reports what it observed; the host decides how to record it.

use central_storage::{CorruptReason, StoreFailure};

pub trait Observer<Observation>: Send + Sync {
    fn observe(&self, observation: Observation);
}

impl<Observation, Report: Fn(Observation) + Send + Sync> Observer<Observation> for Report {
    fn observe(&self, observation: Observation) {
        self(observation);
    }
}

/// A bounded sample of log-safe IDs for one list call, across all its storage reads.
/// An invalid ID is diagnostic text only, never an address.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SkippedStoredRows {
    count: usize,
    ids: Vec<String>,
}

impl SkippedStoredRows {
    /// Decode display rows independently. Query failures stay with the caller.
    pub fn display_rows<T>(
        &mut self,
        rows: &central_storage::ReadOutcome,
        key: &str,
        mut decode: impl FnMut(&[central_storage::SqlValue]) -> Result<T, StoreFailure>,
    ) -> Result<Vec<T>, StoreFailure> {
        let mut items = Vec::with_capacity(rows.rows.len());
        for row in &rows.rows {
            let id = crate::stored_values::string(rows, row, key).unwrap_or("-");
            if let Some(item) = self.readable(id, decode(row))? {
                items.push(item);
            }
        }
        Ok(items)
    }
    pub fn count(&self) -> usize {
        self.count
    }

    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    /// Only apply to a single row's decode or projection, never the page query.
    pub fn readable<T>(
        &mut self,
        stored_id: &str,
        result: Result<T, StoreFailure>,
    ) -> Result<Option<T>, StoreFailure> {
        match result {
            Ok(value) => Ok(Some(value)),
            Err(StoreFailure::Corrupt {
                reason: CorruptReason::BadValue { .. } | CorruptReason::UnknownKind { .. },
            }) => {
                self.count += 1;
                if self.ids.len() < 20 {
                    self.ids.push(log_safe_identifier(stored_id).to_owned());
                }
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

/// A single safe identifier for diagnostic output, even for damaged stored text.
pub fn log_safe_identifier(value: &str) -> &str {
    if value.is_empty() {
        "-"
    } else if value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        value
    } else {
        "unprintable"
    }
}

#[cfg(test)]
#[path = "central_observer_test.rs"]
mod tests;
