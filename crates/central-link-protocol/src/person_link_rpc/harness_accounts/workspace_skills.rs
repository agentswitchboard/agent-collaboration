use super::{
    HarnessAccountKindWire, MachineHarnessPageLimit, SkillDigestWire, person_wire_record,
    person_wire_union,
};
use fleet_identity_protocol::UnixMillis;
use serde::{Deserialize, Deserializer};
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};
use workspace_ids::{MachineId, PersonId, RequestId, WorkspaceId};

wire_tags!(ExtensionProjectionStateWire {
    Unprojected,
    Syncing,
    Projected,
    Drifted,
    Failed
});

person_wire_record! {
    check = check_file;
    pub struct WorkspaceSkillFileWire {
        pub path: String,
        pub content: String,
    }
}

fn check_file(file: &WorkspaceSkillFileWire) -> Result<(), &'static str> {
    let safe = file.path.len() <= 512
        && file.path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with('.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        });
    if !safe || file.content.contains('\0') {
        return Err("invalid skill file path or NUL in content");
    }
    Ok(())
}
person_wire_record! {
    check = check_entry;
    pub struct WorkspaceSkillEntryWire {
        pub name: String,
        pub relative_files: Vec<WorkspaceSkillFileWire>,
    }
}

fn check_entry(skill: &WorkspaceSkillEntryWire) -> Result<(), &'static str> {
    if !(1..=64).contains(&skill.name.len())
        || skill.name.starts_with('.')
        || skill.name.ends_with('.')
        || skill.name.contains("..")
        || !skill.name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_')
        })
    {
        return Err("invalid skill name");
    }
    let mut paths = BTreeSet::new();
    let mut directories = BTreeMap::new();
    if !skill.relative_files.iter().any(|f| f.path == "SKILL.md") {
        return Err("missing SKILL.md");
    }
    for file in &skill.relative_files {
        if !paths.insert(file.path.to_ascii_lowercase()) {
            return Err("duplicate skill path");
        }
        for (i, _) in file.path.match_indices('/') {
            let dir = file.path.get(..i).ok_or("invalid skill path")?;
            if directories
                .insert(dir.to_ascii_lowercase(), dir)
                .is_some_and(|prior| prior != dir)
            {
                return Err("conflicting skill directory case");
            }
        }
    }
    if directories.keys().any(|dir| paths.contains(dir)) {
        return Err("skill file shadows a directory");
    }
    Ok(())
}

// Same canonical byte layout and bounds as switchboard-account-contracts/projection.rs.
const MAX_SKILL_BUNDLE_BYTES: usize = 512 * 1024;
const MAX_WORKSPACE_SKILLS: usize = MAX_SKILL_BUNDLE_BYTES / 64;
const MAX_WORKSPACE_SKILL_FILES: usize = MAX_SKILL_BUNDLE_BYTES / 24;

fn check_budget_and_names(skills: &[WorkspaceSkillEntryWire]) -> Result<(), &'static str> {
    if skills.len() > MAX_WORKSPACE_SKILLS {
        return Err("too many skills");
    }
    let mut remaining = MAX_SKILL_BUNDLE_BYTES - 4;
    let mut files_left = MAX_WORKSPACE_SKILL_FILES;
    let mut names = BTreeSet::new();
    for skill in skills {
        if !names.insert(&skill.name) {
            return Err("duplicate skill name");
        }
        files_left = files_left
            .checked_sub(skill.relative_files.len())
            .ok_or("too many skill files")?;
        remaining = remaining
            .checked_sub(8 + skill.name.len())
            .ok_or("skill bundle too large")?;
        for file in &skill.relative_files {
            remaining = remaining
                .checked_sub(8 + file.path.len())
                .and_then(|n| n.checked_sub(file.content.len()))
                .ok_or("skill bundle too large")?;
        }
    }
    Ok(())
}

impl WorkspaceSkillEntryWire {
    pub fn check_skills(skills: &[Self]) -> Result<(), &'static str> {
        check_budget_and_names(skills)?;
        for skill in skills {
            for file in &skill.relative_files {
                check_file(file)?;
            }
            check_entry(skill)?;
        }
        Ok(())
    }
}

fn decode_skills<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<Vec<WorkspaceSkillEntryWire>, D::Error> {
    let entries = Vec::<WorkspaceSkillEntryWire>::deserialize(input)?;
    check_budget_and_names(&entries).map_err(serde::de::Error::custom)?;
    Ok(entries)
}

// Only an upsert can carry invalid content to the handler for a typed refusal.
// Keep named-map decoding at both levels, including rejection of unknown fields.
mod upsert {
    use super::{WorkspaceSkillEntryWire, WorkspaceSkillFileWire, person_wire_record};
    use serde::{Deserialize, Deserializer};

    person_wire_record! {
        pub struct SubmittedFile {
            pub path: String,
            pub content: String,
        }
    }
    person_wire_record! {
        pub struct SubmittedSkill {
            pub name: String,
            pub relative_files: Vec<SubmittedFile>,
        }
    }

    pub(super) fn decode<'de, D: Deserializer<'de>>(
        input: D,
    ) -> Result<Vec<WorkspaceSkillEntryWire>, D::Error> {
        Ok(Vec::<SubmittedSkill>::deserialize(input)?
            .into_iter()
            .map(|skill| WorkspaceSkillEntryWire {
                name: skill.name,
                relative_files: skill
                    .relative_files
                    .into_iter()
                    .map(|file| WorkspaceSkillFileWire {
                        path: file.path,
                        content: file.content,
                    })
                    .collect(),
            })
            .collect())
    }
}

person_wire_record! {
    pub struct WorkspaceExtensionBundleWire {
        pub workspace_id: WorkspaceId,
        pub bundle_revision: u32,
        pub digest: SkillDigestWire,
        pub skills: Vec<WorkspaceSkillEntryWire> => "decode_skills",
        pub updated_by_person_id: PersonId,
        pub updated_at: UnixMillis,
    }
}

person_wire_record! {
    pub struct WorkspaceExtensionProjectionRecordWire {
        pub workspace_id: WorkspaceId,
        pub machine_id: MachineId,
        pub harness: HarnessAccountKindWire,
        pub target_revision: u32,
        pub observed_revision: Option<u32> => "Option::deserialize",
        pub observed_digest: Option<SkillDigestWire> => "Option::deserialize",
        pub state: ExtensionProjectionStateWire,
        pub last_error_code: Option<String> => "Option::deserialize",
        pub updated_at: UnixMillis,
    }
}

person_wire_record! {
    pub struct WorkspaceExtensionProjectionCursor {
        pub machine_id: MachineId,
        pub harness: HarnessAccountKindWire,
    }
}

person_wire_union! {
    tag = "operation";
    pub enum WorkspaceExtensionsOp {
        ReadBundle { workspace_id: WorkspaceId },
        UpsertBundle {
            operation_id: RequestId,
            workspace_id: WorkspaceId,
            expected_revision: Option<u32> => "Option::deserialize",
            skills: Vec<WorkspaceSkillEntryWire> => "upsert::decode",
        },
        ListProjections {
            workspace_id: WorkspaceId,
            machine_id: Option<MachineId> => "Option::deserialize",
            after: Option<WorkspaceExtensionProjectionCursor> => "Option::deserialize",
            limit: MachineHarnessPageLimit,
        },
        TriggerSync {
            operation_id: RequestId,
            workspace_id: WorkspaceId,
            machine_id: MachineId,
            harness: Option<HarnessAccountKindWire> => "Option::deserialize",
        },
    }
}

person_wire_union! {
    tag = "kind";
    pub enum WorkspaceExtensionsRefusal {
        NotPermitted {},
        AuthorityLapsed {},
        SecondFactorRequired { within_seconds: NonZeroU32 },
        NotWorkspaceManager {},
        NotMachineOwner {},
        WorkspaceNotFound {},
        WorkspaceArchived {},
        MachineNotAllowed {},
        MachineOffline {},
        MachineCapabilityUnsupported {},
        RevisionConflict {},
        BundleNotFound {},
        InvalidSkillBundle {},
        InvalidCursor {},
    }
}

person_wire_union! {
    tag = "result";
    pub enum WorkspaceExtensionsReply {
        Bundle { bundle: WorkspaceExtensionBundleWire },
        Projections {
            projections: Vec<WorkspaceExtensionProjectionRecordWire>,
            next: Option<WorkspaceExtensionProjectionCursor> => "Option::deserialize",
        },
        SyncRequested {},
        Refused { reason: WorkspaceExtensionsRefusal },
    }
}
