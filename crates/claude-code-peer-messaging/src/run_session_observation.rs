//! Compare the record for this run with other live claims to the same chat.
use crate::claude_code_session_registry::{
    ClaudeCodeSessionRegistry, ClaudeRunSessionObservation, process_id_from_filename,
    read_peer_envelope, read_registry_record,
};
use crate::registry_process_start::parse_ps_start;
use collaboration_protocol::SessionId;
use serde_json::Value;

fn start_second(record: &Value) -> Option<u64> {
    let millis = parse_ps_start(record.get("procStart")?.as_str()?)?;
    Some(u64::try_from(millis).ok()? / 1000)
}

impl ClaudeCodeSessionRegistry {
    /// Observation needs a process start. The chat's own start cannot identify a reused PID.
    pub fn observe_run_session(
        &self,
        process_id: u32,
        process_started_seconds: u64,
        mut is_sibling_run_live: impl FnMut(u32, Option<u64>) -> bool,
    ) -> ClaudeRunSessionObservation {
        use ClaudeRunSessionObservation as Observation;
        let path = self.directory().join(format!("{process_id}.json"));
        let record = match read_registry_record(&path) {
            Ok(record) => record,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Observation::NotFound,
            Err(_) => return Observation::Unreadable,
        };
        if record.get("pid").and_then(Value::as_u64) != Some(u64::from(process_id)) {
            return Observation::PidMismatch;
        }
        let Some(session_id) = record
            .get("sessionId")
            .and_then(Value::as_str)
            .and_then(|s| SessionId::try_from(s.to_owned()).ok())
        else {
            return Observation::Unreadable;
        };
        let Some(recorded_seconds) = start_second(&record) else {
            return Observation::MissingProcStart {
                session_id: Some(session_id),
            };
        };
        if recorded_seconds != process_started_seconds {
            return Observation::StaleStartTime {
                recorded_seconds,
                expected_seconds: process_started_seconds,
            };
        }
        let Ok(entries) = std::fs::read_dir(self.directory()) else {
            return Observation::Unreadable;
        };
        let mut conflicting_live_pids = Vec::new();
        for entry in entries {
            let Ok(entry) = entry else {
                return Observation::Unreadable;
            };
            let Some(pid) =
                process_id_from_filename(&entry.file_name()).filter(|pid| *pid != process_id)
            else {
                continue;
            };
            let Some(sibling) = read_peer_envelope(&entry.path()) else {
                continue;
            };
            if sibling.get("pid").and_then(Value::as_u64) == Some(u64::from(pid))
                && sibling.get("sessionId") == record.get("sessionId")
                && is_sibling_run_live(pid, start_second(&sibling))
            {
                conflicting_live_pids.push(pid);
            }
        }
        conflicting_live_pids.sort_unstable();
        conflicting_live_pids.dedup();
        Observation::Matched {
            session_id,
            conflicting_live_pids,
        }
    }
}

#[cfg(test)]
#[path = "run_session_observation_test.rs"]
mod tests;
