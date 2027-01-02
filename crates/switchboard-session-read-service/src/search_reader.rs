//! Search (R55, A18): bounded hits across the sessions the caller may read on this machine.
//!
//! The caller's scope filters the index before anything is counted or cut, so a hidden
//! session adds nothing to a count, to `truncated` or to a snippet. A result set keeps at most
//! the hit cap, is paged a bounded number of hits at a time, lasts a fixed time on the
//! injected clock, and is bound to the exact scope it was made under: a continuation presented
//! under any other scope, a renewed narrower ticket included, is refused and the set dropped.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use router_clock::ClockInstant;
use switchboard_session_calls::{
    SearchBody, SearchHit, SearchHitRef, SearchMatchedField, SearchNext,
};
use switchboard_session_log::{SearchHit as LoggedHit, SearchSpeaker, SessionLogKey};
use workspace_ids::{
    AttachmentGeneration, MachineId, SearchResultId, SessionId, SessionReadAddress,
};

use crate::read_authorization::SearchScopeDigest;
use crate::read_limits::ReadLimits;
use crate::read_service_ports::ReadSessionDirectory;
use crate::text_bounds::bounded;

/// The most bytes of matched words a hit's snippet carries.
const SNIPPET_MAX_BYTES: usize = 512;

struct ResultSet {
    digest: SearchScopeDigest,
    hits: Vec<SearchHit>,
    truncated: bool,
    expires_at: ClockInstant,
}

/// Why a continuation was not answered. Each is refused alike.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ContinuationRefusal {
    Unknown,
    Expired,
    ScopeChanged,
    PastTheEnd,
}

#[derive(Default)]
pub(crate) struct SearchResults {
    sets: Mutex<BTreeMap<SearchResultId, ResultSet>>,
}

/// Turns the log's hits, already filtered by the caller's scope, into wire hits. A hit whose
/// session this Router no longer addresses is dropped before anything is counted.
pub(crate) async fn wire_hits(
    logged: Vec<LoggedHit>,
    machine_id: &MachineId,
    directory: &dyn ReadSessionDirectory,
    person: &workspace_ids::PersonId,
    lease: Option<&workspace_ids::SideLeaseId>,
    clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
) -> Vec<SearchHit> {
    let mut hits = Vec::with_capacity(logged.len());
    for hit in logged {
        let log_key = SessionLogKey::new(hit.session_key.clone());
        if let Some(address) = directory
            .search_address(&log_key, person, lease, clock.clone())
            .await
        {
            hits.extend(wire_hit(hit, machine_id, address));
        }
    }
    hits
}

fn wire_hit(
    hit: LoggedHit,
    machine_id: &MachineId,
    (session_id, attachment_generation): (SessionId, AttachmentGeneration),
) -> Option<SearchHit> {
    Some(SearchHit {
        address: SessionReadAddress {
            machine_id: machine_id.clone(),
            session_id,
            attachment_generation,
        },
        hit: SearchHitRef {
            history_id: hit.history_id.parse().ok()?,
            item_id: hit.item_id.parse().ok()?,
            place: hit.place.into(),
            revision: hit.event_number.into(),
        },
        matched_field: match hit.speaker {
            SearchSpeaker::Person => SearchMatchedField::UserMessage,
            SearchSpeaker::Agent => SearchMatchedField::AssistantText,
            SearchSpeaker::ToolRequest => SearchMatchedField::ToolRequest,
        },
        snippet: Some(bounded(&hit.snippet, SNIPPET_MAX_BYTES)),
    })
}

impl SearchResults {
    /// Keeps a new result set of at most the hit cap, dropping expired sets and, past the
    /// Router's bound, the oldest.
    pub(crate) fn keep(
        &self,
        result_id: SearchResultId,
        digest: SearchScopeDigest,
        mut hits: Vec<SearchHit>,
        now: ClockInstant,
        limits: &ReadLimits,
    ) {
        let truncated = hits.len() > limits.search_hit_cap;
        hits.truncate(limits.search_hit_cap);
        let mut sets = self.sets.lock().unwrap_or_else(PoisonError::into_inner);
        sets.retain(|_, set| set.expires_at > now);
        while sets.len() >= limits.search_results_total.max(1) {
            let Some(oldest) = sets.keys().next().cloned() else {
                break;
            };
            sets.remove(&oldest);
        }
        sets.insert(
            result_id,
            ResultSet {
                digest,
                hits,
                truncated,
                expires_at: now.after(limits.search_result_lifetime),
            },
        );
    }

    /// One page of a kept result set, for the scope it was made under.
    pub(crate) fn page(
        &self,
        result_id: &SearchResultId,
        digest: &SearchScopeDigest,
        from_hit: u32,
        limit: u32,
        now: ClockInstant,
        limits: &ReadLimits,
    ) -> Result<SearchBody, ContinuationRefusal> {
        let mut sets = self.sets.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(set) = sets.get(result_id) else {
            return Err(ContinuationRefusal::Unknown);
        };
        if set.expires_at <= now {
            sets.remove(result_id);
            return Err(ContinuationRefusal::Expired);
        }
        if set.digest != *digest {
            sets.remove(result_id);
            return Err(ContinuationRefusal::ScopeChanged);
        }
        let start = usize::try_from(from_hit).unwrap_or(usize::MAX);
        if start > set.hits.len() {
            return Err(ContinuationRefusal::PastTheEnd);
        }
        let count = usize::try_from(limit.min(limits.search_page_hits)).unwrap_or(usize::MAX);
        let end = start.saturating_add(count).min(set.hits.len());
        Ok(SearchBody {
            result_id: result_id.clone(),
            hits: set.hits.get(start..end).unwrap_or_default().to_vec(),
            next: if end < set.hits.len() {
                SearchNext::More {
                    from_hit: u32::try_from(end).unwrap_or(u32::MAX),
                }
            } else {
                SearchNext::Exhausted
            },
            truncated: set.truncated,
        })
    }
}
