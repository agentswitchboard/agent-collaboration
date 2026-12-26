use super::{SkillDigestWire, StoreResult, WorkspaceSkillEntryWire, corrupt};
use sha2::{Digest, Sha512};

fn count(bytes: &mut Vec<u8>, size: usize) -> StoreResult<()> {
    bytes.extend(
        u32::try_from(size)
            .map_err(|_| corrupt("skill length"))?
            .to_be_bytes(),
    );
    Ok(())
}
fn field(bytes: &mut Vec<u8>, value: &str) -> StoreResult<()> {
    count(bytes, value.len())?;
    bytes.extend(value.as_bytes());
    Ok(())
}

/// Big-endian u32 skill count, then UTF-8 name, file count, and each
/// path/content pair. Strings have a u32 byte length. Sort both levels by
/// raw UTF-8 bytes. Workspace identity, revision and authorship are metadata.
fn canonical(skills: &[WorkspaceSkillEntryWire]) -> StoreResult<Vec<u8>> {
    let mut ordered = skills.iter().collect::<Vec<_>>();
    ordered.sort_unstable_by_key(|s| &s.name);
    let mut bytes = Vec::new();
    count(&mut bytes, ordered.len())?;
    for skill in ordered {
        field(&mut bytes, &skill.name)?;
        let mut files = skill.relative_files.iter().collect::<Vec<_>>();
        files.sort_unstable_by_key(|f| &f.path);
        count(&mut bytes, files.len())?;
        for file in files {
            field(&mut bytes, &file.path)?;
            field(&mut bytes, &file.content)?;
        }
    }
    Ok(bytes)
}
pub(super) fn digest(skills: &[WorkspaceSkillEntryWire]) -> StoreResult<SkillDigestWire> {
    format!("{:x}", Sha512::digest(canonical(skills)?))
        .try_into()
        .map_err(|_| corrupt("digest"))
}
#[cfg(test)]
#[path = "skill_digest_test.rs"]
mod tests;
