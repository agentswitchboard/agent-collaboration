use crate::protocol::{
    BridgeError as Error, Frame, Notification, Reply, Request, sanitized_detail, warn_bridge,
};
use futures_util::StreamExt;
use router_clock::RuntimeClock;
use std::{collections::HashMap, path::PathBuf, process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader},
    process::Command,
    sync::{mpsc, oneshot},
};
use tokio_util::{
    codec::{FramedRead, LinesCodec},
    sync::CancellationToken,
    task::TaskTracker,
};
use url::Url;
use uuid::Uuid;
const SOURCE: &str = include_str!("claude_sdk_bridge.mjs");
// Read only the embedded module here. The SDK URL is argv[1], credentials and frames stay off argv.
const LOAD: &str = r#"import {readSync} from 'node:fs';
const code=Buffer.alloc(Number(process.argv[2]));
for(let offset=0;offset<code.length;){
 const n=readSync(0,code,offset,code.length-offset,null);
 if(!n)throw Error('short module');
 offset+=n;
}
await import('data:text/javascript;base64,'+code.toString('base64'));"#;
#[derive(Clone)]
pub struct Launch {
    pub node: PathBuf,
    pub sdk: PathBuf,
    pub clear_environment: bool,
    pub environment: std::collections::BTreeMap<String, String>,
}
pub(crate) struct Outbound(pub Request, pub oneshot::Sender<Reply>);
type Responses = HashMap<Uuid, oneshot::Sender<Reply>>;
fn resolve(frame: Frame, pending: &mut Responses) -> Result<Option<Notification>, Error> {
    match frame {
        Frame::Notification(note) => Ok(Some(note)),
        Frame::Response {
            id,
            ok,
            result,
            error,
        } => {
            let reply = match (ok, result, error) {
                (true, Some(value), None) => Ok(value),
                (false, None, Some(e)) => Err(e.into_error()),
                _ => {
                    warn_bridge(
                        "invalid_response",
                        "inconsistent response status, result and error",
                    );
                    Err(Error::InvalidFrame)
                }
            };
            let _ = pending.remove(&id).ok_or(Error::InvalidFrame)?.send(reply);
            Ok(None)
        }
    }
}
pub(crate) fn is_rex_env_key(key: &std::ffi::OsStr) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        key.as_bytes().starts_with(b"REX_")
    }
    #[cfg(not(unix))]
    {
        key.to_string_lossy().starts_with("REX_")
    }
}

pub(crate) fn build_command(launch: &Launch, url: &Url) -> Command {
    let mut command = Command::new(&launch.node);
    if launch.clear_environment {
        command.env_clear();
    } else {
        for (key, _) in std::env::vars_os() {
            if is_rex_env_key(&key) {
                command.env_remove(key);
            }
        }
    }
    if launch.environment.contains_key("ANTHROPIC_BASE_URL")
        && launch.environment.contains_key("ANTHROPIC_AUTH_TOKEN")
    {
        command.env_remove("CLAUDE_CODE_OAUTH_TOKEN");
    }
    command
        .args([
            "--input-type=module",
            "-e",
            LOAD,
            url.as_str(),
            &SOURCE.len().to_string(),
        ])
        .envs(
            launch
                .environment
                .iter()
                .filter(|(k, _)| !k.starts_with("REX_")),
        )
        .env("CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

pub(crate) async fn start(
    launch: &Launch,
    clock: Arc<dyn RuntimeClock>,
    tasks: &TaskTracker,
    stop: CancellationToken,
    mut outgoing: mpsc::Receiver<Outbound>,
    events: mpsc::Sender<Notification>,
) -> Result<(), Error> {
    let url = Url::from_file_path(&launch.sdk).map_err(|()| Error::Installation)?;
    let mut child = build_command(launch, &url)
        .spawn()
        .map_err(|_| Error::Unavailable)?;
    let stderr = child.stderr.take().ok_or(Error::Unavailable)?;
    let stderr_stop = stop.clone();
    tasks.spawn(async move {
        stderr_stop.run_until_cancelled(read_stderr(stderr, |line| {
            let correlation_id = Uuid::now_v7();
            tracing::warn!(target: "claude_sdk_harness::bridge_stderr", %correlation_id, code = "bridge_stderr", %line, "Claude SDK bridge stderr");
        })).await;
    });
    let mut input = child.stdin.take().ok_or(Error::Unavailable)?;
    let mut output = FramedRead::new(
        child.stdout.take().ok_or(Error::Unavailable)?,
        LinesCodec::new(),
    );
    // D204: Bound a frozen Node process only while loading the embedded module.
    // No session or prompt has been submitted at this point.
    router_clock::timeout(
        clock.as_ref(),
        Duration::from_secs(30),
        input.write_all(SOURCE.as_bytes()),
    )
    .await
    .map_err(|_| Error::Unavailable)?
    .map_err(|_| Error::Unavailable)?;
    tasks.spawn(async move {
        let mut pending = Responses::new();
        let pump = async {
            loop {
                tokio::select! {
                    message = outgoing.recv() => {
                        let Some(Outbound(request, reply)) = message else { break };
                        let Ok(mut line) = serde_json::to_vec(&request) else {
                            warn_bridge("invalid_frame", "could not encode bridge request");
                            break
                        };
                        line.push(b'\n');
                        pending.insert(request.id, reply);
                        if let Err(error) = input.write_all(&line).await {
                            warn_bridge("write_failed", &error.to_string());
                            break;
                        }
                    }
                    line = output.next() => {
                        let Some(Ok(line)) = line else {
                            warn_bridge("read_failed", "bridge output ended or could not be decoded");
                            break
                        };
                        let Ok(frame) = serde_json::from_str(&line) else {
                            warn_bridge("invalid_frame", "unrecognized or malformed bridge frame");
                            break
                        };
                        match resolve(frame, &mut pending) {
                            Ok(Some(note)) => {
                                if events.send(note).await.is_err() { break }
                            }
                            Ok(None) => {}
                            Err(error) => { warn_bridge("invalid_frame", &error.to_string()); break },
                        }
                    }
                }
            }
        };
        stop.run_until_cancelled(pump).await;
        drop(events);
        drop(pending);
        drop(input);
        // D204: After shutdown, allow graceful exit on EOF before killing and
        // reaping the stopped child. This deadline never applies to live work.
        if router_clock::timeout(clock.as_ref(), Duration::from_secs(2), child.wait())
            .await
            .is_err()
        {
            let _ = child.kill().await;
        }
    });
    Ok(())
}

// Keep draining an oversized line without retaining its tail or splitting it into new records.
async fn read_stderr(input: impl AsyncRead + Unpin, mut report: impl FnMut(String)) {
    const LIMIT: usize = 2048;
    let mut reader = BufReader::new(input);
    let mut line = Vec::with_capacity(LIMIT);
    loop {
        let chunk = match reader.fill_buf().await {
            Ok([]) => {
                if !line.is_empty() {
                    report(sanitized_detail(&String::from_utf8_lossy(&line), LIMIT));
                }
                break;
            }
            Ok(chunk) => chunk,
            Err(error) => {
                warn_bridge("stderr_read", &error.to_string());
                break;
            }
        };
        for byte in chunk {
            if *byte == b'\n' {
                if !line.is_empty() {
                    report(sanitized_detail(&String::from_utf8_lossy(&line), LIMIT));
                }
                line.clear();
            } else if line.len() < LIMIT {
                line.push(*byte);
            }
        }
        let consumed = chunk.len();
        reader.consume(consumed);
    }
}

#[cfg(test)]
#[path = "process_test.rs"]
mod tests;
