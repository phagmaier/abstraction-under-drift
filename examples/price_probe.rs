//! Measure how long one library costs to price at the frozen pilot budget.
use aud::abstraction::SearchLibrary;
use aud::enumerator::CostModel;
use aud::pricing::price_library;

fn main() {
    let budget: u64 = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(372_542);
    let start = std::time::Instant::now();
    let priced = price_library(&SearchLibrary::base(), budget, &CostModel::default()).unwrap();
    println!(
        "budget={budget} status={} retained={} candidates={} in {:.2?}",
        priced.status,
        priced.retained_count,
        priced.logical_candidate_count,
        start.elapsed()
    );
}
