use super::*;
use crate::antigravity_topology_a::TOPOLOGY_A_SHARED_ENTRIES;
use std::os::unix::fs::symlink;
fn snapshot(path: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut tree = BTreeMap::new();
    for entry in fs::read_dir(path).unwrap() {
        let child = entry.unwrap().path();
        let bytes = if child.is_symlink() {
            fs::read_link(&child)
                .unwrap()
                .into_os_string()
                .into_encoded_bytes()
        } else if child.is_dir() {
            tree.extend(snapshot(&child));
            vec![]
        } else {
            fs::read(&child).unwrap()
        };
        tree.insert(child, bytes);
    }
    tree
}
#[tokio::test]
async fn rollback_restores_trees_at_each_mutation_boundary() {
    for (fault, mut remaining) in [
        (Step::Copied, 1),
        (Step::History, 1),
        (Step::Linked, 5),
        (Step::Verified, 1),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let home = root.join("home");
        let data = home.join(".gemini/antigravity-cli");
        let shared = root.join("shared");
        let chat = "01890f2e-7b4c-7cc0-98c4-000000000021";
        create_tree(&shared.join("brain").join(chat)).unwrap();
        for dir in TOPOLOGY_A_SHARED_ENTRIES
            .into_iter()
            .filter(|d| *d != HISTORY)
        {
            create_tree(&data.join(dir)).unwrap();
            fs::write(data.join(dir).join("item"), dir).unwrap();
        }
        symlink(
            shared.join("brain").join(chat),
            data.join("brain").join(chat),
        )
        .unwrap();
        fs::write(data.join(HISTORY), "new").unwrap();
        fs::write(shared.join(HISTORY), "old").unwrap();
        let before = (snapshot(&home), snapshot(&shared));
        let req = MergeRequest {
            router_root: root.clone(),
            profile_home: home.clone(),
            shared_app_data_dir: shared.clone(),
            backup_dir: root.join("backup"),
            operation_id: chat.parse().unwrap(),
            mode: MergeMode::Apply,
        };
        let result = run(req, &mut |step| {
            if step == fault {
                remaining -= 1;
                if remaining == 0 {
                    return Err(io::Error::other("injected"));
                }
            }
            Ok(())
        })
        .await;
        assert_eq!(remaining, 0, "{result:?}");
        assert!(
            matches!(result, Err(MergeError::RolledBack { .. })),
            "{result:?}"
        );
        assert_eq!(before, (snapshot(&home), snapshot(&shared)));
    }
}
