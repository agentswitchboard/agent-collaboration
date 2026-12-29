//! Only structured provider fields can identify an action.
use super::{AcpKind, FileLocation, PATH_CAP, SHORT_FIELD_CAP, ToolAction, Value, bounded_head};
use switchboard_session_payloads::{LineRange, SearchOver};

pub(super) fn field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| value.get(key)?.as_str().filter(|s| !s.trim().is_empty()))
}
fn reported_range(input: &Value) -> Option<LineRange> {
    let positive = |keys: &[&str]| {
        keys.iter().find_map(|key| {
            u32::try_from(input.get(key)?.as_u64()?)
                .ok()
                .filter(|n| *n > 0)
        })
    };
    let first = positive(&["offset", "start_line"])?;
    let count = positive(&["limit", "line_count"])
        .or_else(|| positive(&["end_line"])?.checked_sub(first)?.checked_add(1))?;
    LineRange::new(first, count).ok()
}
#[derive(Clone, Debug, Default)]
pub(super) struct StructuredInput {
    path: Option<String>,
    lines: Option<LineRange>,
    query: Option<String>,
    glob: bool,
    url: Option<String>,
    description: Option<String>,
    agent: bool,
    child: Option<workspace_ids::SessionRef>,
}
impl StructuredInput {
    pub(super) fn keep(input: &Value) -> Self {
        let keep =
            |keys: &[&str], cap| field(input, keys).map(|s| bounded_head(s, cap).text().to_owned());
        let child = ["child", "child_session", "child_session_id"]
            .iter()
            .find_map(|k| serde::Deserialize::deserialize(input.get(*k)?).ok())
            .or_else(|| {
                Some(workspace_ids::SessionRef {
                    machine_id: field(input, &["child_machine_id", "machine_id"])?
                        .parse()
                        .ok()?,
                    session_id: field(input, &["child_session_id"])?.parse().ok()?,
                })
            });
        Self {
            path: keep(&["file_path", "path", "target_file"], PATH_CAP),
            lines: reported_range(input),
            query: keep(&["query", "pattern", "glob"], SHORT_FIELD_CAP),
            glob: field(input, &["glob"]).is_some() && field(input, &["pattern"]).is_none(),
            url: keep(&["url", "uri"], PATH_CAP),
            description: keep(&["description", "prompt"], SHORT_FIELD_CAP),
            agent: child.is_some()
                || field(input, &["subagent_type", "child_session_id"]).is_some(),
            child,
        }
    }
    #[cfg(test)]
    pub(super) fn retained_bytes(&self) -> usize {
        [&self.path, &self.query, &self.url, &self.description]
            .into_iter()
            .flatten()
            .map(String::len)
            .sum::<usize>()
            + self.child.as_ref().map_or(0, |c| {
                c.machine_id.as_str().len() + c.session_id.as_str().len()
            })
    }
    pub(super) fn action(
        &self,
        kind: AcpKind,
        name: &str,
        locations: &[FileLocation],
    ) -> Option<ToolAction> {
        let name = name.to_ascii_lowercase();
        if self.agent || matches!(name.as_str(), "agent" | "task" | "subagent") {
            return Some(ToolAction::SubAgent {
                description: self.description.clone(),
                child: self.child.clone(),
            });
        }
        match kind {
            AcpKind::Read => Some(ToolAction::FileRead {
                path: self
                    .path
                    .clone()
                    .or_else(|| {
                        locations
                            .first()
                            .map(|location| location.path.text().to_owned())
                    })
                    .filter(|path| !path.trim().is_empty())?,
                lines: self.lines,
            }),
            AcpKind::Search => Some(ToolAction::Search {
                query: self.query.clone()?,
                over: if name.contains("web") || self.url.is_some() {
                    SearchOver::Web
                } else if self.glob
                    || ["glob", "find", "file"]
                        .iter()
                        .any(|key| name.contains(*key))
                {
                    SearchOver::FileNames
                } else {
                    SearchOver::FileContents
                },
            }),
            AcpKind::Fetch => Some(ToolAction::Fetch {
                url: self.url.clone()?,
            }),
            _ => None,
        }
    }
}
