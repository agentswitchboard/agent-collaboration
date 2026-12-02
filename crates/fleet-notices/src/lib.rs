//! Recipient routing, notice windows and plans for Central.
#![forbid(unsafe_code)]

mod cadence_request;
mod due_windows;
mod notice_actor;
mod notice_mailbox;
mod notice_recipients;
mod recipient_cadence;
mod window_finish;
mod window_firing;
mod window_items;
mod window_rows;
mod window_statements;
mod workspace_notice_plan;

pub use cadence_request::plan_notice_cadence_held;
pub use due_windows::due_notice_windows;
pub use notice_mailbox::{NoticeCancellation, NoticeMailbox};
pub use window_finish::{NoticeWindowFinish, WindowFinishEvent, notice_window_finish_store};
pub use window_firing::{
    DueWindowPlan, NOTICE_WINDOW_KIND, NOTICE_WINDOW_RETIREMENT, notice_window_subject,
    plan_due_window_held,
};
pub use workspace_notice_plan::{WorkspaceNoticePlan, plan_workspace_notices_held};
