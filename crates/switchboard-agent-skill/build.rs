//! Writes the list of everything in `agent-skills/`, so that a new skill or a new file of one
//! is compiled in without a change to the code.
use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
};

fn sorted(folder: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut entries = fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()?;
    entries.retain(|path| !name_of(path).starts_with('.'));
    entries.sort();
    Ok(entries)
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn files(folder: &Path, below: &str, list: &mut String) -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed={}", folder.display());
    for path in sorted(folder)? {
        let name = format!("{below}{}", name_of(&path));
        if path.is_dir() {
            files(&path, &format!("{name}/"), list)?;
        } else {
            println!("cargo:rerun-if-changed={}", path.display());
            list.push_str(&format!(
                "SkillFile {{ path: {name:?}, text: include_str!({path:?}) }},"
            ));
        }
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?).join("../../agent-skills");
    let root = root.canonicalize()?;
    println!("cargo:rerun-if-changed={}", root.display());
    let mut skills = String::from("&[");
    for folder in sorted(&root)?.into_iter().filter(|path| path.is_dir()) {
        skills.push_str(&format!("Skill {{ name: {:?}, files: &[", name_of(&folder)));
        files(&folder, "", &mut skills)?;
        skills.push_str("] },");
    }
    skills.push(']');
    fs::write(
        PathBuf::from(env::var("OUT_DIR")?).join("skills.rs"),
        skills,
    )?;
    Ok(())
}
