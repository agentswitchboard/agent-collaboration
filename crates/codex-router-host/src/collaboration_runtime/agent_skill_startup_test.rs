use super::*;

/// The folder that this home has only for Cursor. No other program was used in it.
#[tokio::test]
async fn the_start_of_the_host_brings_the_skills_and_an_off_holds() {
    let folder = tempfile::tempdir().unwrap();
    let (home, root) = (folder.path().join("home"), folder.path().join("root"));
    for path in [&home.join(".cursor"), &root] {
        std::fs::create_dir_all(path).unwrap();
    }
    let skills = AgentSkills::new(home.clone(), root);
    start(skills.clone()).await.unwrap();
    let states = |skills: &AgentSkills| {
        let reports = skills.status().into_iter();
        reports.map(|report| report.state).collect::<Vec<_>>()
    };
    let not_used = SkillState::NotUsed;
    let expected = [&not_used, &not_used, &not_used, &SkillState::Current];
    assert!(states(&skills).iter().eq(expected));
    assert!(!home.join(".claude").exists());

    skills.remove().unwrap();
    start(skills.clone()).await.unwrap();
    assert_eq!(states(&skills).last(), Some(&SkillState::Missing));
}

/// Everything that is logged at level information and above.
#[derive(Clone, Default)]
struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, line: &[u8]) -> std::io::Result<usize> {
        let log = self.0.lock();
        log.unwrap_or_else(std::sync::PoisonError::into_inner)
            .write(line)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A skill that stays old is not silent, whoever it belongs to.
#[test]
fn the_start_says_which_skill_it_leaves_as_it_is_and_why() {
    let report = |state, name: &str| SkillReport {
        program: switchboard_agent_skill::AgentProgram::Codex,
        skill: "agent-collaboration",
        path: std::path::Path::new("/home").join(name),
        state,
    };
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        tell(&Ok(vec![
            report(SkillState::Current, "current"),
            report(SkillState::PersonsOwn, "theirs"),
            report(SkillState::NotUsable("disk full".to_owned()), "stuck"),
        ]));
    });
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    let [theirs, stuck] = log.lines().collect::<Vec<_>>()[..] else {
        panic!("one line for each that stays: {log}");
    };
    for (line, words) in [
        (theirs, ["INFO", "Codex", "/home/theirs"]),
        (stuck, ["WARN", "/home/stuck", "disk full"]),
    ] {
        assert!(words.iter().all(|word| line.contains(word)), "{line}");
    }
}

/// A session that the Router started sees the servers under their own names, a chat that a
/// person opened under the same with `agent-` before it. The text has both, and no other.
#[test]
fn the_skill_names_the_servers_that_the_router_serves() {
    use collaboration_protocol::McpEndpoint;
    use std::collections::BTreeSet;
    let texts = switchboard_agent_skill::SKILLS
        .iter()
        .flat_map(|skill| skill.files)
        .map(|file| file.text);
    let all = texts.collect::<Vec<_>>().join("\n");
    let mut served = BTreeSet::new();
    for endpoint in McpEndpoint::ALL {
        if endpoint == McpEndpoint::Connectors {
            // Connector relay belongs to an enrolled Mac. The installed user skill
            // must never direct a personal chat to this managed-only path.
            assert!(!all.contains(endpoint.path()));
            continue;
        }
        let name = crate::provider_mcp_servers::harness_server_name(endpoint);
        let path = format!("`{}`", endpoint.path());
        let lines: Vec<_> = all
            .lines()
            .filter(|line| line.starts_with('|') && line.contains(&path))
            .collect();
        let [line] = lines.as_slice() else {
            panic!("one line of the table for {path}: {lines:?}");
        };
        assert!(line.contains(&format!("`agent-{name}`")), "{line}");
        served.extend([name.to_owned(), format!("agent-{name}")]);
    }
    let named: BTreeSet<_> = all
        .split(|sign: char| !sign.is_ascii_alphanumeric() && sign != '-')
        .map(|word| word.trim_end_matches('-'))
        .filter(|word| word.starts_with("router-") || word.starts_with("agent-router-"))
        .map(str::to_owned)
        .collect();
    assert_eq!(named, served);
}
