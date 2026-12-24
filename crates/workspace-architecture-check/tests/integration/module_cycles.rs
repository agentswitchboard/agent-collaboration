use std::collections::BTreeSet;
use std::error::Error;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use workspace_architecture_check::{ArchitectureError, CycleBaseline, scan_workspace_for_packages};

#[test]
#[ignore = "needs cargo-modules 0.28.0; run by CI job Variants, Native Guard and Cycles"]
fn module_cycles_do_not_grow() -> Result<(), Box<dyn Error>> {
    // Root/baseline overrides let the exact gate scan an origin/main snapshot
    // and permanent negative-control fixtures without altering workspace code.
    let root = std::env::var_os("ARCHITECTURE_ROOT").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
        PathBuf::from,
    );
    let root = root.canonicalize()?;
    let baseline_path = std::env::var_os("ARCHITECTURE_BASELINE").map_or_else(
        || root.join("architecture/module-cycle-baseline.json"),
        PathBuf::from,
    );
    let jobs = match std::env::var("ARCHITECTURE_JOBS") {
        Ok(value) => value.parse::<NonZeroUsize>()?,
        Err(std::env::VarError::NotPresent) => NonZeroUsize::new(4).ok_or("invalid job count")?,
        Err(error) => return Err(error.into()),
    };
    let bless = match std::env::var("ARCHITECTURE_BLESS") {
        Ok(value) if value == "1" => true,
        Ok(value) => return Err(format!("ARCHITECTURE_BLESS must be 1, found {value:?}").into()),
        Err(std::env::VarError::NotPresent) => false,
        Err(error) => return Err(error.into()),
    };
    let selected = parse_package_filter()?;
    if bless && selected.is_some() {
        return Err(ArchitectureError::PartialBlessForbidden.into());
    }
    let scan = scan_workspace_for_packages(&root, jobs, selected.as_ref())?;
    const CONTROLLER: &str = "switchboard-harness-controller";
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    if root == workspace
        && selected
            .as_ref()
            .is_none_or(|packages| packages.contains(CONTROLLER))
    {
        let baseline: serde_json::Value = serde_json::from_slice(&std::fs::read(&baseline_path)?)?;
        if baseline.get(CONTROLLER) != Some(&serde_json::json!([])) {
            return Err("controller baseline must exist with no cycles".into());
        }
        if scan
            .packages
            .get(CONTROLLER)
            .is_none_or(|targets| targets.is_empty())
        {
            return Err("controller was not scanned".into());
        }
    }
    let observed = CycleBaseline::from_graphs(&scan.packages);
    eprintln!(
        "TOTAL: {:.3}s, {} packages, {} targets, jobs={jobs}",
        scan.elapsed.as_secs_f64(),
        scan.packages.len(),
        scan.target_count,
    );
    if baseline_path.try_exists()? {
        let baseline = CycleBaseline::read(&baseline_path)?;
        let expected = match selected.as_ref() {
            Some(packages) => baseline.scoped_to(packages),
            None => baseline,
        };
        if let Err(violation) = expected.compare(&scan.packages)
            && (!bless || violation.has_growth())
        {
            eprintln!("{violation}");
            return Err(violation.into());
        }
    } else if !bless {
        return Err(format!("baseline missing: {}", baseline_path.display()).into());
    }
    if bless {
        observed.write(&baseline_path)?;
        eprintln!("wrote {}", baseline_path.display());
    }
    eprintln!("module cycle ratchet PASS");
    Ok(())
}

fn parse_package_filter() -> Result<Option<BTreeSet<String>>, Box<dyn Error>> {
    match std::env::var("ARCHITECTURE_PACKAGES") {
        Ok(value) => {
            let packages: BTreeSet<String> = value
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_owned)
                .collect();
            if packages.is_empty() {
                return Err(
                    "ARCHITECTURE_PACKAGES must list at least one workspace package".into(),
                );
            }
            Ok(Some(packages))
        }
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(error.into()),
    }
}
