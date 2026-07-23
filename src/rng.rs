//! Seeded deterministic random number generation (§13.4).
//!
//! Four subsystems need randomness — benchmark generation, task sampling,
//! REPLAY-C's reservoir, and the analysis bootstrap — and every one of them has
//! to be reproducible from a seed persisted in the run manifest.  `rand` is not
//! a dependency this crate takes (§14.1), so the two public-domain algorithms
//! below are implemented directly: **SplitMix64** to turn a single `u64` seed
//! into a full generator state, and **xoshiro256\*\*** to stream from it.
//!
//! # Named streams
//!
//! A single shared generator would couple the subsystems: adding one extra draw
//! to task sampling would shift every subsequent reservoir decision and silently
//! change results that are supposed to be comparable across code versions.  So
//! each purpose gets its own generator, seeded from the master seed as
//!
//! ```text
//! stream_seed = splitmix64(master_seed ^ purpose_hash)
//! ```
//!
//! with `purpose_hash` the FNV-1a 64 hash of the purpose name.  FNV-1a is used
//! rather than `sha2` because this value is a mixing input, not an identity: the
//! resulting seed is persisted in the run's purpose-keyed seed manifest, but
//! the hash itself never serves as an artifact identity and need not be
//! collision-resistant. It is nonetheless **frozen** — changing the hash changes every stream seed and
//! therefore every benchmark generated from a given master seed.
//!
//! Note that the "miner nondeterminism" seed listed in early drafts of §13.4
//! does not exist: [`crate::mine`] is deterministic by construction.
//!
//! # Uniformity
//!
//! [`Rng::next_below`] uses rejection sampling, never `% n` on a raw draw.
//! Modulo bias is small for small `n` but it is exactly the kind of defect that
//! never announces itself: a biased task sampler skews the task distribution
//! every policy is measured against, and nothing downstream would flag it.

/// The named random streams derived from a run's master seed (§13.4).
///
/// Adding a variant is safe; renaming one is not — the name is hashed into the
/// stream seed, so a rename changes the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stream {
    /// Drawing the task pool and regime structure of a benchmark manifest.
    BenchmarkGeneration,
    /// Sampling tasks from the pool into a stream at run time.
    TaskSampling,
    /// REPLAY-C's reservoir sampling over historical solutions.
    Reservoir,
    /// The bootstrap resampling used in the statistical analysis.
    Bootstrap,
}

impl Stream {
    /// Every stream, in a stable order.
    pub const ALL: [Stream; 4] = [
        Stream::BenchmarkGeneration,
        Stream::TaskSampling,
        Stream::Reservoir,
        Stream::Bootstrap,
    ];

    /// The frozen purpose name that is hashed into this stream's seed.
    pub const fn name(self) -> &'static str {
        match self {
            Stream::BenchmarkGeneration => "benchmark_generation",
            Stream::TaskSampling => "task_sampling",
            Stream::Reservoir => "reservoir",
            Stream::Bootstrap => "bootstrap",
        }
    }
}

/// One step of SplitMix64 over a mutable state word.
///
/// Used both as the seeding mixer and as the per-purpose seed derivation.
const fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// FNV-1a 64 over a purpose name.  Frozen: see the module docs.
const fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xCBF2_9CE4_8422_2325;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
        i += 1;
    }
    hash
}

/// The seed of the named stream `purpose` under `master_seed`.
///
/// Exposed because a run manifest records derived stream seeds alongside the
/// master seed, and a replay must be able to check them.
pub fn stream_seed(master_seed: u64, purpose: &str) -> u64 {
    let mut state = master_seed ^ fnv1a64(purpose.as_bytes());
    splitmix64(&mut state)
}

/// A seeded, deterministic xoshiro256\*\* generator.
///
/// Two `Rng`s built from the same seed produce identical sequences forever, on
/// every platform: the state is fixed-width, all arithmetic is wrapping, and no
/// floating point is involved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rng {
    state: [u64; 4],
}

impl Rng {
    /// A generator seeded from a single `u64`, via SplitMix64.
    ///
    /// Seeding through SplitMix64 rather than writing the seed into the state
    /// directly is what makes low-entropy seeds (`0`, `1`, `42`) behave — a
    /// mostly-zero xoshiro state takes a long time to escape.
    pub fn from_seed(seed: u64) -> Self {
        let mut mixer = seed;
        let mut state = [0u64; 4];
        for word in &mut state {
            *word = splitmix64(&mut mixer);
        }
        // xoshiro's all-zero state is a fixed point.  SplitMix64 will not
        // produce four zero words in practice, but the invariant is cheap to
        // guarantee outright.
        if state == [0; 4] {
            state = [1, 2, 3, 4];
        }
        Self { state }
    }

    /// The generator for one named stream of a run's master seed.
    ///
    /// Draws from different streams never interleave, so adding a draw in one
    /// subsystem cannot shift another's sequence.
    pub fn for_stream(master_seed: u64, purpose: Stream) -> Self {
        Self::from_purpose(master_seed, purpose.name())
    }

    /// The generator for an arbitrary purpose name.
    ///
    /// Prefer [`Rng::for_stream`]; this exists for sub-streams that are
    /// naturally indexed rather than named once, e.g. a per-stream-replicate
    /// sampler keyed on `format!("task_sampling/{replicate}")`.
    pub fn from_purpose(master_seed: u64, purpose: &str) -> Self {
        Self::from_seed(stream_seed(master_seed, purpose))
    }

    /// The next 64 uniformly distributed bits.
    pub fn next_u64(&mut self) -> u64 {
        let s = &mut self.state;
        let result = s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);

        let t = s[1] << 17;
        s[2] ^= s[0];
        s[3] ^= s[1];
        s[1] ^= s[2];
        s[0] ^= s[3];
        s[2] ^= t;
        s[3] = s[3].rotate_left(45);

        result
    }

    /// A uniformly distributed value in `0..n`, without modulo bias.
    ///
    /// The top `2^64 mod n` draws are rejected so the accepted range is an exact
    /// multiple of `n`.  The expected number of draws is below 2 for every `n`,
    /// and exactly 1 whenever `n` is a power of two.
    ///
    /// # Panics
    ///
    /// If `n == 0`, which has no valid answer.
    pub fn next_below(&mut self, n: u64) -> u64 {
        assert!(n > 0, "next_below requires a positive bound");
        // 2^64 mod n, computed without a 128-bit intermediate.
        let reject_below = ((u64::MAX % n) + 1) % n;
        loop {
            let draw = self.next_u64();
            if draw >= reject_below {
                return draw % n;
            }
        }
    }

    /// Shuffles `items` uniformly in place (Fisher–Yates, descending).
    ///
    /// Every permutation is equally likely, given a uniform [`Rng::next_below`].
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.next_below(i as u64 + 1) as usize;
            items.swap(i, j);
        }
    }

    /// A uniformly chosen element of `items`, or `None` if it is empty.
    pub fn choose<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            return None;
        }
        Some(&items[self.next_below(items.len() as u64) as usize])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first eight draws of `Rng::from_seed(20260720)`, frozen.
    ///
    /// A diff here means the generator changed, which means every benchmark and
    /// every stream ever generated from a persisted seed changed with it.  This
    /// test is a contract, not a snapshot to be refreshed.
    const FROZEN_SEED: u64 = 20_260_720;
    const FROZEN_SEQUENCE: [u64; 8] = [
        0xFF1A_3F13_C201_0AC9,
        0x0C7A_3E5E_A730_B2DF,
        0x9BF1_88B3_6D50_E268,
        0xCC1B_EDAB_40E6_3CB5,
        0xDF78_0008_C2D4_550D,
        0x4579_60DB_E552_6C86,
        0x3C41_690C_5DC9_81FF,
        0xF4F5_FFB5_0E4C_4AED,
    ];

    fn take(rng: &mut Rng, n: usize) -> Vec<u64> {
        (0..n).map(|_| rng.next_u64()).collect()
    }

    #[test]
    fn a_fixed_seed_reproduces_the_frozen_sequence() {
        let mut rng = Rng::from_seed(FROZEN_SEED);
        assert_eq!(take(&mut rng, 8), FROZEN_SEQUENCE.to_vec());
    }

    #[test]
    fn two_generators_from_one_seed_agree_forever() {
        let mut left = Rng::from_seed(7);
        let mut right = Rng::from_seed(7);
        for _ in 0..10_000 {
            assert_eq!(left.next_u64(), right.next_u64());
        }
    }

    #[test]
    fn different_seeds_diverge_immediately() {
        let first = take(&mut Rng::from_seed(0), 8);
        let second = take(&mut Rng::from_seed(1), 8);
        assert_ne!(first, second);
    }

    #[test]
    fn a_zero_seed_does_not_collapse_the_state() {
        // The failure mode this guards: a near-zero xoshiro state emitting a
        // long prefix of small values.
        let draws = take(&mut Rng::from_seed(0), 16);
        assert!(draws.iter().all(|&d| d != 0));
        assert!(draws.iter().any(|&d| d > u64::MAX / 2));
    }

    #[test]
    fn next_below_stays_in_range() {
        let mut rng = Rng::from_seed(11);
        for n in 1..=64u64 {
            for _ in 0..64 {
                assert!(rng.next_below(n) < n);
            }
        }
    }

    #[test]
    fn next_below_one_is_always_zero() {
        let mut rng = Rng::from_seed(3);
        for _ in 0..128 {
            assert_eq!(rng.next_below(1), 0);
        }
    }

    #[test]
    fn next_below_is_uniform_over_a_large_sample() {
        // 13 is deliberately not a power of two: modulo bias only shows up when
        // the bound does not divide 2^64.
        const BUCKETS: usize = 13;
        const DRAWS: usize = 1_300_000;
        let mut counts = [0usize; BUCKETS];
        let mut rng = Rng::from_seed(FROZEN_SEED);
        for _ in 0..DRAWS {
            counts[rng.next_below(BUCKETS as u64) as usize] += 1;
        }

        let expected = (DRAWS / BUCKETS) as f64;
        // Pearson chi-square against the 0.999 quantile for 12 degrees of
        // freedom (32.91).  Loose enough never to flake on a fixed seed, tight
        // enough to catch the ~1e-19 relative bias modulo would introduce only
        // at astronomically larger bounds — and any gross error immediately.
        let chi_square: f64 = counts
            .iter()
            .map(|&c| {
                let diff = c as f64 - expected;
                diff * diff / expected
            })
            .sum();
        assert!(chi_square < 32.91, "chi-square {chi_square} too high");
    }

    #[test]
    fn next_below_rejects_a_zero_bound() {
        let result = std::panic::catch_unwind(|| Rng::from_seed(1).next_below(0));
        assert!(result.is_err());
    }

    #[test]
    fn shuffle_is_a_permutation_and_is_reproducible() {
        let original: Vec<u32> = (0..64).collect();

        let mut first = original.clone();
        Rng::from_seed(99).shuffle(&mut first);
        let mut second = original.clone();
        Rng::from_seed(99).shuffle(&mut second);

        assert_eq!(first, second);
        assert_ne!(first, original);

        let mut sorted = first.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, original);
    }

    #[test]
    fn shuffle_handles_degenerate_lengths() {
        let mut rng = Rng::from_seed(5);
        let mut empty: [u32; 0] = [];
        rng.shuffle(&mut empty);
        let mut single = [7u32];
        rng.shuffle(&mut single);
        assert_eq!(single, [7]);
    }

    #[test]
    fn shuffle_reaches_every_permutation_of_three() {
        use std::collections::BTreeSet;

        let mut seen = BTreeSet::new();
        let mut rng = Rng::from_seed(1234);
        for _ in 0..600 {
            let mut items = [0u32, 1, 2];
            rng.shuffle(&mut items);
            seen.insert(items);
        }
        assert_eq!(seen.len(), 6);
    }

    #[test]
    fn choose_returns_none_only_for_an_empty_slice() {
        let mut rng = Rng::from_seed(8);
        let empty: [u32; 0] = [];
        assert_eq!(rng.choose(&empty), None);

        let items = [10u32, 20, 30];
        for _ in 0..64 {
            assert!(items.contains(rng.choose(&items).unwrap()));
        }
    }

    /// The stream seeds derived from master seed 20260720, frozen alongside the
    /// core sequence for the same reason.
    const FROZEN_STREAM_SEEDS: [(&str, u64); 4] = [
        ("benchmark_generation", 0xD189_3B0F_60D5_10B0),
        ("task_sampling", 0x394E_98AD_DF01_2107),
        ("reservoir", 0xD66E_07B4_651A_FA2E),
        ("bootstrap", 0xFFAA_A3DA_45F3_F33A),
    ];

    #[test]
    fn stream_seeds_are_frozen() {
        for (purpose, expected) in FROZEN_STREAM_SEEDS {
            assert_eq!(stream_seed(FROZEN_SEED, purpose), expected, "{purpose}");
        }
    }

    #[test]
    fn stream_names_are_frozen() {
        let names: Vec<&str> = Stream::ALL.iter().map(|s| s.name()).collect();
        let frozen: Vec<&str> = FROZEN_STREAM_SEEDS.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, frozen);
    }

    #[test]
    fn named_streams_are_distinct_and_stable() {
        use std::collections::BTreeSet;

        let master = 20_260_720;
        let mut prefixes = BTreeSet::new();
        for purpose in Stream::ALL {
            let mut rng = Rng::for_stream(master, purpose);
            let prefix = take(&mut rng, 8);

            // Stable: re-deriving the same stream gives the same draws.
            let mut again = Rng::for_stream(master, purpose);
            assert_eq!(take(&mut again, 8), prefix);

            assert!(prefixes.insert(prefix), "{} collided", purpose.name());
        }
    }

    #[test]
    fn one_streams_draws_never_shift_another() {
        let master = 42;

        // Baseline: the reservoir stream's first draws.
        let baseline = take(&mut Rng::for_stream(master, Stream::Reservoir), 8);

        // Now consume an arbitrary amount from every other stream first.
        let mut generation = Rng::for_stream(master, Stream::BenchmarkGeneration);
        let mut sampling = Rng::for_stream(master, Stream::TaskSampling);
        let mut bootstrap = Rng::for_stream(master, Stream::Bootstrap);
        for _ in 0..1_000 {
            generation.next_u64();
            sampling.next_u64();
            bootstrap.next_u64();
        }

        assert_eq!(
            take(&mut Rng::for_stream(master, Stream::Reservoir), 8),
            baseline
        );
    }

    #[test]
    fn streams_are_uncorrelated_across_masters() {
        // Neighbouring master seeds must not produce near-identical streams:
        // SplitMix64 in the derivation is what avalanches the low bits.
        let mut collisions = 0;
        for master in 0..256u64 {
            let a = take(&mut Rng::for_stream(master, Stream::TaskSampling), 4);
            let b = take(&mut Rng::for_stream(master + 1, Stream::TaskSampling), 4);
            if a.iter().zip(&b).any(|(x, y)| x == y) {
                collisions += 1;
            }
        }
        assert_eq!(collisions, 0);
    }

    #[test]
    fn a_purpose_name_is_all_that_separates_two_streams() {
        let by_name = Rng::from_purpose(7, Stream::Bootstrap.name());
        let by_stream = Rng::for_stream(7, Stream::Bootstrap);
        assert_eq!(by_name, by_stream);
        assert_ne!(by_name, Rng::from_purpose(7, "bootstrap "));
    }
}
