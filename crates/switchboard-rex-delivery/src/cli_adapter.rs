//! Unix-only Rex transport. No PATH resolution, server autostart or terminal output diagnostics.
use crate::{
    composer_probe::probe_composer,
    domain::{
        ComposerState, RexInstanceId, RexInteractiveHarness, RexNudgeKind, RexSessionId,
        RexUnavailableReason as Error, VerifiedRexTarget,
    },
    ports::{Foreground, RexDeliveryPort, RexResult, RexSessionClient, TerminalState},
};
use router_clock::{RuntimeClock, timeout};
use rustix::process::geteuid;
use serde_json::{Value, json};
use std::{
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

const APP: &str = "/Applications/Rex.app/Contents/Helpers/Rex Server.rex/Contents/MacOS/rex";
const USER_APP: &str = "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex";
fn allowed_directory(path: &Path, mode: u32, uid: u32, bundle: bool) -> bool {
    mode & 0o002 == 0
        && (mode & 0o020 == 0 || (bundle && uid == 0 && path == Path::new("/Applications")))
}
fn trusted_binary(path: &Path, owner: u32) -> bool {
    let bundle = path == Path::new(APP);
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    let Ok(file) = path.symlink_metadata() else {
        return false;
    };
    file.is_file()
        && file.mode() & 0o122 == 0o100
        && (file.uid() == owner || (bundle && file.uid() == 0))
        && path.ancestors().skip(1).all(|dir| {
            dir.symlink_metadata().is_ok_and(|m| {
                m.is_dir()
                    && (m.uid() == 0 || m.uid() == owner)
                    && allowed_directory(dir, m.mode(), m.uid(), bundle)
            })
        })
}
fn private_socket(path: &Path, owner: u32) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.file_type().is_socket() && m.uid() == owner && m.mode() & 0o777 == 0o600)
        && path.parent().is_some_and(|parent| {
            parent
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir() && m.uid() == owner && m.mode() & 0o777 == 0o700)
                && parent
                    .ancestors()
                    .all(|dir| dir.symlink_metadata().is_ok_and(|m| m.is_dir()))
        })
}
pub struct CliRexDeliveryAdapter {
    clock: Arc<dyn RuntimeClock>,
    paths: Vec<PathBuf>,
}
impl CliRexDeliveryAdapter {
    pub fn new(
        clock: Arc<dyn RuntimeClock>,
        binary: Option<PathBuf>,
        home: Option<PathBuf>,
    ) -> Self {
        let paths = match binary {
            Some(path) => vec![path],
            None => home
                .map(|dir| dir.join(USER_APP))
                .into_iter()
                .chain([PathBuf::from(APP)])
                .collect(),
        };
        Self { clock, paths }
    }
    async fn invoke(&self, target: &VerifiedRexTarget, args: &[&str]) -> Result<Value, Error> {
        let uid = geteuid().as_raw();
        let binary = self
            .paths
            .iter()
            .find(|p| trusted_binary(p, uid))
            .ok_or(Error::RexBinaryMissing)?;
        if !private_socket(&target.server.path, uid) {
            return Err(Error::InvalidSocketPermissions);
        }
        let output = timeout(
            self.clock.as_ref(),
            Duration::from_secs(3),
            tokio::process::Command::new(binary)
                .args(["--autostart=false", "-S", &target.server.uri])
                .args(args)
                .env_clear()
                .stdin(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|_| Error::ServerUnreachable)?;
        if !output.status.success() {
            if args.starts_with(&["block", "inspect"])
                && String::from_utf8_lossy(&output.stderr).contains("not_found")
            {
                return Err(Error::BlockClosed);
            }
            return Err(Error::ServerUnreachable);
        }
        serde_json::from_slice(&output.stdout).map_err(|_| Error::ProtocolError)
    }
    async fn call(
        &self,
        t: &VerifiedRexTarget,
        method: &str,
        payload: Value,
    ) -> Result<Value, Error> {
        self.invoke(
            t,
            &[
                "block",
                "call",
                "-b",
                t.block().as_str(),
                method,
                &payload.to_string(),
            ],
        )
        .await
    }
    async fn api(
        &self,
        t: &VerifiedRexTarget,
        method: &str,
        sid: &RexSessionId,
    ) -> Result<Value, Error> {
        self.invoke(
            t,
            &[
                "api",
                "call",
                method,
                &json!({"session_id":sid.0}).to_string(),
            ],
        )
        .await
    }
}
fn string<'a>(v: &'a Value, key: &str) -> Result<&'a str, Error> {
    v.get(key)
        .ok_or(Error::ProtocolError)?
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::ProtocolError)
}
fn boolean(v: &Value, key: &str) -> Result<bool, Error> {
    v.get(key)
        .ok_or(Error::ProtocolError)?
        .as_bool()
        .ok_or(Error::ProtocolError)
}
fn list<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>, Error> {
    v.get(key)
        .ok_or(Error::ProtocolError)?
        .as_array()
        .ok_or(Error::ProtocolError)
}
fn number<T: TryFrom<u64>>(v: &Value, key: &str) -> Result<T, Error> {
    v.get(key)
        .ok_or(Error::ProtocolError)?
        .as_u64()
        .and_then(|n| T::try_from(n).ok())
        .ok_or(Error::ProtocolError)
}
fn optional<'a>(v: &'a Value, key: &str) -> Result<Option<&'a str>, Error> {
    if v.get(key).is_none_or(Value::is_null) {
        Ok(None)
    } else {
        string(v, key).map(Some)
    }
}

impl RexDeliveryPort for CliRexDeliveryAdapter {
    fn server_status<'a>(
        &'a self,
        t: &'a VerifiedRexTarget,
    ) -> RexResult<'a, (RexInstanceId, u32)> {
        Box::pin(async move {
            let status = self.invoke(t, &["server", "status", "--json"]).await?;
            let uid = number::<u32>(status.get("you").ok_or(Error::ProtocolError)?, "uid")?;
            if uid != geteuid().as_raw()
                || string(&status, "transport")? != "unix"
                || string(&status, "admission")? != "peer_credentials"
            {
                return Err(Error::InvalidPeer);
            }
            Ok((
                RexInstanceId(
                    string(&status, "instance_id")?
                        .parse()
                        .map_err(|_| Error::ProtocolError)?,
                ),
                uid,
            ))
        })
    }
    fn inspect<'a>(&'a self, t: &'a VerifiedRexTarget) -> RexResult<'a, RexSessionId> {
        Box::pin(async move {
            let reply = self
                .invoke(t, &["block", "inspect", t.block().as_str(), "--json"])
                .await?;
            let block = reply.get("block").ok_or(Error::ProtocolError)?;
            if string(block, "creator_name")? != "com.superlogical.terminal" {
                return Err(Error::NonTerminalBlock);
            }
            if string(block, "block_id")? != t.block().as_str() {
                return Err(Error::BlockClosed);
            }
            Ok(RexSessionId(string(block, "session_id")?.to_owned()))
        })
    }
    fn terminal_state<'a>(&'a self, t: &'a VerifiedRexTarget) -> RexResult<'a, TerminalState> {
        Box::pin(async move {
            let input = self.call(t, "input_mode", json!({})).await?;
            let modes = self.call(t, "modes", json!({})).await?;
            let mut keyboard_disabled = false;
            for mode in list(&modes, "modes")? {
                let disabled = match optional(mode, "name")? {
                    Some(name) => name == "disable_keyboard",
                    None => number::<u32>(mode, "mode")? == 2,
                };
                if disabled && boolean(mode, "set")? {
                    keyboard_disabled = true;
                }
            }
            let status = self.call(t, "program_status", json!({})).await?;
            let mut statuses = Vec::new();
            for record in list(&status, "records")? {
                let pid = if record.get("owner").is_none_or(Value::is_null) {
                    None
                } else {
                    Some(number(
                        record.get("owner").ok_or(Error::ProtocolError)?,
                        "pid",
                    )?)
                };
                statuses.push((pid, string(record, "state")?.to_owned()));
            }
            Ok(TerminalState {
                canonical: boolean(&input, "canonical")?,
                echo: boolean(&input, "echo")?,
                signals: boolean(&input, "signals")?,
                keyboard_disabled,
                statuses,
            })
        })
    }
    fn focused<'a>(
        &'a self,
        t: &'a VerifiedRexTarget,
        sid: &'a RexSessionId,
    ) -> RexResult<'a, bool> {
        Box::pin(async move {
            let view = self.api(t, "session.view", sid).await?;
            if string(&view, "session_id")? != sid.0 {
                return Err(Error::ProtocolError);
            }
            let Some(active) = optional(&view, "active_window_id")? else {
                return Ok(false);
            };
            for window in list(&view, "windows")? {
                if string(window, "window_id")? == active {
                    return Ok(optional(window, "focused_block_id")? == Some(t.block().as_str()));
                }
            }
            Err(Error::ProtocolError)
        })
    }
    fn clients<'a>(
        &'a self,
        t: &'a VerifiedRexTarget,
        sid: &'a RexSessionId,
    ) -> RexResult<'a, Vec<RexSessionClient>> {
        Box::pin(async move {
            let reply = self.api(t, "session.list_clients", sid).await?;
            list(&reply, "clients")?
                .iter()
                .map(|client| {
                    if !client.is_object() {
                        return Err(Error::ProtocolError);
                    }
                    Ok(RexSessionClient {
                        connection_state: optional(client, "connection_state")?.map(str::to_owned),
                        kind: optional(client.get("info").unwrap_or(&Value::Null), "kind")?
                            .map(str::to_owned),
                    })
                })
                .collect()
        })
    }
    fn probe_composer<'a>(
        &'a self,
        t: &'a VerifiedRexTarget,
        harness: RexInteractiveHarness,
    ) -> RexResult<'a, ComposerState> {
        Box::pin(async move {
            let params = json!({
                "format":"text",
                "area":{"from":{"tag":"active","x":0,"y":0}},
                "trim":true,
                "max_bytes":65536
            });
            let reply = self.call(t, "format", params).await?;
            if reply.get("id").is_some_and(|id| !id.is_null()) {
                return Ok(ComposerState::Unrecognized);
            }
            Ok(probe_composer(harness, string(&reply, "content")?))
        })
    }
    fn process<'a>(&'a self, t: &'a VerifiedRexTarget) -> RexResult<'a, Option<Foreground>> {
        Box::pin(async move {
            let reply = self.call(t, "process", json!({})).await?;
            if reply.get("last_exit").is_some_and(|exit| !exit.is_null()) {
                return Ok(None);
            }
            let fg = reply.get("foreground").ok_or(Error::ProtocolError)?;
            Ok(Some(Foreground {
                pid: number(fg, "pid")?,
                user_id: number(fg, "user_id")?,
                name: string(fg, "name")?.to_owned(),
                script: optional(fg, "script")?.map(str::to_owned),
            }))
        })
    }
    fn send_atomic_nudge<'a>(
        &'a self,
        t: &'a VerifiedRexTarget,
        kind: RexNudgeKind,
    ) -> RexResult<'a, ()> {
        Box::pin(async move {
            let reply = self
                .call(
                    t,
                    "input",
                    json!({"parts":[{"paste":kind.text()},{"key":"enter"}]}),
                )
                .await?;
            if !reply.is_object() || reply.get("error").is_some() {
                return Err(Error::ProtocolError);
            }
            Ok(())
        })
    }
}

#[cfg(test)]
#[path = "cli_adapter_test.rs"]
mod tests;
