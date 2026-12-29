use crate::protocol::{BridgeError as Error, Frame, Notification, Reply, Request};
use futures_util::StreamExt;
use router_clock::RuntimeClock;
use std::{collections::HashMap, path::PathBuf, process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::AsyncWriteExt,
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
                (false, None, Some(e)) => Err(match e.code.as_str() {
                    "unauthorized_full_access" | "settings_unavailable" => Error::Unauthorized,
                    "not_restored" => Error::NotRestored,
                    "sdk_failure" => Error::OutcomeUnknown,
                    _ => Error::Refused,
                }),
                _ => Err(Error::OutcomeUnknown),
            };
            let _ = pending.remove(&id).ok_or(Error::InvalidFrame)?.send(reply);
            Ok(None)
        }
    }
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
    let mut command = Command::new(&launch.node);
    if launch.clear_environment {
        command.env_clear();
    }
    if launch.environment.contains_key("ANTHROPIC_BASE_URL")
        && launch.environment.contains_key("ANTHROPIC_AUTH_TOKEN")
    {
        command.env_remove("CLAUDE_CODE_OAUTH_TOKEN");
    }
    let mut child = command
        .args([
            "--input-type=module",
            "-e",
            LOAD,
            url.as_str(),
            &SOURCE.len().to_string(),
        ])
        .envs(&launch.environment)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| Error::Unavailable)?;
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
                        let Ok(mut line) = serde_json::to_vec(&request) else { break };
                        line.push(b'\n');
                        pending.insert(request.id, reply);
                        if input.write_all(&line).await.is_err() {
                            break;
                        }
                    }
                    line = output.next() => {
                        let Some(Ok(line)) = line else { break };
                        let Ok(frame) = serde_json::from_str(&line) else { break };
                        match resolve(frame, &mut pending) {
                            Ok(Some(note)) => {
                                if events.send(note).await.is_err() { break }
                            }
                            Ok(None) => {}
                            Err(_) => break,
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
