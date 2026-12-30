//! Tells the Router in which Rex pane this chat runs, so that a waiting message can reach it.
//!
//! Only a command that runs inside the chat knows the pane. Every such command says so after its
//! own work, and the Router decides alone whether that is true and whether anything changes.
use router_clock::{RuntimeClock, timeout};
use std::{ffi::OsString, path::Path, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
};

/// The most a command waits here. The Router looks up who asks within this time, and needs
/// nothing from the command after that.
const LONGEST_ANNOUNCEMENT: Duration = Duration::from_millis(1500);
// The operator protocol allows a single 64 KiB terminal frame for this request.
const MAX_BIND_REPLY_BYTES: u64 = 64 * 1024;
/// Rex's own address on this system when nobody chose another. Rex does not name it in a pane.
const DEFAULT_REX_SOCKET: &str = "Library/Application Support/rex/server.sock";
/// The variable in which each harness names its chat to the commands it runs.
const CHAT_VARIABLES: [(&str, &str); 4] = [
    ("ANTIGRAVITY_CONVERSATION_ID", "antigravity"),
    ("CLAUDE_CODE_SESSION_ID", "claude"),
    ("CODEX_THREAD_ID", "codex"),
    ("CURSOR_CONVERSATION_ID", "cursor"),
];

/// A chat and the Rex pane whose environment it runs in.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RexPaneOfChat {
    pub session_id: String,
    pub harness: &'static str,
    pub rex_server: String,
    pub rex_block: String,
}

impl RexPaneOfChat {
    /// Only one harness may identify the chat. Any explicit override must agree with it.
    pub fn from_environment(read: impl Fn(&str) -> Option<OsString>) -> Option<Self> {
        let present = |name: &str| {
            read(name)
                .and_then(|value| value.into_string().ok())
                .filter(|value| !value.trim().is_empty())
        };
        let rex_block = present("REX_BLOCK")?;
        let mut chats = CHAT_VARIABLES
            .iter()
            .filter_map(|(variable, harness)| Some((present(variable)?, *harness)));
        let (session_id, harness) = chats.next()?;
        if chats.next().is_some()
            || read("SWITCHBOARD_SESSION_ID").is_some_and(|id| id != session_id.as_str())
        {
            return None;
        }
        let rex_server = present("REX_SERVER").or_else(|| {
            let socket = Path::new(&present("HOME")?).join(DEFAULT_REX_SOCKET);
            Some(format!("unix://{}", percent_encoded(socket.to_str()?)))
        })?;
        Some(Self {
            session_id,
            harness,
            rex_server,
            rex_block,
        })
    }

    /// Says it to the Router below `router_root` and answers nothing: the command that calls
    /// this has done its work, and a Router that is absent, old or slow is not its concern.
    pub async fn announce(&self, router_root: &Path, clock: &dyn RuntimeClock) {
        let _bound = self.try_bind(router_root, clock).await;
    }

    /// Only the Host's success for this exact pane suppresses a later attempt.
    pub(crate) async fn try_bind(&self, router_root: &Path, clock: &dyn RuntimeClock) -> bool {
        let request = serde_json::json!({
            "protocol_version": 1,
            "request": {"bind_rex_surface": {
                "session_id": self.session_id,
                "harness": self.harness,
                "rex_server": self.rex_server,
                "rex_block": self.rex_block,
            }},
        });
        let said = timeout(clock, LONGEST_ANNOUNCEMENT, async {
            let mut router = UnixStream::connect(router_root.join("host.sock")).await?;
            router.write_all(format!("{request}\n").as_bytes()).await?;
            router.shutdown().await?;
            let mut bytes = Vec::new();
            let count = router
                .take(MAX_BIND_REPLY_BYTES + 1)
                .read_to_end(&mut bytes)
                .await?;
            if count as u64 > MAX_BIND_REPLY_BYTES {
                return Ok::<_, std::io::Error>(false);
            }
            let Ok(reply) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                return Ok(false);
            };
            Ok(
                reply.get("protocol_version") == request.get("protocol_version")
                    && reply
                        .pointer("/frame/frame")
                        .and_then(serde_json::Value::as_str)
                        == Some("terminal")
                    && reply.pointer("/frame/payload/request") == request.get("request")
                    && reply
                        .pointer("/frame/payload/classification")
                        .and_then(serde_json::Value::as_str)
                        == Some("succeeded"),
            )
        });
        matches!(said.await, Ok(Ok(true)))
    }
}

fn percent_encoded(path: &str) -> String {
    path.bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'.' | b'_' | b'~' => {
                char::from(byte).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

#[cfg(test)]
#[path = "rex_pane_announcement_test.rs"]
mod tests;
