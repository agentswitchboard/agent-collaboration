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
const LONGEST_ANNOUNCEMENT: Duration = Duration::from_millis(150);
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
    /// Nothing outside Rex, and nothing when the chat is not certain: under two harnesses at
    /// once, or with a session that somebody set by hand.
    pub fn from_environment(read: impl Fn(&str) -> Option<OsString>) -> Option<Self> {
        let present = |name: &str| {
            read(name)
                .and_then(|value| value.into_string().ok())
                .filter(|value| !value.trim().is_empty())
        };
        let rex_block = present("REX_BLOCK")?;
        if present("SWITCHBOARD_SESSION_ID").is_some() {
            return None;
        }
        let mut chats = CHAT_VARIABLES
            .iter()
            .filter_map(|(variable, harness)| Some((present(variable)?, *harness)));
        let (session_id, harness) = chats.next()?;
        if chats.next().is_some() {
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
            router.read_to_end(&mut Vec::new()).await
        });
        let _unheard = said.await;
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
