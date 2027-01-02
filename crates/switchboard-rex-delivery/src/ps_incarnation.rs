//! OS evidence is sampled in UTC, independently of Rex's process description.
use crate::domain::Foreground;
use crate::ports::{
    AncestorProcess, BoxFuture, ProcessAncestors, ProcessIncarnationPort, ProcessStart,
};
use router_clock::{RuntimeClock, timeout};
use rustix::process::{Pid, geteuid, test_kill_process};
use std::path::Path;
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
    fn inspect_ancestors<'a>(
        &'a self,
        pids: &'a [i32],
    ) -> BoxFuture<'a, Option<Vec<AncestorProcess>>> {
        Box::pin(async move {
            let selection = pid_list(pids.iter().copied());
            if selection.is_empty() {
                return Some(Vec::new());
            }
            let output = self
                .ps(&["-p", &selection, "-o", "pid=,uid=,lstart=,comm="])
                .await?;
            let rows = parse_ancestor_rows(&output)?;
            #[cfg(target_os = "linux")]
            {
                tokio::task::spawn_blocking(move || linux_processes(rows))
                    .await
                    .ok()?
            }
            #[cfg(not(target_os = "linux"))]
            {
                let mut processes = tokio::task::spawn_blocking(move || resolve_programs(rows))
                    .await
                    .ok()??;
                let interpreters = pid_list(
                    processes
                        .iter()
                        .filter(|(_, p)| is_interpreter(&p.program))
                        .map(|(_, p)| p.program.pid),
                );
                if !interpreters.is_empty() {
                    let args = self.ps(&["-p", &interpreters, "-o", "pid=,args="]).await?;
                    attach_scripts(&mut processes, &args)?;
                }
                Some(processes.into_iter().map(|(_, process)| process).collect())
            }
        })
    }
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

fn pid_list(pids: impl Iterator<Item = i32>) -> String {
    pids.filter(|pid| *pid > 1)
        .map(|pid| pid.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

struct ProcessRow {
    pid: i32,
    uid: u32,
    start: i64,
    command: String,
}

fn field<'a>(line: &mut &'a str) -> Option<&'a str> {
    let (token, rest) = line.trim_start().split_once(char::is_whitespace)?;
    *line = rest;
    Some(token)
}

fn parse_ancestor_rows(output: &str) -> Option<Vec<ProcessRow>> {
    output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|mut line| {
            let pid = field(&mut line)?.parse().ok()?;
            let uid = field(&mut line)?.parse().ok()?;
            let timestamp = line.trim_start();
            for _ in 0..5 {
                field(&mut line)?;
            }
            let start = parse_start_ms(timestamp.strip_suffix(line)?)?;
            let command = line.trim().to_owned();
            (pid > 1 && !command.is_empty()).then_some(ProcessRow {
                pid,
                uid,
                start,
                command,
            })
        })
        .collect()
}

fn identify(row: &ProcessRow, executable: &str) -> Option<AncestorProcess> {
    let file = Path::new(executable);
    let basename = file.file_name()?.to_str()?;
    let name = if basename == executable {
        basename.strip_prefix('-').unwrap_or(basename)
    } else {
        basename
    };
    if name.is_empty() {
        return None;
    }
    Some(AncestorProcess {
        program: Foreground {
            pid: row.pid,
            user_id: row.uid,
            name: name.to_owned(),
            path: file.is_absolute().then(|| executable.to_owned()),
            script: None,
        },
        started_at_ms: row.start,
    })
}

fn is_interpreter(program: &Foreground) -> bool {
    matches!(program.name.as_str(), "node" | "bun")
}

fn script_argument<'a>(mut args: impl Iterator<Item = &'a str>) -> Option<String> {
    args.find(|arg| !arg.is_empty() && !arg.starts_with('-'))
        .map(str::to_owned)
}

#[cfg(target_os = "linux")]
fn linux_processes(rows: Vec<ProcessRow>) -> Option<Vec<AncestorProcess>> {
    use std::io::ErrorKind;
    let mut processes = Vec::new();
    for row in rows {
        let root = std::path::PathBuf::from(format!("/proc/{}", row.pid));
        let mut process = match std::fs::read_link(root.join("exe")) {
            Ok(path) => {
                let path = path.to_str()?;
                identify(&row, path.strip_suffix(" (deleted)").unwrap_or(path))?
            }
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) if error.kind() == ErrorKind::PermissionDenied => {
                identify(&row, Path::new(&row.command).file_name()?.to_str()?)?
            }
            Err(_) => return None,
        };
        if is_interpreter(&process.program) {
            let args = match std::fs::read_to_string(root.join("cmdline")) {
                Ok(args) => args,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(_) => return None,
            };
            process.program.script = script_argument(args.split('\0').skip(1));
        }
        processes.push(process);
    }
    Some(processes)
}

#[cfg(not(target_os = "linux"))]
fn resolve_programs(rows: Vec<ProcessRow>) -> Option<Vec<(String, AncestorProcess)>> {
    rows.into_iter()
        .map(|row| {
            let file = Path::new(&row.command);
            let resolved = if file.is_absolute() {
                match std::fs::canonicalize(file) {
                    Ok(path) => path,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => file.to_owned(),
                    Err(_) => return None,
                }
            } else {
                file.to_owned()
            };
            let process = identify(&row, resolved.to_str()?)?;
            Some((row.command, process))
        })
        .collect()
}

#[cfg(any(test, not(target_os = "linux")))]
fn attach_scripts(processes: &mut [(String, AncestorProcess)], output: &str) -> Option<()> {
    for mut line in output.lines().filter(|line| !line.trim().is_empty()) {
        let pid = field(&mut line)?.parse::<i32>().ok()?;
        let (command, process) = processes.iter_mut().find(|(_, p)| p.program.pid == pid)?;
        let args = line.trim();
        let tail = if command.contains(char::is_whitespace) {
            let rest = args.strip_prefix(command.as_str())?;
            if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
                return None;
            }
            rest
        } else {
            args.split_once(char::is_whitespace)
                .map_or("", |(_, rest)| rest)
        };
        process.program.script = script_argument(tail.split_whitespace());
    }
    Some(())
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
