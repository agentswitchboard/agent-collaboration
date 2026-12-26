//! One Git command in its own process group. Cancelling stops the group, with every
//! helper that Git started.
use crate::PluginError;
use std::{future::Future, process::ExitStatus};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
};
use tokio_util::sync::CancellationToken;

pub(crate) struct GitProcess {
    pub(crate) child: Child,
    group: Option<rustix::process::Pid>,
}

impl GitProcess {
    pub(crate) fn start(mut command: Command) -> Result<Self, PluginError> {
        let child = command
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| PluginError::SourceUnreadable("Git could not be started"))?;
        let group = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(rustix::process::Pid::from_raw);
        Ok(Self { child, group })
    }

    /// Exchange data with the process, then wait for its end. The caller took the pipes
    /// that `exchange` uses. An error or a cancellation ends the process first.
    pub(crate) async fn finish<T>(
        mut self,
        cancel: &CancellationToken,
        exchange: impl Future<Output = Result<T, PluginError>>,
    ) -> Result<(ExitStatus, T), PluginError> {
        let ended = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(PluginError::Cancelled),
            ended = async {
                let value = exchange.await?;
                Ok((self.child.wait().await?, value))
            } => ended,
        };
        if ended.is_err() {
            self.stop_group();
            self.child.wait().await?;
        }
        self.group = None;
        ended
    }

    fn stop_group(&self) {
        if let Some(group) = self.group {
            // The group may have ended by itself.
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
    }
}

impl Drop for GitProcess {
    fn drop(&mut self) {
        self.stop_group();
    }
}

/// Read to the end but keep only the start, so a talkative process is never blocked.
pub(crate) async fn read_start(
    mut pipe: impl AsyncRead + Unpin,
    keep: usize,
) -> Result<Vec<u8>, PluginError> {
    let mut kept = Vec::new();
    let mut chunk = vec![0; 8 * 1024];
    loop {
        let count = pipe.read(&mut chunk).await?;
        if count == 0 {
            return Ok(kept);
        }
        let room = keep.saturating_sub(kept.len());
        kept.extend(chunk.iter().take(count.min(room)));
    }
}
