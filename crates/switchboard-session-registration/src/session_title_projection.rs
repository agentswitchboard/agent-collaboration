//! The Router's half of a session's ordered title projection to Central
//! (`sessions/DEL-22`, R57).
//!
//! The Router holds, per session and attachment, the newest title it knows
//! and the number of the next update. Every update it sends carries a fresh
//! number. Central stores an update only when its number is past the stored
//! one, and otherwise answers the stored number:
//!
//! - when the rejected update is still the newest title the Router knows (a
//!   restarted Router counting from 1 again), the Router sends it again,
//!   numbered past Central's;
//! - when a newer title has superseded it, the rejected update is discarded
//!   and never resent with a bumped number, so an older title can never
//!   replace a newer one.
//!
//! A registration's title is stored at 0, so the first update is numbered 1.
//! A session reattached to another Router starts a new projection there, and
//! Central's reset of the stored number lets that Router start at 1 too.

use fleet_identity_protocol::{
    AttachmentGeneration, SessionTitle, TitleSequence, UpdateSessionTitle, UpdateSessionTitleReply,
};
use workspace_ids::CentralSessionId;

/// One session's title projection on this Router, for one attachment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionTitleProjection {
    session_id: CentralSessionId,
    attachment_generation: AttachmentGeneration,
    newest: Option<NewestTitle>,
    next_seq: TitleSequence,
    standing: ProjectionStanding,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct NewestTitle {
    version: LocalTitleVersion,
    title: SessionTitle,
}

/// How many titles this Router has observed for the session; orders local
/// observations independently of Central's numbering.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct LocalTitleVersion(u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProjectionStanding {
    Projecting,
    Stopped(TitleProjectionStop),
}

/// Why Central will accept no more titles for this attachment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TitleProjectionStop {
    /// The session moved to another attachment.
    AttachmentSuperseded,
    /// The session or its enrollment ended.
    SessionEnded,
    /// Central has no such session on this machine.
    NoSuchSession,
    /// The title sequence reached its largest number.
    SequenceExhausted,
}

/// One update to send to Central, with the local observation it carries.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingTitleUpdate {
    version: LocalTitleVersion,
    request: UpdateSessionTitle,
}

impl PendingTitleUpdate {
    #[must_use]
    pub fn request(&self) -> &UpdateSessionTitle {
        &self.request
    }
}

/// What a Central reply means for one sent update.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TitleUpdateSettlement {
    /// Central stored the update.
    Applied,
    /// Central held a later number; the update is still the newest title, so
    /// send this one, numbered past Central's.
    Reissue(PendingTitleUpdate),
    /// A newer title superseded the update; it is dropped, not resent.
    Superseded,
    /// No more titles will be accepted for this attachment.
    Stopped(TitleProjectionStop),
}

impl SessionTitleProjection {
    /// A projection for a session registered with `registered_title` (stored
    /// by Central at number 0) on `attachment_generation`.
    #[must_use]
    pub fn after_registration(
        session_id: CentralSessionId,
        attachment_generation: AttachmentGeneration,
        registered_title: Option<SessionTitle>,
    ) -> Self {
        Self {
            session_id,
            attachment_generation,
            newest: registered_title.map(|title| NewestTitle {
                version: LocalTitleVersion(0),
                title,
            }),
            next_seq: TitleSequence::ZERO.next().unwrap_or(TitleSequence::ZERO),
            standing: ProjectionStanding::Projecting,
        }
    }

    /// The Router learned the session's title. Returns the update to send, or
    /// none when the title is unchanged or the projection has stopped.
    pub fn observe(&mut self, title: SessionTitle) -> Option<PendingTitleUpdate> {
        if self.standing != ProjectionStanding::Projecting
            || self
                .newest
                .as_ref()
                .is_some_and(|newest| newest.title == title)
        {
            return None;
        }
        let version = LocalTitleVersion(
            self.newest
                .as_ref()
                .map_or(1, |newest| newest.version.0.saturating_add(1)),
        );
        self.newest = Some(NewestTitle { version, title });
        self.numbered(version)
    }

    /// Numbers the newest title again, for a title Central was never seen to
    /// store whose update was discarded. None when there is no title or the
    /// projection has stopped.
    pub fn renumber_newest(&mut self) -> Option<PendingTitleUpdate> {
        if self.standing != ProjectionStanding::Projecting {
            return None;
        }
        let version = self.newest.as_ref()?.version;
        self.numbered(version)
    }

    /// Settle one sent update with Central's reply.
    pub fn settle(
        &mut self,
        sent: &PendingTitleUpdate,
        reply: &UpdateSessionTitleReply,
    ) -> TitleUpdateSettlement {
        match reply {
            UpdateSessionTitleReply::Applied { .. } => TitleUpdateSettlement::Applied,
            UpdateSessionTitleReply::StaleTitleSeq { current_title_seq } => {
                // Every later number this Router sends must be past Central's,
                // whether or not this update is resent.
                if let Some(after) = current_title_seq.next() {
                    self.next_seq = self.next_seq.max(after);
                } else {
                    return self.stop(TitleProjectionStop::SequenceExhausted);
                }
                let still_newest = self
                    .newest
                    .as_ref()
                    .is_some_and(|newest| newest.version == sent.version);
                if !still_newest || self.standing != ProjectionStanding::Projecting {
                    return TitleUpdateSettlement::Superseded;
                }
                match self.numbered(sent.version) {
                    Some(reissue) => TitleUpdateSettlement::Reissue(reissue),
                    None => self.stopped_settlement(),
                }
            }
            UpdateSessionTitleReply::AttachmentSuperseded {} => {
                self.stop(TitleProjectionStop::AttachmentSuperseded)
            }
            UpdateSessionTitleReply::SessionEnded {} => {
                self.stop(TitleProjectionStop::SessionEnded)
            }
            UpdateSessionTitleReply::NoSuchSession {} => {
                self.stop(TitleProjectionStop::NoSuchSession)
            }
        }
    }

    /// The newest title this Router knows.
    #[must_use]
    pub fn newest_title(&self) -> Option<&SessionTitle> {
        self.newest.as_ref().map(|newest| &newest.title)
    }

    /// Number the newest title for sending, when it is `version`.
    fn numbered(&mut self, version: LocalTitleVersion) -> Option<PendingTitleUpdate> {
        let newest = self
            .newest
            .as_ref()
            .filter(|newest| newest.version == version)?;
        let title_seq = self.next_seq;
        let request = UpdateSessionTitle {
            session_id: self.session_id.clone(),
            attachment_generation: self.attachment_generation,
            title_seq,
            title: newest.title.clone(),
            working_folder: None,
            summary: None,
        };
        match title_seq.next() {
            Some(after) => self.next_seq = after,
            None => {
                self.standing = ProjectionStanding::Stopped(TitleProjectionStop::SequenceExhausted)
            }
        }
        Some(PendingTitleUpdate { version, request })
    }

    fn stop(&mut self, why: TitleProjectionStop) -> TitleUpdateSettlement {
        self.standing = ProjectionStanding::Stopped(why);
        TitleUpdateSettlement::Stopped(why)
    }

    fn stopped_settlement(&self) -> TitleUpdateSettlement {
        match self.standing {
            ProjectionStanding::Stopped(why) => TitleUpdateSettlement::Stopped(why),
            ProjectionStanding::Projecting => TitleUpdateSettlement::Superseded,
        }
    }
}

#[cfg(test)]
#[path = "session_title_projection_test.rs"]
mod tests;
