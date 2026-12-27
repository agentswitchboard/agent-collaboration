use super::*;
use std::{collections::BTreeSet, path::Path};

fn root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../agent-skills")
}

fn files_below(folder: &Path, below: &str, found: &mut BTreeSet<(String, String)>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy();
        // Finder writes such a file into every folder that somebody has looked at.
        if name.starts_with('.') {
            continue;
        }
        let name = format!("{below}{name}");
        if path.is_dir() {
            files_below(&path, &format!("{name}/"), found);
        } else {
            found.insert((name, std::fs::read_to_string(path).unwrap()));
        }
    }
}

#[test]
fn every_file_of_every_skill_is_compiled_in_as_it_is() {
    let mut in_folder = BTreeSet::new();
    files_below(&root(), "", &mut in_folder);
    let compiled: BTreeSet<_> = SKILLS
        .iter()
        .flat_map(|skill| {
            skill.files.iter().map(|file| {
                (
                    format!("{}/{}", skill.name, file.path),
                    file.text.to_owned(),
                )
            })
        })
        .collect();
    assert_eq!(compiled, in_folder);
    assert!(SKILLS.iter().all(|skill| skill.text_of(None).is_some()));
    assert!(!SKILLS.iter().any(|skill| DROPPED.contains(&skill.name)));
}

/// The text is read in a folder of the program, where nothing else of this repository is. Each
/// link leads to a heading or to a file of the same skill.
#[test]
fn no_text_leads_out_of_its_skill() {
    for skill in SKILLS {
        for file in skill.files {
            for link in file.text.split("](").skip(1) {
                let target = link.split(')').next().unwrap();
                let (path, heading) = target.split_once('#').unwrap_or((target, ""));
                let of_link = format!("{}/{}: {target}", skill.name, file.path);
                assert!(!path.contains(".."), "{of_link}");
                let text = if path.is_empty() {
                    Some(file.text)
                } else {
                    let folder = file.path.rsplit_once('/').map_or("", |(folder, _)| folder);
                    let path = format!("{folder}/{path}");
                    skill
                        .files
                        .iter()
                        .find(|file| file.path == path.trim_start_matches('/'))
                        .map(|file| file.text)
                };
                let headings = text.expect(&of_link).lines().filter_map(|line| {
                    let words = line.trim_start_matches('#').strip_prefix(' ')?;
                    line.starts_with('#')
                        .then(|| words.to_lowercase().replace(' ', "-"))
                });
                assert!(
                    heading.is_empty() || headings.into_iter().any(|found| found == heading),
                    "{of_link}"
                );
            }
        }
    }
}

#[test]
fn a_reference_is_found_by_its_name_and_by_its_path() {
    for skill in SKILLS {
        for name in skill.references() {
            let text = skill.text_of(Some(name));
            assert!(text.is_some(), "{name}");
            for form in [format!("{name}.md"), format!("references/{name}.md")] {
                assert_eq!(skill.text_of(Some(&form)), text, "{form}");
            }
        }
        assert_eq!(skill.text_of(Some("no-such-reference")), None);
    }
}
