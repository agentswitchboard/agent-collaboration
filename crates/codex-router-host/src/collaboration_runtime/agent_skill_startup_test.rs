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

/// The names in the text are the ones under which a program sees the Router's servers: in a
/// session that the Router started, and with `agent-` before it in a chat that a person opened.
#[test]
fn the_skill_names_the_servers_that_the_router_serves() {
    use collaboration_protocol::McpEndpoint;
    let texts = switchboard_agent_skill::SKILLS
        .iter()
        .flat_map(|skill| skill.files)
        .map(|file| file.text);
    let all = texts.collect::<Vec<_>>().join("\n");
    let table: Vec<_> = all
        .lines()
        .filter(|line| line.starts_with('|') && line.contains("`/mcp/"))
        .collect();
    assert_eq!(table.len(), McpEndpoint::ALL.len(), "one line for each");
    for endpoint in McpEndpoint::ALL {
        let served = crate::provider_mcp_servers::harness_server_name(endpoint);
        let path = format!("`{}`", endpoint.path());
        let line = table.iter().find(|line| line.contains(&path));
        let names: Vec<_> = line
            .expect("a line for this server")
            .split('`')
            .filter(|word| word.contains("router-"))
            .collect();
        assert!(!names.is_empty());
        for name in names {
            assert_eq!(name.trim_start_matches("agent-"), served);
        }
    }
    // Nowhere else is a server named that is not one of them.
    for name in all.split(|letter: char| !letter.is_ascii_lowercase() && letter != '-') {
        let ends = ["session", "coordination", "workspace"];
        if let Some(rest) = name.strip_prefix("agent-router-") {
            assert!(ends.contains(&rest), "{name}");
        }
    }
}
