//! Register the negotiated vocabulary before routing the socket.
use super::{
    Arc, CancellationToken, LinkFrame, LinkState, MacVocabulary, MachineLinkSession, Runtime,
    StreamExt, ValidatedMachineConnection, WebSocket, close_code, close_link,
    dispatch_machine_frames, link_reader, mpsc, send_authority_close,
};
pub(super) async fn serve_link(
    mut socket: WebSocket,
    state: Arc<LinkState>,
    runtime: Arc<Runtime>,
    connection: ValidatedMachineConnection,
    welcome: LinkFrame,
    vocabulary: MacVocabulary,
) {
    // Keep Welcome queued locally until its safety attempt finishes, so observing it is a barrier.
    if let Err(failure) = runtime.recompute_alarm().await {
        tracing::warn!(failure = ?failure, "post_welcome_alarm_recompute_failed");
    }
    let registration = runtime
        .register_active_machine(&connection.attachment(), || {
            state
                .host
                .push_registry
                .register_with_vocabulary(&connection, vocabulary)
        })
        .await;
    let registration = match registration {
        Ok(Ok(registration)) => registration,
        Ok(Err(cause)) => {
            send_authority_close(&mut socket, state.host.link_clock(), cause).await;
            return;
        }
        Err(_) => {
            close_link(
                &mut socket,
                &state.stop,
                close_code::ERROR,
                "central unavailable",
            );
            return;
        }
    };
    let (writer, reader) = socket.split();
    let (tx, rx) = mpsc::channel(link_reader::MAX_DEFERRED_FRAMES);
    let replies = registration.outbound_calls.reply_inbox();
    let read = link_reader::read_machine_frames(reader, tx, replies, state.host.link_clock());
    let read_closed = CancellationToken::new();
    let reads = link_reader::MachineReads {
        incoming: rx,
        closed: read_closed.clone(),
    };
    let dispatch = Box::pin(dispatch_machine_frames(
        writer,
        reads,
        &state,
        runtime,
        MachineLinkSession {
            connection,
            welcome,
            vocabulary,
            registration,
        },
    ));
    link_reader::drain_on_close(read, dispatch, read_closed).await;
}
