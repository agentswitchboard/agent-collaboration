//! Search requests take the file rule, and every request the allowance does
//! not allow says why (design 2.1, 2.2).

use super::tests::{
    Folders, NO_TITLES, file_call, folders, options, run_auto_settings, shell_call,
};
use super::{InFolderGrant, InFolderPermission};
use agent_client_protocol::schema::v1::{
    PermissionOption, PermissionOptionKind, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
};
use hegel::generators as gs;
use session_event_model::{PermissionDenialDetail, PermissionDenialReason};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// A grant over the project, the scratch folder and one work root, with the
/// folders it reports, in order.
fn grant_with_work_root(folders: &Folders) -> (InFolderGrant, PathBuf, Vec<String>) {
    let work_root = folders.root.join("worktrees");
    std::fs::create_dir_all(&work_root).expect("work root");
    let grant = InFolderGrant::new(
        &folders.project,
        &folders.scratch,
        std::slice::from_ref(&work_root),
    )
    .expect("grant");
    let roots = vec![
        text(&folders.project),
        text(&folders.scratch),
        text(&work_root),
    ];
    (grant, work_root, roots)
}

/// Oracle: Verifier parity finding, a work root that is a regular file is no
/// folder: the agent is never told it (`session_folders`) and inspect never
/// lists it, so the grant leaves it out too. The wrong build canonicalizes
/// the file into the grant and allows a read of that very file.
#[test]
fn a_regular_file_named_as_a_work_root_grants_nothing() {
    // Arrange
    let folders = folders();
    let file_root = folders.root.join("outside/notes.txt");
    std::fs::write(&file_root, "not a folder").expect("file root");
    let folder_root = folders.root.join("worktrees");
    std::fs::create_dir_all(&folder_root).expect("folder root");
    let grant = InFolderGrant::new(
        &folders.project,
        &folders.scratch,
        &[file_root.clone(), folder_root.clone()],
    )
    .expect("a grant despite a file root");

    // Act
    let read_file_root = grant.allow_once(
        &file_call(ToolKind::Read, &[&file_root]),
        &options(),
        &NO_TITLES,
    );

    // Assert
    assert_eq!(
        read_file_root.expect_err("the file root is not inside the grant"),
        PermissionDenialDetail::new(
            PermissionDenialReason::PathOutsideWorkRoots,
            Some("read".to_owned()),
            None,
            vec![text(&file_root)],
            vec![
                text(&folders.project),
                text(&folders.scratch),
                text(&folder_root),
            ],
        )
    );
}

fn titled(call: ToolCallUpdate, title: &str) -> ToolCallUpdate {
    ToolCallUpdate::new(call.tool_call_id, call.fields.title(title.to_owned()))
}

/// Oracle: design 2.1, "ToolKind::Search inside working_folder,
/// scratch_folder, and work_roots is allowed once" under the same rule as a
/// read; the wrong build leaves Search out and refuses in-root searches.
#[test]
fn a_search_inside_any_folder_is_allowed_once() {
    // Arrange
    let folders = folders();
    let (grant, work_root, _) = grant_with_work_root(&folders);
    let cases = [
        ("working folder", folders.project.join("src")),
        ("scratch folder", folders.scratch.join("notes")),
        ("work root", work_root.join("other-checkout")),
    ];

    for (case, path) in cases {
        // Act
        let answered = grant.allow_once(
            &file_call(ToolKind::Search, &[&path]),
            &options(),
            &NO_TITLES,
        );

        // Assert
        assert_eq!(
            answered.expect(case).0.as_ref(),
            "allow",
            "{case} is allowed once"
        );
    }
}

/// Oracle: design 2.2, a search outside every folder is refused with
/// `pathOutsideWorkRoots`, naming the tool kind, its title, the path outside
/// and the folders it was checked against.
#[test]
fn a_search_outside_every_folder_names_the_path_and_the_folders() {
    // Arrange
    let folders = folders();
    let (grant, work_root, roots) = grant_with_work_root(&folders);
    let inside = work_root.join("src");
    let outside = folders.root.join("outside");
    let call = titled(
        file_call(ToolKind::Search, &[&inside, &outside]),
        "Grep TODO",
    );

    // Act
    let denial = grant
        .allow_once(&call, &options(), &NO_TITLES)
        .expect_err("a search outside asks");

    // Assert
    assert_eq!(
        denial,
        PermissionDenialDetail::new(
            PermissionDenialReason::PathOutsideWorkRoots,
            Some("search".to_owned()),
            Some("Grep TODO"),
            vec![text(&outside)],
            roots,
        )
    );
}

/// Oracle: design 2.2, each way an offer cannot be checked carries its own
/// reason, with the tool kind and the folders of the grant that exists.
#[test]
fn each_unreadable_offer_names_its_own_reason() {
    // Arrange
    let folders = folders();
    let (grant, _, roots) = grant_with_work_root(&folders);
    let inside = folders.scratch.join("a");
    let mut two_allow_once = options();
    two_allow_once.push(PermissionOption::new(
        "allow-2",
        "Allow",
        PermissionOptionKind::AllowOnce,
    ));
    let no_kind = ToolCallUpdate::new("call", ToolCallUpdateFields::new());
    let cases: [(
        &str,
        ToolCallUpdate,
        Vec<PermissionOption>,
        PermissionDenialDetail,
    ); 6] = [
        (
            "fetch",
            file_call(ToolKind::Fetch, &[&inside]),
            options(),
            detail(
                PermissionDenialReason::UnsupportedToolKind,
                Some("fetch"),
                &[],
                &roots,
            ),
        ),
        (
            "no kind",
            no_kind,
            options(),
            detail(
                PermissionDenialReason::UnsupportedToolKind,
                None,
                &[],
                &roots,
            ),
        ),
        (
            "relative path",
            file_call(ToolKind::Read, &[Path::new("relative/file")]),
            options(),
            detail(
                PermissionDenialReason::UnreadableCommandOrTarget,
                Some("read"),
                &["relative/file"],
                &roots,
            ),
        ),
        (
            "search naming no path",
            file_call(ToolKind::Search, &[]),
            options(),
            detail(
                PermissionDenialReason::UnreadableCommandOrTarget,
                Some("search"),
                &[],
                &roots,
            ),
        ),
        (
            "shell syntax",
            shell_call(&format!("ls {} | sh", folders.scratch.display())),
            options(),
            detail(
                PermissionDenialReason::UnreadableCommandOrTarget,
                Some("execute"),
                &[],
                &roots,
            ),
        ),
        (
            "two allow-once options",
            file_call(ToolKind::Read, &[&inside]),
            two_allow_once,
            detail(
                PermissionDenialReason::AmbiguousOrMissingAllowOnceOption,
                Some("read"),
                &[],
                &roots,
            ),
        ),
    ];

    for (case, call, offered, expected) in cases {
        // Act
        let denial = grant
            .allow_once(&call, &offered, &NO_TITLES)
            .expect_err(case);

        // Assert
        assert_eq!(denial, expected, "{case}");
    }
}

fn detail(
    reason: PermissionDenialReason,
    tool_kind: Option<&str>,
    paths: &[&str],
    roots: &[String],
) -> PermissionDenialDetail {
    PermissionDenialDetail::new(
        reason,
        tool_kind.map(str::to_owned),
        None,
        paths.iter().map(|path| (*path).to_owned()).collect(),
        roots.to_vec(),
    )
}

/// Oracle: design 2.2, `noInFolderGrant` when no grant applies: a run whose
/// mode is not the Router's auto keeps the request's own detail and names no
/// folders, whatever the request's paths.
#[test]
fn a_run_outside_auto_refuses_with_no_in_folder_grant() {
    use crate::acp_transport::TransportRun;
    use crate::owner_callback_routing::OwnerCallbackRouting;
    use provider_session_machines::{
        SessionGeneration,
        session_owner::{OwnerIncarnation, TurnMembership},
        session_turn_machine::TurnId,
    };
    use std::{num::NonZeroUsize, sync::Arc};

    // Arrange
    let folders = folders();
    let (wire, _output) = crate::owner_wire::OwnerAcpWire::new(
        NonZeroUsize::MIN,
        Arc::new(crate::test_behavior::ClaudeLikeAutoBehavior),
    );
    let wire = Arc::new(wire);
    let routing = OwnerCallbackRouting::new(wire.clone());
    let run = TransportRun {
        incarnation: OwnerIncarnation(uuid::Uuid::now_v7()),
        generation: SessionGeneration::from_number(1),
    };
    let turn = TurnId(uuid::Uuid::now_v7());
    wire.open_route(run, "session-a".into());
    wire.activate_route(run);
    wire.apply_membership(
        run.incarnation,
        TurnMembership::ObservedEligible {
            run: run.generation,
            turn,
        },
    );
    let (grant, _, _) = grant_with_work_root(&folders);
    wire.register_folders(run, grant);
    wire.publish_run_settings(run, run_auto_settings(false));
    let inside = folders.scratch.join("note.txt");
    let inside_call = file_call(ToolKind::Search, &[&inside]);
    let fetch_call = file_call(ToolKind::Fetch, &[&inside]);

    // Act
    let in_scratch = routing.select_in_folder_permission(
        "session-a",
        "call",
        (run, turn),
        InFolderPermission::from_offer(&inside_call, &options(), &NO_TITLES),
    );
    let unsupported = routing.select_in_folder_permission(
        "session-a",
        "call",
        (run, turn),
        InFolderPermission::from_offer(&fetch_call, &options(), &NO_TITLES),
    );

    // Assert
    assert_eq!(
        in_scratch.expect_err("no grant applies outside auto"),
        detail(
            PermissionDenialReason::NoInFolderGrant,
            Some("search"),
            &[&text(&inside)],
            &[],
        )
    );
    assert_eq!(
        unsupported.expect_err("no grant applies outside auto"),
        detail(
            PermissionDenialReason::NoInFolderGrant,
            Some("fetch"),
            &[],
            &[]
        ),
    );
    wire.publish_run_settings(run, run_auto_settings(true));
    assert!(
        routing
            .select_in_folder_permission(
                "session-a",
                "call",
                (run, turn),
                InFolderPermission::from_offer(&inside_call, &options(), &NO_TITLES),
            )
            .is_ok(),
        "the same search is allowed once the run is in auto"
    );
}

const SEARCH_CASES: u64 = 100;
/// Keeps the campaign's reach reproducible across runner profiles.
const SEARCH_SEED: u64 = 0x5ea2;

/// How often the generated searches reached each branch of the rule.
#[derive(Default)]
struct SearchReach {
    allowed: AtomicUsize,
    refused_outside: AtomicUsize,
    paths_cut_to_bound: AtomicUsize,
    title_cut_to_bound: AtomicUsize,
}

/// Oracle: design 2.1 and 2.2 together, generated over which folder each of a
/// search's paths lies in: it is allowed exactly when every path lies inside
/// some folder, and otherwise names exactly the paths outside, never more
/// than the bound, with a title cut to one bounded line. The fixed seed's
/// campaign must reach an allowance, an outside refusal, a path list cut to
/// its bound, and a title cut to its bound.
#[test]
fn a_search_is_allowed_iff_every_path_is_inside_and_otherwise_names_the_outside_ones() {
    let reach = SearchReach::default();
    hegel::Hegel::new(|case: hegel::TestCase| check_generated_search(&case, &reach))
        .settings(
            hegel::Settings::new()
                .test_cases(SEARCH_CASES)
                .seed(Some(SEARCH_SEED)),
        )
        .run();
    for (branch, counter) in [
        ("allowed", &reach.allowed),
        ("refused outside", &reach.refused_outside),
        ("paths cut to bound", &reach.paths_cut_to_bound),
        ("title cut to bound", &reach.title_cut_to_bound),
    ] {
        let hits = counter.load(Ordering::Relaxed);
        println!("{branch}: {hits} hits (configured {SEARCH_CASES}, seed {SEARCH_SEED:#x})");
        assert!(hits > 0, "the campaign never reached {branch}");
    }
}

fn check_generated_search(case: &hegel::TestCase, reach: &SearchReach) {
    // Arrange
    let folders = folders();
    let (grant, work_root, roots) = grant_with_work_root(&folders);
    let places = [
        Some(folders.project.clone()),
        Some(folders.scratch.clone()),
        Some(work_root),
        None,
    ];
    let every_path_outside = case.draw(gs::booleans());
    let count = case.draw(gs::integers::<usize>().min_value(1).max_value(12));
    let paths: Vec<PathBuf> = (0..count)
        .map(|index| {
            let place = if every_path_outside {
                places.len() - 1
            } else {
                case.draw(gs::integers::<usize>().max_value(places.len() - 1))
            };
            places[place].as_ref().map_or_else(
                || folders.root.join(format!("outside/{index}")),
                |folder| folder.join(format!("file-{index}")),
            )
        })
        .collect();
    let long_title = case.draw(gs::booleans());
    let drawn_title = case.draw(gs::text().max_size(400));
    let title = if long_title {
        format!("{}{drawn_title}", "T".repeat(250))
    } else {
        drawn_title
    };
    let path_refs: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let call = titled(file_call(ToolKind::Search, &path_refs), &title);

    // Act
    let answered = grant.allow_once(&call, &options(), &NO_TITLES);

    // Assert
    let outside: Vec<String> = paths
        .iter()
        .filter(|path| path.starts_with(folders.root.join("outside")))
        .map(|path| text(path))
        .collect();
    match answered {
        Ok(option) => {
            assert!(outside.is_empty(), "allowed with {outside:?} outside");
            assert_eq!(option.0.as_ref(), "allow");
            reach.allowed.fetch_add(1, Ordering::Relaxed);
        }
        Err(denial) => {
            assert!(!outside.is_empty(), "refused with every path inside");
            assert_eq!(
                denial.reason(),
                PermissionDenialReason::PathOutsideWorkRoots
            );
            reach.refused_outside.fetch_add(1, Ordering::Relaxed);
            if outside.len() > PermissionDenialDetail::MAX_PATHS {
                reach.paths_cut_to_bound.fetch_add(1, Ordering::Relaxed);
            }
            let bounded: Vec<String> = outside
                .into_iter()
                .take(PermissionDenialDetail::MAX_PATHS)
                .collect();
            assert_eq!(denial.paths(), bounded.as_slice());
            assert_eq!(denial.effective_work_roots(), roots.as_slice());
            if let Some(shown) = denial.title() {
                assert!(shown.chars().count() <= PermissionDenialDetail::MAX_TITLE_CHARS);
                assert!(!shown.chars().any(char::is_control), "{shown:?}");
                if long_title {
                    assert_eq!(
                        shown.chars().count(),
                        PermissionDenialDetail::MAX_TITLE_CHARS,
                        "a long title starting with 250 visible characters is cut exactly"
                    );
                    reach.title_cut_to_bound.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }
}
