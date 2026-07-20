//! Generate a default-sized task pool against the exact base tables and print
//! its audit report (§8.2).
//!
//! Bins come from the command line and default to `SELECTED_COMPLEXITY_BINS`:
//!
//! ```text
//! cargo run --release --example pool_probe -- 12-13 14-15 16-17
//! ```
//!
//! The bins were chosen at the §10.1 stage gate from `examples/bin_survey.rs`;
//! this probe answers the next question: given that choice, can every regime
//! actually fill its quota, and how hard does it have to work?

use aud::mincost::{ARTIFACT_FILENAME, DEFAULT_ARTIFACT_DIRECTORY, load_base_complexity_artifact};
use aud::pool::{PoolConfig, SELECTED_COMPLEXITY_BINS, TaskPool};
use aud::taskgen::ComplexityBins;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let ranges: Vec<(u32, u32)> = if arguments.is_empty() {
        SELECTED_COMPLEXITY_BINS.to_vec()
    } else {
        arguments
            .iter()
            .map(|argument| parse_range(argument))
            .collect()
    };
    let bins = ComplexityBins::new(ranges).expect("complexity bins");

    let path = std::path::Path::new(DEFAULT_ARTIFACT_DIRECTORY).join(ARTIFACT_FILENAME);
    let tables = load_base_complexity_artifact(&path).expect("committed base-complexity artifact");

    let start = std::time::Instant::now();
    let pool = TaskPool::generate(20_260_720, &bins, &tables.mincost, PoolConfig::default())
        .expect("pool generation");
    let elapsed = start.elapsed();

    let audit = pool.audit();
    audit.verify().expect("pool audit");
    println!("{}", audit.render_report());
    println!(
        "\n{} targets across {} regimes in {:.2?}",
        pool.total_targets(),
        pool.regimes().len(),
        elapsed
    );
}

/// Parse a `low-high` inclusive cost range.
fn parse_range(argument: &str) -> (u32, u32) {
    let (low, high) = argument
        .split_once('-')
        .unwrap_or_else(|| panic!("expected a LOW-HIGH range, got {argument:?}"));
    (
        low.parse().expect("bin lower bound"),
        high.parse().expect("bin upper bound"),
    )
}
