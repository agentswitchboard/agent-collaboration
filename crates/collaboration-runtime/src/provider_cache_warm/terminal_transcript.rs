//! Inspect only the latest substantive activity in a terminal Claude transcript.
use serde::Deserialize;
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::Path,
};

const TAIL_BYTES: u64 = 32 * 1024;

#[derive(Deserialize)]
struct Activity<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    subtype: Option<&'a str>,
    tag: Option<&'a str>,
}

pub async fn last_activity_was_idle_compaction(
    projects: Option<std::path::PathBuf>,
    session: String,
) -> bool {
    let Some(projects) = projects else {
        return false;
    };
    tokio::task::spawn_blocking(move || read_latest_activity(&projects, &session))
        .await
        .unwrap_or(false)
}

fn read_latest_activity(projects: &Path, session: &str) -> bool {
    if session.is_empty() || session.contains(['/', '\\']) || session.contains("..") {
        return false;
    }
    let Ok(entries) = fs::read_dir(projects) else {
        return false;
    };
    let name = format!("{session}.jsonl");
    for project in entries.flatten() {
        if !project.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let path = project.path().join(&name);
        if !path
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_file())
        {
            continue;
        }
        return transcript_ends_in_compaction(&path).unwrap_or(false);
    }
    false
}

fn transcript_ends_in_compaction(path: &Path) -> std::io::Result<bool> {
    let mut file = File::open(path)?;
    let offset = file.metadata()?.len().saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut bytes)?;
    let mut lines = bytes.split(|byte| *byte == b'\n');
    if offset > 0 {
        lines.next();
    }
    for line in lines.rev() {
        let Ok(activity) = serde_json::from_slice::<Activity<'_>>(line) else {
            continue;
        };
        if activity.kind == "assistant" {
            return Ok(false);
        }
        if activity.kind == "system"
            && (activity.subtype == Some("compact_boundary")
                || activity.tag == Some("compacted_while_away"))
        {
            return Ok(true);
        }
    }
    Ok(false)
}
