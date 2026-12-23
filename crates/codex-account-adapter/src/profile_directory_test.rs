use super::*;
use hegel::generators as gs;
use reach_test_support::ReachTracker;

#[test]
fn socket_length_counts_bytes_including_multibyte_roots() {
    let id = AccountProfileId::new_v7(1, [4; 10]);
    let root = "é".repeat(39);
    assert_eq!(
        socket_path_for(Path::new(&format!("{root}a")), id)
            .unwrap()
            .as_os_str()
            .len(),
        103
    );
    assert!(matches!(
        socket_path_for(Path::new(&format!("{root}aa")), id),
        Err(Error::SocketPathTooLong {
            length: 104,
            limit: 103
        })
    ));
}

#[test]
fn same_millisecond_profiles_have_distinct_bounded_sockets() {
    let mut reach = ReachTracker::new(&["distinct", "too long", "fits"]);
    hegel::Hegel::new(|case| {
        let ms = case.draw(gs::integers::<u32>());
        let entropy = case.draw(gs::integers::<u64>()).to_be_bytes();
        let mut seed = [0; 10];
        seed[..8].copy_from_slice(&entropy);
        let a = AccountProfileId::new_v7(ms.into(), seed);
        seed[9] = 1;
        let b = AccountProfileId::new_v7(ms.into(), seed);
        assert_ne!(a, b);
        let root = Path::new("state");
        let first = socket_path_for(root, a).unwrap();
        assert_ne!(first, socket_path_for(root, b).unwrap());
        let digest = format!("{:x}", Sha256::digest(String::from(a).as_bytes()));
        assert_eq!(
            first,
            root.join(format!("s/{}.sock", digest.get(..16).unwrap()))
        );
        reach.mark("distinct");
        let len = case.draw(gs::integers::<u8>().min_value(1).max_value(150));
        let path = socket_path_for(Path::new(&"r".repeat(len.into())), a);
        if len <= 79 {
            assert_eq!(path.unwrap().as_os_str().len(), usize::from(len) + 24);
            reach.mark("fits");
        } else {
            assert!(matches!(
                path,
                Err(Error::SocketPathTooLong { limit: 103, .. })
            ));
            reach.mark("too long");
        }
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    reach.assert_all_reached();
    eprintln!("{reach:?}");
}
