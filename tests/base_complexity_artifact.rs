//! Guard the committed exact base-complexity baseline against accidental drift.
//!
//! The generated table is an experimental input, not a cache: loading it must
//! validate every representative and its complete 65,536-function coverage.

use std::path::Path;

use aud::enumerator::TOTAL_TARGET_SEMANTICS;
use aud::mincost::{
    ARTIFACT_FILENAME, AUDIT_REPORT_FILENAME, HISTOGRAM_FILENAME, load_base_complexity_artifact,
    verify_base_complexity_tables,
};

const ARTIFACT_DIRECTORY: &str = "benchmarks/base_complexity";
const FROZEN_CONTENT_HASH: &str =
    "a9eb16cce8ffd26918d235bfbc221ed2e1d64c0c3fa1c536c54e016c69210e51";

fn artifact_path(filename: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(ARTIFACT_DIRECTORY)
        .join(filename)
}

#[test]
fn committed_base_complexity_artifact_round_trips_and_verifies() {
    let table_path = artifact_path(ARTIFACT_FILENAME);
    let tables = load_base_complexity_artifact(&table_path).unwrap();

    verify_base_complexity_tables(&tables).unwrap();
    assert_eq!(tables.mincost.len(), TOTAL_TARGET_SEMANTICS);
    assert_eq!(tables.content_hash(), FROZEN_CONTENT_HASH);

    for filename in [AUDIT_REPORT_FILENAME, HISTOGRAM_FILENAME] {
        assert!(artifact_path(filename).is_file(), "missing {filename}");
    }
}
