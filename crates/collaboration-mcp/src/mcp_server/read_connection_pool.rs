//! One read connection per logical reader on `/mcp/session` (`session-stream/R52`; Reviewer R2
//! F1, settled by the Lead).
//!
//! A page pin belongs to the read connection that took it, and each connection holds a few pins
//! at most, so every logical reader needs its own connection, kept across requests so that a
//! page's continuation finds its pin. A reader is a person together with the `Mcp-Session-Id`
//! its client names; a stateless client that names none reads as the person alone, so two
//! people never share one connection's pins. A reader's connection closes, and its pins go
//! with it, when its client deletes its MCP session, when it has gone unused for the pin
//! lifetime (after which none of its pins could still be used), or when the pool is full and it
//! is the one unused longest.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use router_clock::{ClockInstant, RuntimeClock};
use switchboard_session_ports::VerifiedReadPrincipal;
use switchboard_session_read_service::{ReadConnection, SessionReadService};
use workspace_ids::{MachineId, PersonId};

/// How many readers the pool keeps, and for how long one unused stays.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReaderPoolLimits {
    /// A reader unused this long closes: the pin lifetime.
    pub idle_after: Duration,
    /// The most readers kept at once; past it, the reader unused longest closes.
    pub readers: usize,
}

/// The MCP session a client names for itself: visible ASCII, as the MCP transport defines it.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct McpSessionId(String);

impl McpSessionId {
    /// The client's session id, or `None` when the value is empty or not visible ASCII.
    pub(crate) fn parse(value: &[u8]) -> Option<Self> {
        let visible = !value.is_empty() && value.iter().all(|byte| (0x21..=0x7e).contains(byte));
        visible.then(|| Self(String::from_utf8_lossy(value).into_owned()))
    }
}

/// One logical reader: the person reading, and the MCP session their client named, if any.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ReaderKey {
    person_id: PersonId,
    mcp_session: Option<McpSessionId>,
}

impl ReaderKey {
    pub(crate) fn new(
        principal: &VerifiedReadPrincipal,
        mcp_session: Option<McpSessionId>,
    ) -> Self {
        Self {
            person_id: principal.person_id().clone(),
            mcp_session,
        }
    }
}

struct PooledReader {
    connection: Arc<ReadConnection>,
    last_used: ClockInstant,
}

/// The read connections of every logical reader on one listener.
pub struct ReadConnectionPool {
    service: SessionReadService,
    machine_id: MachineId,
    clock: Arc<dyn RuntimeClock>,
    limits: ReaderPoolLimits,
    readers: Mutex<HashMap<ReaderKey, PooledReader>>,
}

impl ReadConnectionPool {
    #[must_use]
    pub fn new(
        service: SessionReadService,
        machine_id: MachineId,
        clock: Arc<dyn RuntimeClock>,
        limits: ReaderPoolLimits,
    ) -> Self {
        Self {
            service,
            machine_id,
            clock,
            limits,
            readers: Mutex::default(),
        }
    }

    /// The machine this Router reads for: what a machine-wide ending names.
    pub(crate) fn machine_id(&self) -> &MachineId {
        &self.machine_id
    }

    /// The reader's connection, opened on its first read. Readers unused for the idle limit
    /// close first, and a full pool closes the one unused longest.
    pub(crate) fn reader(&self, key: ReaderKey) -> Arc<ReadConnection> {
        let now = self.clock.monotonic_now();
        let mut closed = Vec::new();
        let connection = {
            let mut readers = self.readers.lock().unwrap_or_else(PoisonError::into_inner);
            let idle_after = self.limits.idle_after;
            readers.retain(|_, reader| {
                let fresh = reader.last_used.after(idle_after) > now;
                if !fresh {
                    closed.push(Arc::clone(&reader.connection));
                }
                fresh
            });
            if let Some(reader) = readers.get_mut(&key) {
                reader.last_used = now;
                Arc::clone(&reader.connection)
            } else {
                if readers.len() >= self.limits.readers.max(1)
                    && let Some(oldest) = readers
                        .iter()
                        .min_by_key(|(_, reader)| reader.last_used)
                        .map(|(key, _)| key.clone())
                    && let Some(reader) = readers.remove(&oldest)
                {
                    closed.push(reader.connection);
                }
                let connection = Arc::new(self.service.connect());
                readers.insert(
                    key,
                    PooledReader {
                        connection: Arc::clone(&connection),
                        last_used: now,
                    },
                );
                connection
            }
        };
        // A closed connection releases its pins when its last holder drops it, outside the lock.
        drop(closed);
        connection
    }

    /// Closes the reader's connection; its pins go once no call in flight still holds it.
    /// Answers whether the reader was open.
    pub(crate) fn close(&self, key: &ReaderKey) -> bool {
        let closed = self
            .readers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(key);
        closed.is_some()
    }
}

#[cfg(test)]
#[path = "read_connection_pool_test.rs"]
mod tests;
