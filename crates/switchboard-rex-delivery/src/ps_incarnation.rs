//! OS evidence is sampled in UTC, independently of Rex's process description.
use crate::ports::{BoxFuture, ProcessAncestors, ProcessIncarnationPort, ProcessStart};
use router_clock::{RuntimeClock, timeout};
use rustix::process::{Pid, geteuid, test_kill_process};
use std::{process::Stdio, sync::Arc, time::Duration};

pub struct PsProcessIncarnationAdapter(pub Arc<dyn RuntimeClock>);
impl PsProcessIncarnationAdapter {
    /// Nothing when `ps` could not be asked or complained.
    async fn ps(&self, arguments: &[&str]) -> Option<String> {
        let output = timeout(
            self.0.as_ref(),
            Duration::from_secs(3),
            tokio::process::Command::new("/bin/ps")
                .args(arguments)
                .env_clear()
                .env("LC_ALL", "C")
                .env("TZ", "UTC")
                .stdin(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .ok()?
        .ok()?;
        answer_of(output)
    }
}
/// `ps` ends with an error also when it only finds no process, but then without a word. Text on
/// its error channel means that it could not look.
fn answer_of(output: std::process::Output) -> Option<String> {
    if !output.stderr.is_empty() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}
impl ProcessIncarnationPort for PsProcessIncarnationAdapter {
    fn owner_uid(&self) -> u32 {
        geteuid().as_raw()
    }
    fn router_pid(&self) -> Option<i32> {
        i32::try_from(std::process::id()).ok()
    }
    fn started_at(&self, pid: i32) -> BoxFuture<'_, ProcessStart> {
        Box::pin(async move {
            if Pid::from_raw(pid).is_none_or(|pid| test_kill_process(pid).is_err()) {
                return ProcessStart::Gone;
            }
            let answer = self.ps(&["-p", &pid.to_string(), "-o", "lstart="]).await;
            answer.map_or(ProcessStart::NoAnswer, |field| process_start(&field))
        })
    }
    fn with_ancestors(&self, caller: i32) -> BoxFuture<'_, ProcessAncestors> {
        Box::pin(async move {
            let table = self.ps(&["-A", "-o", "pid=,ppid="]).await;
            match table {
                Some(table) => ProcessAncestors::Known(ancestry(caller, &table)),
                None => ProcessAncestors::NoAnswer,
            }
        })
    }
}

fn process_start(field: &str) -> ProcessStart {
    if field.trim().is_empty() {
        return ProcessStart::Gone;
    }
    parse_start_ms(field).map_or(ProcessStart::NoAnswer, ProcessStart::AtMs)
}

fn parse_start_ms(field: &str) -> Option<i64> {
    let start = chrono::NaiveDateTime::parse_from_str(field.trim(), "%a %b %e %T %Y").ok()?;
    Some(start.and_utc().timestamp_millis())
}

/// The caller first. A process that is gone has no ancestors, and process 1 adopts every orphan,
/// so it is nobody's ancestor here.
fn ancestry(caller: i32, table: &str) -> Vec<i32> {
    let parents: std::collections::BTreeMap<i32, i32> = table
        .lines()
        .filter_map(|line| {
            let mut pids = line.split_whitespace().map(str::parse);
            Some((pids.next()?.ok()?, pids.next()?.ok()?))
        })
        .collect();
    let mut chain = Vec::new();
    let mut next = caller;
    while next > 1
        && !chain.contains(&next)
        && let Some(parent) = parents.get(&next)
    {
        chain.push(next);
        next = *parent;
    }
    chain
}

#[cfg(test)]
#[path = "ps_incarnation_test.rs"]
mod tests;
