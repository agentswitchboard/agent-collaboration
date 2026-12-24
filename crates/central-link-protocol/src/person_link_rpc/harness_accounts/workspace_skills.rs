use super::{
    HarnessAccountKindWire, MachineHarnessPageLimit, SkillDigestWire, person_wire_record,
    person_wire_union,
};
use fleet_identity_protocol::UnixMillis;
use serde::{Deserialize, Deserializer};
use std::{collections::BTreeSet, num::NonZeroU32};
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

// Skill documentation may link to public pages. Reject embedded userinfo
// and credential parameters, including markdown links and fragments.
fn contains_credential_url(content: &str) -> bool {
    content.split("://").skip(1).any(|tail| {
        let address = tail.split_whitespace().next().unwrap_or_default();
        let host = address.split(['/', '?', '#']).next().unwrap_or_default();
        host.contains('@')
            || address.split(['?', '&', '#', ';']).skip(1).any(|field| {
                field.split_once('=').is_some_and(|(key, _)| {
                    let key = key.to_ascii_lowercase();
                    key.contains('%')
                        || [
                            "token",
                            "password",
                            "secret",
                            "key",
                            "signature",
                            "auth",
                            "sig",
                            "code",
                        ]
                        .iter()
                        .any(|suffix| key.ends_with(suffix))
                })
            })
    })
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
    if !safe
        || !(file.path.ends_with(".md") || file.path.ends_with(".txt"))
        || file.content.contains('\0')
        || file.content.trim_start().starts_with("#!")
        || contains_credential_url(&file.content)
    {
        return Err("expected a relative skill markdown or text file");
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
    if !skill.relative_files.iter().any(|f| f.path == "SKILL.md") {
        return Err("missing SKILL.md");
    }
    for file in &skill.relative_files {
        if !paths.insert(file.path.to_ascii_lowercase()) {
            return Err("duplicate skill path");
        }
    }
    for path in &paths {
        if path
            .match_indices('/')
            .any(|(i, _)| path.get(..i).is_some_and(|prefix| paths.contains(prefix)))
        {
            return Err("skill file shadows a directory");
        }
    }
    Ok(())
}
fn decode_skills<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<Vec<WorkspaceSkillEntryWire>, D::Error> {
    let entries = Vec::<WorkspaceSkillEntryWire>::deserialize(input)?;
    let mut names = BTreeSet::new();
    if !entries.iter().all(|s| names.insert(&s.name)) {
        return Err(serde::de::Error::custom("duplicate skill name"));
    }
    Ok(entries)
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
            skills: Vec<WorkspaceSkillEntryWire> => "decode_skills",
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
