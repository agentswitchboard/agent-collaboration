//! The paging and scope options the list commands share, turned into Central's own values.
use clap::{Args, ValueEnum};
use collaboration_client::protocol::workspace_list_tools::{
    AreaId, ChangePosition, ListCursor, ListOrder, PageLimit, PostScope,
};
use collaboration_client::protocol::workspace_tools::ThreadId;

/// The end a list starts from.
#[derive(Clone, Copy, ValueEnum)]
enum PageOrder {
    NewestFirst,
    OldestFirst,
}

/// `--order`, `--position` and `--limit`: Central's list cursor and page limit.
#[derive(Args)]
pub(crate) struct ListPageArguments {
    /// The end to start from.
    #[arg(long, value_enum, default_value = "newest-first")]
    order: PageOrder,
    /// Continue past this change position, as the previous page's next cursor gave it.
    #[arg(long, value_parser = parse_position)]
    position: Option<ChangePosition>,
    /// The most items on one page.
    #[arg(long, value_parser = parse_limit)]
    limit: PageLimit,
}

impl ListPageArguments {
    pub(crate) fn cursor(&self) -> ListCursor {
        let start = ListCursor::start(match self.order {
            PageOrder::NewestFirst => ListOrder::NewestFirst,
            PageOrder::OldestFirst => ListOrder::OldestFirst,
        });
        self.position
            .map_or(start, |position| start.continue_past(position))
    }

    pub(crate) const fn limit(&self) -> PageLimit {
        self.limit
    }
}

/// `--area-id` or `--thread-id`, or neither for the whole workspace. `--project-id` is kept
/// only to refuse it by name.
#[derive(Args)]
pub(crate) struct PostScopeArguments {
    #[arg(long, conflicts_with = "thread_id")]
    area_id: Option<AreaId>,
    #[arg(long)]
    thread_id: Option<ThreadId>,
    #[arg(long, hide = true)]
    project_id: Option<String>,
}

/// The `--project-id` refusal: threads belong to areas, so a project's posts are not one query.
pub(crate) const PROJECT_SCOPE_REMOVED: &str = "--project-id is no longer accepted: threads belong to areas, so a project's posts are not one query. List the threads that reference the project's deliverables, then list each thread's posts with --thread-id.";

impl PostScopeArguments {
    /// The scope, or `None` when the removed project scope was given.
    pub(crate) fn scope(self) -> Option<PostScope> {
        if self.project_id.is_some() {
            return None;
        }
        Some(match (self.area_id, self.thread_id) {
            (Some(area_id), _) => PostScope::Area { area_id },
            (None, Some(thread_id)) => PostScope::Thread { thread_id },
            (None, None) => PostScope::Workspace,
        })
    }
}

fn parse_position(value: &str) -> Result<ChangePosition, String> {
    let number = value.parse::<u64>().map_err(|error| error.to_string())?;
    ChangePosition::try_from(number).map_err(|error| error.to_string())
}

fn parse_limit(value: &str) -> Result<PageLimit, String> {
    let number = value.parse::<u16>().map_err(|error| error.to_string())?;
    PageLimit::try_from(number).map_err(|error| error.to_string())
}
