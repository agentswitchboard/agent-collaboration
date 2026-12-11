//! Decode one stored MCP row by column name and encode its binds. Every closed
//! code, id and time is parsed here; anything else fails as corrupt naming its
//! column, never coerced (AGENTS.md SQLite validation).
use central_storage::{ReadOutcome, SafeInteger, SqlValue, StoreFailure};
use fleet_runtime_ports::stored_values::{column, format_utc_millis};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use serde::de::DeserializeOwned;
use workspace_model::Timestamp;
use workspace_model::workspace_membership::UnknownStoredCode;

/// One stored row of `table`.
pub(super) struct StoredRow<'row> {
    rows: &'row ReadOutcome,
    row: &'row [SqlValue],
    table: &'static str,
}

impl<'row> StoredRow<'row> {
    pub(super) fn new(rows: &'row ReadOutcome, row: &'row [SqlValue], table: &'static str) -> Self {
        Self { rows, row, table }
    }

    fn field(&self, name: &str) -> String {
        format!("{}.{name}", self.table)
    }

    fn fail(&self, name: &str) -> StoreFailure {
        corrupt(&self.field(name))
    }

    pub(super) fn optional_text(&self, name: &str) -> Result<Option<&'row str>, StoreFailure> {
        match column(self.rows, self.row, name)? {
            SqlValue::Null => Ok(None),
            SqlValue::Text(value) => Ok(Some(value)),
            SqlValue::Integer(_) | SqlValue::Blob(_) => Err(self.fail(name)),
        }
    }

    pub(super) fn text(&self, name: &str) -> Result<&'row str, StoreFailure> {
        self.optional_text(name)?.ok_or_else(|| self.fail(name))
    }

    pub(super) fn optional_integer(&self, name: &str) -> Result<Option<i64>, StoreFailure> {
        match column(self.rows, self.row, name)? {
            SqlValue::Null => Ok(None),
            SqlValue::Integer(value) => Ok(Some(value.get())),
            SqlValue::Text(_) | SqlValue::Blob(_) => Err(self.fail(name)),
        }
    }

    pub(super) fn integer(&self, name: &str) -> Result<i64, StoreFailure> {
        self.optional_integer(name)?.ok_or_else(|| self.fail(name))
    }

    /// A revision or generation counter: never negative.
    pub(super) fn counter(&self, name: &str) -> Result<i64, StoreFailure> {
        let value = self.integer(name)?;
        if value < 0 {
            return Err(self.fail(name));
        }
        Ok(value)
    }

    pub(super) fn parsed<T: std::str::FromStr>(&self, name: &str) -> Result<T, StoreFailure> {
        self.text(name)?.parse().map_err(|_| self.fail(name))
    }

    pub(super) fn optional_parsed<T: std::str::FromStr>(
        &self,
        name: &str,
    ) -> Result<Option<T>, StoreFailure> {
        self.optional_text(name)?
            .map(|value| value.parse().map_err(|_| self.fail(name)))
            .transpose()
    }

    pub(super) fn validated<T: TryFrom<String>>(&self, name: &str) -> Result<T, StoreFailure> {
        T::try_from(self.text(name)?.to_owned()).map_err(|_| self.fail(name))
    }

    pub(super) fn code<T>(
        &self,
        name: &str,
        decode: fn(&str) -> Result<T, UnknownStoredCode>,
    ) -> Result<T, StoreFailure> {
        decode(self.text(name)?).map_err(|_| self.fail(name))
    }

    pub(super) fn optional_code<T>(
        &self,
        name: &str,
        decode: fn(&str) -> Result<T, UnknownStoredCode>,
    ) -> Result<Option<T>, StoreFailure> {
        self.optional_text(name)?
            .map(|value| decode(value).map_err(|_| self.fail(name)))
            .transpose()
    }

    pub(super) fn json<T: DeserializeOwned>(&self, name: &str) -> Result<T, StoreFailure> {
        serde_json::from_str(self.text(name)?).map_err(|_| self.fail(name))
    }

    pub(super) fn time(&self, name: &str) -> Result<Timestamp, StoreFailure> {
        self.parsed(name)
    }

    pub(super) fn optional_time(&self, name: &str) -> Result<Option<Timestamp>, StoreFailure> {
        self.optional_parsed(name)
    }
}

/// Decode every row of `rows` as `table` with `decode`.
pub(super) fn decode_all<T>(
    rows: &ReadOutcome,
    table: &'static str,
    decode: impl Fn(&StoredRow<'_>) -> Result<T, StoreFailure>,
) -> Result<Vec<T>, StoreFailure> {
    rows.rows
        .iter()
        .map(|row| decode(&StoredRow::new(rows, row, table)))
        .collect()
}

/// At most one row: a primary-key read.
pub(super) fn decode_one<T>(
    rows: &ReadOutcome,
    table: &'static str,
    decode: impl Fn(&StoredRow<'_>) -> Result<T, StoreFailure>,
) -> Result<Option<T>, StoreFailure> {
    match rows.rows.as_slice() {
        [] => Ok(None),
        [row] => decode(&StoredRow::new(rows, row, table)).map(Some),
        _ => Err(corrupt(&format!("{table}.primary_key"))),
    }
}

pub(super) fn text_value(value: impl ToString) -> SqlValue {
    SqlValue::Text(value.to_string())
}

pub(super) fn optional_text_value<T: ToString>(value: Option<T>) -> SqlValue {
    value.map_or(SqlValue::Null, |value| SqlValue::Text(value.to_string()))
}

pub(super) fn integer_value(value: i64, field: &'static str) -> Result<SqlValue, StoreFailure> {
    SafeInteger::new(value)
        .map(SqlValue::Integer)
        .map_err(|_| corrupt(field))
}

pub(super) fn optional_integer_value(
    value: Option<i64>,
    field: &'static str,
) -> Result<SqlValue, StoreFailure> {
    value.map_or(Ok(SqlValue::Null), |value| integer_value(value, field))
}

pub(super) fn time_value(value: Timestamp) -> SqlValue {
    SqlValue::Text(format_utc_millis(value))
}

pub(super) fn json_value(
    value: &impl serde::Serialize,
    field: &'static str,
) -> Result<SqlValue, StoreFailure> {
    serde_json::to_string(value)
        .map(SqlValue::Text)
        .map_err(|_| corrupt(field))
}
