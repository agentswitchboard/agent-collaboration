//! The Mac's read half of a simulated socket: a test can reset it, observe one
//! read turn, discard one matching read, replay bytes into it, or close it so
//! the Mac reads nothing at all until it is opened again.

use std::{
    collections::VecDeque,
    future::Future,
    io,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};

use tokio::{
    io::{AsyncRead, ReadBuf},
    sync::oneshot,
};

type ReadBytesSender = oneshot::Sender<Vec<u8>>;
type DriverReadReport = (ReadBytesSender, Vec<u8>);

#[derive(Clone, Default)]
pub(super) struct ReadProbe {
    report: Arc<Mutex<Option<ReadBytesSender>>>,
    discard: Arc<Mutex<Option<DiscardedRead>>>,
    replay: Arc<Mutex<DeferredRead>>,
    gate: Arc<Mutex<ReadGate>>,
}

/// While closed, the reader never polls its socket: every byte, whole frames
/// and parts of frames alike, stays in the simulated TCP stream.
#[derive(Default)]
struct ReadGate {
    closed: bool,
    waiting: Option<Waker>,
}

struct DiscardedRead {
    matches: fn(&[u8]) -> bool,
    report: ReadBytesSender,
}

#[derive(Default)]
struct DeferredRead {
    bytes: VecDeque<u8>,
    waker: Option<Waker>,
}

impl ReadProbe {
    pub(super) fn observe_next_read_turn(&self) -> oneshot::Receiver<Vec<u8>> {
        let (report, observed) = oneshot::channel();
        assert!(self.report.lock().unwrap().replace(report).is_none());
        observed
    }

    pub(super) fn discard_next_read(&self) -> oneshot::Receiver<Vec<u8>> {
        self.discard_matching_read(|_| true)
    }

    pub(super) fn discard_matching_read(
        &self,
        matches: fn(&[u8]) -> bool,
    ) -> oneshot::Receiver<Vec<u8>> {
        let (report, observed) = oneshot::channel();
        assert!(
            self.discard
                .lock()
                .unwrap()
                .replace(DiscardedRead { matches, report })
                .is_none()
        );
        observed
    }

    /// Holds everything Central sends on the live socket from now on, however
    /// the stream is cut into reads, until [`Self::open_reads`].
    pub(super) fn close_reads(&self) {
        let mut gate = self.gate.lock().unwrap();
        assert!(!gate.closed, "the reader is already closed");
        gate.closed = true;
    }

    pub(super) fn open_reads(&self) {
        let waiting = {
            let mut gate = self.gate.lock().unwrap();
            assert!(gate.closed, "the reader is not closed");
            gate.closed = false;
            gate.waiting.take()
        };
        if let Some(waker) = waiting {
            waker.wake();
        }
    }

    pub(super) fn replay_read(&self, bytes: Vec<u8>) {
        let mut replay = self.replay.lock().unwrap();
        assert!(replay.bytes.is_empty());
        replay.bytes.extend(bytes);
        if let Some(waker) = replay.waker.take() {
            waker.wake();
        }
    }
}

pub(super) struct ResettableRead<Reader> {
    pub(super) reader: Reader,
    pub(super) reset: oneshot::Receiver<()>,
    pub(super) read_probe: ReadProbe,
    pub(super) read_to_report: Option<DriverReadReport>,
}

impl<Reader> ResettableRead<Reader> {
    fn note_read(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            let report = self.read_probe.report.lock().unwrap().take();
            if let Some(report) = report {
                self.read_to_report = Some((report, bytes.to_vec()));
            }
        }
    }
}

impl<Reader: AsyncRead + Unpin> AsyncRead for ResettableRead<Reader> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if Pin::new(&mut self.reset).poll(context).is_ready() {
            return Poll::Ready(Err(io::ErrorKind::ConnectionReset.into()));
        }
        {
            let mut gate = self.read_probe.gate.lock().unwrap();
            if gate.closed {
                gate.waiting = Some(context.waker().clone());
                return Poll::Pending;
            }
        }
        // Report the previous bytes when the driver re-enters the read
        // stream, rather than while it is still decoding the reply.
        if let Some((report, bytes)) = self.read_to_report.take() {
            let _ = report.send(bytes);
        }
        let before = buffer.filled().len();
        let replayed = {
            let mut replay = self.read_probe.replay.lock().unwrap();
            if !replay.bytes.is_empty() {
                let length = replay.bytes.len().min(buffer.remaining());
                buffer.put_slice(replay.bytes.make_contiguous().get(..length).unwrap());
                replay.bytes.drain(..length);
                true
            } else {
                replay.waker = Some(context.waker().clone());
                false
            }
        };
        if replayed {
            self.note_read(buffer.filled().get(before..).unwrap());
            return Poll::Ready(Ok(()));
        }
        let discard_armed = self.read_probe.discard.lock().unwrap().is_some();
        if discard_armed {
            let mut bytes = [0; 4096];
            let capacity = bytes.len().min(buffer.remaining());
            let mut held = ReadBuf::new(bytes.get_mut(..capacity).unwrap());
            let read = Pin::new(&mut self.reader).poll_read(context, &mut held);
            if matches!(read, Poll::Ready(Ok(()))) && !held.filled().is_empty() {
                let discarded = {
                    let mut discard = self.read_probe.discard.lock().unwrap();
                    if discard
                        .as_ref()
                        .is_some_and(|watch| (watch.matches)(held.filled()))
                    {
                        discard.take()
                    } else {
                        None
                    }
                };
                if let Some(discarded) = discarded {
                    discarded.report.send(held.filled().to_vec()).unwrap();
                    context.waker().wake_by_ref();
                    return Poll::Pending;
                }
                buffer.put_slice(held.filled());
                self.note_read(held.filled());
            }
            return read;
        }
        let read = Pin::new(&mut self.reader).poll_read(context, buffer);
        if let Poll::Ready(Ok(())) = read
            && let Some(bytes) = buffer.filled().get(before..)
        {
            self.note_read(bytes);
        }
        read
    }
}
