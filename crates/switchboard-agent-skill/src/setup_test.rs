use super::*;
use crate::{
    SkillFile,
    skill_folder::tests::{Stop, stopped_at, watched},
};
use hegel::{Hegel, Settings, TestCase, generators as gs};
use reach_test_support::ReachTracker;
use std::{cell::RefCell, collections::BTreeMap, fs, os::unix::fs::symlink};

const SKILL: &str = "agent-collaboration";
const HOMES: [(&str, &str); 4] = [
    (".claude", ".claude/skills"),
    (".codex", ".codex/skills"),
    (".gemini/antigravity-cli", ".gemini/config/skills"),
    (".cursor", ".cursor/skills"),
];

const fn file(path: &'static str, text: &'static str) -> SkillFile {
    SkillFile { path, text }
}

/// Three versions: a text changes, a reference goes and another comes.
const VERSIONS: [&[Skill]; 3] = [
    &[Skill {
        name: SKILL,
        files: &[file("SKILL.md", "one\n"), file("references/a.md", "a\n")],
    }],
    &[Skill {
        name: SKILL,
        files: &[file("SKILL.md", "two\n"), file("references/a.md", "a\n")],
    }],
    &[Skill {
        name: SKILL,
        files: &[
            file("SKILL.md", "three\n"),
            file("references/b.md", "b\n"),
            file("references/deep/c.md", "c\n"),
        ],
    }],
];

struct Mac {
    folder: tempfile::TempDir,
}

impl Mac {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("root")).unwrap();
        for (used, _) in HOMES {
            fs::create_dir_all(folder.path().join("home").join(used)).unwrap();
        }
        Self { folder }
    }

    fn skills(&self, skills: &'static [Skill]) -> AgentSkills {
        AgentSkills {
            skills,
            ..AgentSkills::new(
                self.folder.path().join("home"),
                self.folder.path().join("root"),
            )
        }
    }

    fn place(&self, program: usize) -> PathBuf {
        let (_, skills) = HOMES[program];
        self.folder.path().join("home").join(skills).join(SKILL)
    }
}

/// Everything below a path, links not followed. Empty where nothing is.
fn everything(path: &Path) -> BTreeMap<PathBuf, String> {
    let mut all = BTreeMap::new();
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return all;
    };
    if metadata.is_symlink() {
        let target = fs::read_link(path).unwrap();
        all.insert(path.to_owned(), format!("link to {}", target.display()));
    } else if metadata.is_dir() {
        all.insert(path.to_owned(), "folder".to_owned());
        for entry in fs::read_dir(path).unwrap() {
            all.extend(everything(&entry.unwrap().path()));
        }
    } else {
        all.insert(path.to_owned(), fs::read_to_string(path).unwrap());
    }
    all
}

fn as_wanted(place: &Path, skills: &[Skill]) -> bool {
    skill_folder::look(place).unwrap() == Found::Ours(skill_folder::wanted(&skills[0]))
}

/// What a person can do in the folder of the skill. `true` when it is theirs after that.
fn person_writes(case: &TestCase, place: &Path, reach: &mut ReachTracker) -> Option<bool> {
    let write = |name: &str, text: &str| {
        fs::create_dir_all(place).unwrap();
        fs::write(place.join(name), text).unwrap();
    };
    let clear = || match fs::symlink_metadata(place) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(place).unwrap(),
        Ok(_) => fs::remove_file(place).unwrap(),
        Err(_) => {}
    };
    match case.draw(gs::integers::<u8>().max_value(6)) {
        0 => {
            reach.mark("a text of theirs");
            write("SKILL.md", "mine\n");
        }
        1 => {
            reach.mark("another file beside ours");
            write("notes.md", "mine\n");
        }
        2 => {
            let ours = fs::read_to_string(place.join("SKILL.md")).ok()?;
            reach.mark("a line of theirs in our text");
            write("SKILL.md", &format!("{ours}mine\n"));
        }
        3 => {
            reach.mark("a link of theirs");
            let theirs = place.with_file_name("theirs");
            fs::create_dir_all(&theirs).unwrap();
            fs::write(theirs.join("SKILL.md"), "mine\n").unwrap();
            clear();
            symlink("theirs", place).unwrap();
        }
        4 => {
            reach.mark("they took it out");
            clear();
            return Some(false);
        }
        5 => {
            fs::remove_file(place.join("references/a.md")).ok()?;
            reach.mark("they took out one file");
            return None;
        }
        _ => {
            fs::metadata(place).ok()?;
            reach.mark("Finder looked");
            write(".DS_Store", "finder");
            return None;
        }
    }
    Some(true)
}

fn history(case: &TestCase, reach: &mut ReachTracker) {
    let mac = Mac::new();
    let mut theirs = [false; 4];
    for _ in 0..case.draw(gs::integers::<usize>().min_value(1).max_value(10)) {
        if case.draw(gs::integers::<u8>().max_value(2)) == 0 {
            let program = case.draw(gs::integers::<usize>().max_value(3));
            if let Some(is_theirs) = person_writes(case, &mac.place(program), reach) {
                theirs[program] = is_theirs;
            }
            continue;
        }
        let before = [0, 1, 2, 3].map(|at| everything(&mac.place(at)));
        let version = VERSIONS[case.draw(gs::integers::<usize>().max_value(2))];
        let is_remove = case.draw(gs::integers::<u8>().max_value(3)) == 0;
        let steps = case.draw(gs::integers::<usize>().max_value(60));
        let stop = if case.draw(gs::booleans()) {
            Stop::Killed
        } else {
            Stop::Refused
        };
        let skills = mac.skills(version);
        let (done, was_reached) = stopped_at(steps, stop, || {
            if is_remove {
                skills.remove()
            } else {
                skills.setup(SetupReason::PersonAsks)
            }
        });
        reach.mark(match (is_remove, was_reached) {
            (true, true) => "a removal was stopped",
            (false, true) => "a setup was stopped",
            (_, false) => "it ran to its end",
        });
        if let Some(done) = done {
            done.unwrap();
        }
        for (program, before) in before.into_iter().enumerate() {
            let place = mac.place(program);
            if theirs[program] {
                assert_eq!(everything(&place), before, "theirs is not touched");
            } else if was_reached {
                assert_ne!(skill_folder::look(&place).unwrap(), Found::Persons);
            } else if is_remove {
                assert_eq!(skill_folder::look(&place).unwrap(), Found::Nothing);
            } else {
                assert!(as_wanted(&place, version));
            }
        }
    }
    // Whatever happened, one more setup has every folder in order.
    let skills = mac.skills(VERSIONS[2]);
    let done = skills.setup(SetupReason::PersonAsks).unwrap();
    assert_eq!(done, skills.status());
    for (program, report) in done.iter().enumerate() {
        let expected = if theirs[program] {
            SkillState::PersonsOwn
        } else {
            assert!(as_wanted(&mac.place(program), VERSIONS[2]));
            SkillState::Current
        };
        assert_eq!(report.state, expected);
    }

    // The random edits can all precede installation or follow a version
    // that dropped a.md. Exercise deletion on an actual current install too.
    let owned: Vec<_> = (0..HOMES.len()).filter(|&at| !theirs[at]).collect();
    if !owned.is_empty() {
        let program = owned[case.draw(gs::integers::<usize>().max_value(owned.len() - 1))];
        let before = [0, 1, 2, 3].map(|at| everything(&mac.place(at)));
        let reference = if case.draw(gs::booleans()) {
            "references/b.md"
        } else {
            "references/deep/c.md"
        };
        let removed = mac.place(program).join(reference);
        fs::remove_file(&removed).unwrap();
        assert_eq!(skills.status()[program].state, SkillState::Outdated);
        assert!(!removed.exists());
        assert_eq!(skills.setup(SetupReason::RouterStarts).unwrap(), done);
        assert_eq!(skills.status(), done);
        assert_eq!([0, 1, 2, 3].map(|at| everything(&mac.place(at))), before);
        reach.mark("they took out one file");
    }
}

#[test]
fn whatever_ends_it_and_whoever_writes_theirs_stays_and_ours_comes_right() {
    let reach = RefCell::new(ReachTracker::new(&[
        "a text of theirs",
        "another file beside ours",
        "a line of theirs in our text",
        "a link of theirs",
        "they took it out",
        "they took out one file",
        "Finder looked",
        "a removal was stopped",
        "a setup was stopped",
        "it ran to its end",
    ]));
    Hegel::new(|case| history(&case, &mut reach.borrow_mut()))
        .settings(Settings::new().test_cases(120))
        .run();
    reach.into_inner().assert_all_reached();
}

fn states(reports: &[SkillReport]) -> Vec<&SkillState> {
    reports.iter().map(|report| &report.state).collect()
}

#[test]
fn off_stays_off_for_the_router_until_the_person_asks() {
    let mac = Mac::new();
    let [old, new, _] = VERSIONS.map(|version| mac.skills(version));
    assert_eq!(states(&old.status()), [&SkillState::Missing; 4]);
    old.setup(SetupReason::RouterStarts).unwrap();
    assert_eq!(states(&new.status()), [&SkillState::Outdated; 4]);
    old.remove().unwrap();
    assert!(!mac.place(0).exists() && mac.place(0).parent().unwrap().exists());
    assert_eq!(
        new.setup(SetupReason::RouterStarts),
        Err(Unchanged::TurnedOff)
    );
    assert_eq!(states(&new.status()), [&SkillState::Missing; 4]);
    new.setup(SetupReason::PersonAsks).unwrap();
    assert_eq!(states(&new.status()), [&SkillState::Current; 4]);
    old.remove().unwrap();
    fs::write(mac.folder.path().join("root/agent-skill.json"), "?").unwrap();
    assert!(matches!(
        new.setup(SetupReason::PersonAsks),
        Err(Unchanged::Switch(SwitchProblem::Unreadable))
    ));
    assert_eq!(states(&new.status()), [&SkillState::Missing; 4]);
}

/// Another setup can begin only when the last file is where it should be.
#[test]
fn nobody_else_gets_the_switch_before_the_work_is_done() {
    let mac = Mac::new();
    let root = mac.folder.path().join("root");
    let is_busy = move || {
        assert_eq!(Switch::hold(&root).err(), Some(SwitchProblem::Busy));
    };
    let skills = mac.skills(VERSIONS[0]);
    let act: [fn(&AgentSkills) -> _; 2] = [
        |skills| skills.setup(SetupReason::PersonAsks),
        AgentSkills::remove,
    ];
    for act in act {
        let (done, steps) = watched(is_busy.clone(), || act(&skills));
        done.unwrap();
        assert!(steps > 0, "it did work");
    }
}

/// A program that was never used gets no folder. A folder above the skill can be a link.
#[test]
fn only_used_programs_get_it_and_a_link_above_is_followed() {
    let mac = Mac::new();
    let home = mac.folder.path().join("home");
    fs::remove_dir_all(home.join(".codex")).unwrap();
    fs::create_dir(mac.folder.path().join("dotfiles")).unwrap();
    symlink(
        mac.folder.path().join("dotfiles"),
        home.join(".cursor/skills"),
    )
    .unwrap();
    symlink("/etc", home.join(".claude/skills")).unwrap();
    let done = mac
        .skills(VERSIONS[0])
        .setup(SetupReason::RouterStarts)
        .unwrap();
    assert!(matches!(done[0].state, SkillState::NotUsable(_)));
    assert_eq!(
        states(&done[1..]),
        [
            &SkillState::NotUsed,
            &SkillState::Current,
            &SkillState::Current
        ]
    );
    assert!(!home.join(".codex").exists());
    assert!(mac.folder.path().join("dotfiles").join(SKILL).is_dir());
}

/// A later version has no such skill any more. Ours goes, one that somebody changed stays.
#[test]
fn a_dropped_skill_goes_only_where_it_is_ours() {
    let mac = Mac::new();
    mac.skills(VERSIONS[0])
        .setup(SetupReason::RouterStarts)
        .unwrap();
    fs::write(mac.place(3).join("SKILL.md"), "mine\n").unwrap();
    let later = AgentSkills {
        dropped: &[SKILL],
        ..mac.skills(&[])
    };
    later.setup(SetupReason::RouterStarts).unwrap();
    assert_eq!(
        [0, 1, 2, 3].map(|program| mac.place(program).exists()),
        [false, false, false, true]
    );
}

/// One of ours that stays is said, also when nothing else is to do.
#[test]
fn a_dropped_skill_that_cannot_go_is_reported() {
    let mac = Mac::new();
    mac.skills(VERSIONS[0])
        .setup(SetupReason::RouterStarts)
        .unwrap();
    let later = AgentSkills {
        dropped: &[SKILL],
        ..mac.skills(&[])
    };
    let (done, _) = stopped_at(0, Stop::Refused, || later.setup(SetupReason::RouterStarts));
    let done = done.unwrap().unwrap();
    let [left] = done.as_slice() else {
        panic!("one was refused: {done:?}");
    };
    assert_eq!((left.skill, &left.path), (SKILL, &mac.place(0)));
    assert!(matches!(&left.state, SkillState::NotUsable(reason) if reason.contains("refused")));
    assert_eq!(later.setup(SetupReason::RouterStarts), Ok(Vec::new()));
    assert!(!mac.place(0).exists());
}
