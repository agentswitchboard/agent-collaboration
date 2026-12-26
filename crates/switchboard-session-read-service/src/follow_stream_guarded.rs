//! A follow's frames as prepared replies: each is handed over through the barrier of the
//! authority the follow was admitted under, and refused in place by a refused end frame at its
//! own ordinal, after which the server stops reading.

use std::sync::Arc;

use switchboard_session_calls::{FollowEnd, FollowFrame, FrameOrdinal};
use switchboard_session_ports::{GuardedFollowFrames, GuardedReply};

use super::ReadFollow;
use crate::gate_barrier::GateBarrier;

fn ordinal_of(frame: &FollowFrame) -> FrameOrdinal {
    match frame {
        FollowFrame::Event { ordinal, .. }
        | FollowFrame::Baseline { ordinal, .. }
        | FollowFrame::OpenText { ordinal, .. }
        | FollowFrame::TextAddition { ordinal, .. }
        | FollowFrame::WaitingListChanged { ordinal }
        | FollowFrame::End { ordinal, .. } => *ordinal,
    }
}

impl GuardedFollowFrames for ReadFollow {
    fn next_guarded_frame(
        &mut self,
    ) -> impl Future<Output = Option<GuardedReply<FollowFrame>>> + Send {
        Box::pin(async move {
            let frame = self.next().await?;
            Some(match &self.release {
                Some(release) => {
                    let refusal = FollowFrame::End {
                        ordinal: ordinal_of(&frame),
                        end: FollowEnd::Refused,
                    };
                    let barrier =
                        GateBarrier::new(Arc::clone(&release.gate), release.fence.clone());
                    GuardedReply::fenced(frame, Arc::new(barrier), refusal)
                }
                // A follow that ended before its caller was authorized says nothing.
                None => GuardedReply::unfenced(frame),
            })
        })
    }
}
