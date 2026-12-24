//! OS evidence is sampled in UTC, independently of Rex's process description.
use crate::ports::{BoxFuture, ProcessIncarnationPort};
use router_clock::{RuntimeClock, timeout};
use rustix::process::{Pid, geteuid, test_kill_process};
use std::{process::Stdio, sync::Arc, time::Duration};

pub struct PsProcessIncarnationAdapter(pub Arc<dyn RuntimeClock>);
impl PsProcessIncarnationAdapter {
    async fn field(&self, pid: i32, field: &str) -> Option<String> {
        if pid <= 0 {
            return None;
        }
        let output = timeout(
            self.0.as_ref(),
            Duration::from_secs(3),
            tokio::process::Command::new("/bin/ps")
                .args(["-p", &pid.to_string(), "-o", field])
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
        if !output.status.success() {
            return None;
        }
        String::from_utf8(output.stdout).ok()
    }
}
impl ProcessIncarnationPort for PsProcessIncarnationAdapter {
    fn owner_uid(&self) -> u32 {
        geteuid().as_raw()
    }
    fn started_at_ms(&self, pid: i32) -> BoxFuture<'_, Option<i64>> {
        Box::pin(async move {
            test_kill_process(Pid::from_raw(pid)?).ok()?;
            let field = self.field(pid, "lstart=").await?;
            parse_start_ms(&field)
        })
    }
    fn is_same_or_descendant(&self, caller: i32, ancestor: i32) -> BoxFuture<'_, bool> {
        Box::pin(walk_ancestors(caller, ancestor, move |pid| async move {
            self.field(pid, "ppid=").await?.trim().parse().ok()
        }))
    }
}

fn parse_start_ms(field: &str) -> Option<i64> {
    let start = chrono::NaiveDateTime::parse_from_str(field.trim(), "%a %b %e %T %Y").ok()?;
    Some(start.and_utc().timestamp_millis())
}

async fn walk_ancestors<F: Future<Output = Option<i32>>>(
    mut caller: i32,
    ancestor: i32,
    mut parent_of: impl FnMut(i32) -> F,
) -> bool {
    if caller <= 1 || ancestor <= 1 {
        return false;
    }
    let mut visited = std::collections::BTreeSet::new();
    for _ in 0..32 {
        if caller == ancestor {
            return true;
        }
        if !visited.insert(caller) {
            return false;
        }
        let Some(parent) = parent_of(caller).await.filter(|pid| *pid > 1) else {
            return false;
        };
        caller = parent;
    }
    caller == ancestor
}

#[cfg(test)]
#[path = "ps_incarnation_test.rs"]
mod tests;
